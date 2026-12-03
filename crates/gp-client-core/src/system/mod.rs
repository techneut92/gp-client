//! Backend install, app updates, restart and diagnostics (design 1.16, 1.17).
//!
//! The session actor reads the backend gate (3.1) with the `Version` property (3.3) and writes `gate`,
//! `backend` and `sso_helper_exit` of [`SystemInfo`]; the system task fills the rest and [`UpdateState`]. Nothing on the way to the
//! first screen waits for the network: the install steps name [`FIRST_BACKEND`] until a release lookup
//! finds a backend release, and the lookups run beside everything else. One check runs at start, for
//! the banner, the launch notification and About, which share its answer (D12).

mod channel;
mod diagnostics;
mod host;
mod install;
mod script;
mod updates;

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};

use crate::handle::CoreHandle;
use crate::runtime::{Bus, CoreState};
use crate::session::snapshot::{AppSnapshot, CoreEvent};
use host::Host;
use script::Exit;
pub use updates::version_cmp;
use updates::{Lookup, Updates};

/// This app's version.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The oldest backend 2.0 speaks; install steps name it until a release lookup answers.
pub const FIRST_BACKEND: &str = "1.7.0";
/// How long a restart or a self-update waits for the start-up detection.
const DETECTION_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemInfo {
  /// `None` until the session actor has read the backend.
  pub gate: Option<BackendGate>,
  /// What the running service answered with the gate; `None` when it did not.
  pub backend: Option<BackendInfo>,
  /// The host's package manager; `None` while detecting and on a host that is no install target.
  pub install_kind: Option<InstallKind>,
  /// Every install kind with its steps for [`AppSnapshot::backend_install_version`].
  pub install_options: Vec<InstallOption>,
  /// The host's `PRETTY_NAME`.
  pub os_name: Option<String>,
  /// How this app runs; `None` while detecting.
  pub running_as: Option<RunningAs>,
  /// The sign-in helper's last exit code, written by the session.
  pub sso_helper_exit: Option<i32>,
}

impl Default for SystemInfo {
  fn default() -> Self {
    Self {
      gate: None,
      backend: None,
      install_kind: None,
      install_options: install::options(FIRST_BACKEND),
      os_name: None,
      running_as: None,
      sso_helper_exit: None,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendGate {
  Ok,
  Missing,
  TooOld,
  TooNew,
}

impl BackendGate {
  /// The name diagnostics print.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Ok => "ok",
      Self::Missing => "missing",
      Self::TooOld => "tooOld",
      Self::TooNew => "tooNew",
    }
  }
}

/// The running service's `Version` and `ProtocolRange` properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendInfo {
  /// `"1.7.0 (abcdef123)"`.
  pub version: String,
  pub protocol: (u32, u32),
}

impl BackendInfo {
  /// The release in `version`: its first word that is SemVer (design 4.1).
  pub fn release(&self) -> Option<semver::Version> {
    self.version.split_whitespace().find_map(updates::parse_version)
  }
}

/// How this app is installed: decides how it updates and restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunningAs {
  Flatpak(FlatpakInstall),
  /// A distribution package under `/usr`. `from_repository`: its package manager names a repository
  /// it came from (COPR), which updates it; false for a file install, such as a release asset, where
  /// no repository carries GP Client, and when the package manager could not tell.
  Package {
    from_repository: bool,
  },
  /// A development build in a cargo target dir.
  Source,
  Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatpakInstall {
  pub origin: FlatpakOrigin,
  /// The installation this app runs from; `None` when its path names neither.
  pub scope: Option<FlatpakScope>,
  /// The branch of the app this process runs, `[Instance] branch`.
  pub branch: Option<String>,
  /// `"GNOME Platform 51"`.
  pub runtime: Option<String>,
}

/// Where the Flatpak of this app comes from (R20); only a bundle updates itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlatpakOrigin {
  /// Flathub: it updates through the software center.
  Flathub,
  /// A bundle from the GitHub release.
  Bundle,
  /// Another remote, or the origin could not be read.
  Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlatpakScope {
  User,
  System,
}

impl FlatpakScope {
  fn flag(self) -> &'static str {
    match self {
      Self::User => "--user",
      Self::System => "--system",
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstallKind {
  RpmOstree,
  Dnf,
  Apt,
  Pacman,
  Zypper,
  Apk,
}

impl InstallKind {
  /// The order of the "System type" list.
  pub const ALL: [Self; 6] = [
    Self::RpmOstree,
    Self::Dnf,
    Self::Apt,
    Self::Pacman,
    Self::Zypper,
    Self::Apk,
  ];

  /// The name diagnostics print.
  pub fn as_str(self) -> &'static str {
    match self {
      Self::RpmOstree => "rpm-ostree",
      Self::Dnf => "dnf",
      Self::Apt => "apt",
      Self::Pacman => "pacman",
      Self::Zypper => "zypper",
      Self::Apk => "apk",
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOption {
  pub kind: InstallKind,
  pub steps: Vec<InstallStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStep {
  pub action: StepAction,
  pub command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepAction {
  Download,
  Layer,
  InstallIt,
  InstallPackage,
  InstallFromRelease,
  Reboot,
  RestartService,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
  /// `reboot`: rpm-ostree.
  Installed { reboot: bool },
  /// Installed; a running gpservice still has an attempt or a tunnel.
  RestartPending,
  /// pkexec dismissed or authentication failed.
  Cancelled,
  /// The `SHA256SUMS` check failed; nothing was installed.
  ChecksumMismatch,
  /// The last stderr line, at most 160 characters.
  Failed { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUpdateOutcome {
  Installed,
  OpenedReleasePage,
  ChecksumMismatch,
  Failed { detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateCheckError {
  Unreachable,
  NotFound,
  Server,
  BadResponse,
}

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
  /// SemVer, without the tag's `v`.
  pub version: String,
  /// The release page.
  pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateState {
  /// A lookup is running.
  pub checking: bool,
  /// The latest GP Client release; `None` until a lookup answered.
  pub app: Option<Result<Release, UpdateCheckError>>,
  /// The newest backend release 2.0 can use, 1.x from [`FIRST_BACKEND`] on; `None` until a lookup
  /// answered.
  pub backend: Option<Result<Release, UpdateCheckError>>,
  /// The last backend release a lookup found; a later failed lookup keeps it.
  pub backend_known: Option<Release>,
  /// The newest backend version an install of this process put in place; the running service reports
  /// it once it restarts.
  pub backend_installed: Option<String>,
}

/// How to update this app by hand ([ui-main 12]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualUpdate {
  /// A command for a terminal.
  Command(String),
  /// No command updates this installation: its package is downloaded from this release page.
  ReleasePage(String),
}

impl AppSnapshot {
  /// The GP Client release newer than this app, once a lookup found one.
  pub fn app_update(&self) -> Option<&Release> {
    let release = self.updates.app.as_ref()?.as_ref().ok()?;
    (version_cmp(&release.version, APP_VERSION) == Some(Ordering::Greater)).then_some(release)
  }

  /// The backend release to update to: newer than the running service and than what an install
  /// already put in place. A 1.6.x service (`TooOld`) serves no version, so any offered release is
  /// newer than it; every later one does, so without its version nothing is offered. `None` until
  /// the gate is read and while no backend is installed (S2).
  pub fn backend_update(&self) -> Option<&Release> {
    let release = self.updates.backend.as_ref()?.as_ref().ok()?;
    let gate = self.system.gate?;
    if gate == BackendGate::Missing {
      return None;
    }
    let offered = updates::parse_version(&release.version)?;
    let newer = |than: semver::Version| offered.cmp_precedence(&than) == Ordering::Greater;
    let installed = self
      .updates
      .backend_installed
      .as_deref()
      .and_then(updates::parse_version);
    if installed.is_some_and(|installed| !newer(installed)) {
      return None;
    }
    let offer = match self.system.backend.as_ref().and_then(BackendInfo::release) {
      Some(running) => newer(running),
      None => gate == BackendGate::TooOld,
    };
    offer.then_some(release)
  }

  /// How to update this app by hand ([ui-main 12]); `None` while detecting.
  pub fn manual_app_update(&self) -> Option<ManualUpdate> {
    let running_as = self.system.running_as.as_ref()?;
    Some(channel::manual_update(
      running_as,
      self.system.install_kind,
      &self.updates,
    ))
  }

  /// The backend version an install names: the last release a lookup found, else [`FIRST_BACKEND`].
  pub fn backend_install_version(&self) -> String {
    self
      .updates
      .backend_known
      .as_ref()
      .map_or_else(|| FIRST_BACKEND.to_owned(), |release| release.version.clone())
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RestartKind {
  App,
  Reboot,
}

pub(crate) enum SystemCommand {
  CheckUpdates {
    force: bool,
  },
  InstallBackend {
    kind: InstallKind,
    reply: oneshot::Sender<InstallOutcome>,
  },
  UpdateApp {
    reply: oneshot::Sender<SelfUpdateOutcome>,
  },
  Restart(RestartKind),
  Diagnostics {
    reply: oneshot::Sender<String>,
  },
}

/// The system task; runs for the life of the process. `router` takes its commands to the other tasks.
pub(crate) async fn handle(core: Arc<CoreState>, commands: mpsc::UnboundedReceiver<SystemCommand>, router: CoreHandle) {
  let lookup = release_lookup(core.options.bus);
  run(core, commands, router, Arc::new(host::RealHost::here()), lookup).await;
}

/// Where the system task looks releases up: the app on the system bus asks GitHub. Only tests start a
/// core on the session bus (design 1.6), and it has no release server: its checks answer
/// [`UpdateCheckError::Unreachable`] without a connection, so a test run never reaches GitHub or spends
/// the rate limit the user's own GP Client shares. A test that needs releases serves them on loopback
/// through [`run`].
fn release_lookup(bus: Bus) -> Lookup {
  match bus {
    Bus::System => Lookup::at(updates::GITHUB_API),
    Bus::Session => Lookup::nowhere(),
  }
}

struct System {
  core: Arc<CoreState>,
  /// The re-check after an install goes to the session actor through the router.
  router: CoreHandle,
  host: Arc<dyn Host>,
  updates: Updates,
  /// One backend install or self-update at a time.
  busy: tokio::sync::Mutex<()>,
}

/// Detects the host and runs the start's release check beside the commands, which never wait for
/// either.
async fn run(
  core: Arc<CoreState>,
  mut commands: mpsc::UnboundedReceiver<SystemCommand>,
  router: CoreHandle,
  host: Arc<dyn Host>,
  lookup: Lookup,
) {
  let system = Arc::new(System {
    core,
    router,
    host,
    updates: Updates::new(lookup),
    busy: tokio::sync::Mutex::new(()),
  });
  tokio::spawn(Arc::clone(&system).detect());
  tokio::spawn(Arc::clone(&system).check(false));
  while let Some(command) = commands.recv().await {
    let system = Arc::clone(&system);
    match command {
      SystemCommand::CheckUpdates { force } => {
        tokio::spawn(system.check(force));
      }
      SystemCommand::InstallBackend { kind, reply } => {
        tokio::spawn(async move {
          let _ = reply.send(system.install_backend(kind).await);
        });
      }
      SystemCommand::UpdateApp { reply } => {
        tokio::spawn(async move {
          let _ = reply.send(system.update_app().await);
        });
      }
      SystemCommand::Restart(what) => {
        tokio::spawn(system.restart(what));
      }
      SystemCommand::Diagnostics { reply } => {
        tokio::spawn(async move {
          let _ = reply.send(system.diagnostics().await);
        });
      }
    }
  }
}

impl System {
  async fn detect(self: Arc<Self>) {
    let host = Arc::clone(&self.host);
    let detected = tokio::task::spawn_blocking(move || host::detect(host.as_ref()))
      .await
      .unwrap_or_else(|e| {
        tracing::warn!("host detection failed: {e}");
        host::Detected::default()
      });
    self.core.app.send_modify(|s| {
      s.system.install_kind = detected.install_kind;
      s.system.os_name = detected.os_name;
      s.system.running_as = Some(detected.running_as);
    });
  }

  /// One lookup at a time; a request while one runs is answered by that one.
  async fn check(self: Arc<Self>, force: bool) {
    let started = self
      .core
      .app
      .send_if_modified(|s| !std::mem::replace(&mut s.updates.checking, true));
    if !started {
      return;
    }
    let now = Instant::now();
    let (app, backend) = tokio::join!(
      self.updates.latest(&updates::APP, force, now),
      self.updates.latest(&updates::BACKEND, force, now),
    );
    self.core.app.send_modify(|s| {
      s.updates.checking = false;
      s.updates.app = Some(app);
      record_backend(s, backend);
    });
  }

  /// Names the last backend release a lookup found. Without one it asks once more, since the install
  /// needs the network anyway, and only then falls back to [`FIRST_BACKEND`]. An install that put the
  /// backend in place reads the gate again before it answers: `gpservice --stop-idle` starts no new
  /// owner, so nothing else would (3.1, 6.5).
  async fn install_backend(&self, kind: InstallKind) -> InstallOutcome {
    let _one = self.busy.lock().await;
    let known = self.core.app.borrow().updates.backend_known.is_some();
    if !known {
      let answer = self.updates.latest(&updates::BACKEND, false, Instant::now()).await;
      self.core.app.send_modify(|s| record_backend(s, answer));
    }
    let version = self.core.app.borrow().backend_install_version();
    let Some(script) = install::script(kind, &version) else {
      return InstallOutcome::Failed {
        detail: format!("no install script for backend version {version}"),
      };
    };
    let exit = self.run_script(install::AS_ROOT, &script).await;
    let outcome = install::outcome(kind, &exit);
    if matches!(
      outcome,
      InstallOutcome::Installed { .. } | InstallOutcome::RestartPending
    ) {
      self.core.app.send_modify(|s| record_install(s, &version));
      let _ = self.router.check_backend().await;
    }
    outcome
  }

  async fn update_app(&self) -> SelfUpdateOutcome {
    match self.running_as().await {
      Some(RunningAs::Flatpak(install)) if let Some(scope) = install.scope => self.update_bundle(scope, &install).await,
      Some(RunningAs::Flatpak(_)) => failed("the Flatpak installation of this app is unknown"),
      Some(RunningAs::Package { .. } | RunningAs::Source | RunningAs::Other) => {
        let page = channel::release_page(&self.core.app.borrow().updates);
        let _ = self.core.events.send(CoreEvent::OpenUrl(page));
        SelfUpdateOutcome::OpenedReleasePage
      }
      None => failed("how this app is installed is not known yet"),
    }
  }

  /// Only a bundle install updates itself (R20), by its origin right before the update: the app may
  /// have been reinstalled from Flathub while it ran.
  async fn update_bundle(&self, scope: FlatpakScope, install: &FlatpakInstall) -> SelfUpdateOutcome {
    let _one = self.busy.lock().await;
    let release = match self.updates.latest(&updates::APP, false, Instant::now()).await {
      Ok(release) => release,
      Err(e) => return failed(&format!("release lookup failed: {e:?}")),
    };
    if version_cmp(&release.version, APP_VERSION) != Some(Ordering::Greater) {
      return failed(&format!("no release newer than {APP_VERSION}"));
    }
    let Some(script) = channel::self_update_script(&release.version, scope) else {
      return failed(&format!("no update script for version {}", release.version));
    };
    match self.origin(install).await {
      FlatpakOrigin::Bundle => {}
      FlatpakOrigin::Flathub => return failed("installed from Flathub; the software center updates it"),
      FlatpakOrigin::Unknown => return failed("the origin of this Flatpak installation is unknown"),
    }
    let exit = self.run_script(&[], &script).await;
    channel::self_update_outcome(&exit)
  }

  /// The origin of `install` as the host reports it now, also kept in the snapshot.
  async fn origin(&self, install: &FlatpakInstall) -> FlatpakOrigin {
    let host = Arc::clone(&self.host);
    let install = install.clone();
    let origin = tokio::task::spawn_blocking(move || host::origin(host.as_ref(), &install))
      .await
      .unwrap_or_else(|e| {
        tracing::warn!("Flatpak origin not read: {e}");
        FlatpakOrigin::Unknown
      });
    self.core.app.send_if_modified(|s| match &mut s.system.running_as {
      Some(RunningAs::Flatpak(install)) if install.origin != origin => {
        install.origin = origin;
        true
      }
      _ => false,
    });
    origin
  }

  /// A restarted app claims the single-instance name itself, so the listener goes first (D15).
  async fn restart(self: Arc<Self>, what: RestartKind) {
    match what {
      RestartKind::Reboot => {
        let exit = self.run_on_host(argv(&["systemctl", "reboot"]), None).await;
        if exit.code != Some(0) {
          tracing::warn!("reboot not started: {}", exit.detail);
        }
      }
      RestartKind::App => {
        let running_as = self.running_as().await;
        crate::single_instance::release().await;
        match running_as {
          Some(RunningAs::Flatpak(install)) => match self.host.spawn(&channel::restart_argv(install.scope)) {
            Ok(()) => std::process::exit(0),
            Err(e) => tracing::warn!("restart not started: {e}"),
          },
          _ => tracing::warn!("restart failed: {}", channel::reexec(self.host.exe())),
        }
      }
    }
  }

  async fn diagnostics(&self) -> String {
    let toolkit = diagnostics::toolkit(&self.core.options.helper).await;
    let app = self.core.app.borrow().clone();
    let conn = self.core.conn.borrow().clone();
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    diagnostics::render(&diagnostics::Facts {
      app: &app,
      conn: &conn,
      session_type: session_type.as_deref(),
      desktop: &self.core.env.current_desktop,
      toolkit,
    })
  }

  /// How this app runs, once the start-up detection has answered.
  async fn running_as(&self) -> Option<RunningAs> {
    let mut app = self.core.app.subscribe();
    let detected = tokio::time::timeout(DETECTION_WAIT, app.wait_for(|s| s.system.running_as.is_some())).await;
    detected.ok()?.ok()?.system.running_as.clone()
  }

  /// Runs `script` on the host behind `prefix`, with this process's proxy settings.
  async fn run_script(&self, prefix: &[&str], script: &str) -> Exit {
    let (argv, input) = script::invocation(prefix, script, |name| std::env::var(name).ok());
    self.run_on_host(argv, Some(input)).await
  }

  async fn run_on_host(&self, argv: Vec<String>, input: Option<String>) -> Exit {
    let host = Arc::clone(&self.host);
    tokio::task::spawn_blocking(move || Exit::of(host.run(&argv, input.as_deref())))
      .await
      .unwrap_or_else(|e| Exit::failed(&format!("the command task failed: {e}")))
  }
}

/// Keeps `answer`, and the install steps for the backend release an install now names.
fn record_backend(s: &mut AppSnapshot, answer: Result<Release, UpdateCheckError>) {
  if let Ok(release) = &answer {
    s.updates.backend_known = Some(release.clone());
  }
  s.updates.backend = Some(answer);
  s.system.install_options = install::options(&s.backend_install_version());
}

/// Keeps `version` as installed unless a newer one already is.
fn record_install(s: &mut AppSnapshot, version: &str) {
  let installed = &mut s.updates.backend_installed;
  if installed
    .as_deref()
    .is_none_or(|known| version_cmp(version, known) == Some(Ordering::Greater))
  {
    *installed = Some(version.to_owned());
  }
}

fn failed(detail: &str) -> SelfUpdateOutcome {
  SelfUpdateOutcome::Failed {
    detail: detail.to_owned(),
  }
}

fn argv(words: &[&str]) -> Vec<String> {
  words.iter().map(|&word| word.to_owned()).collect()
}

#[cfg(test)]
mod tests {
  use std::path::{Path, PathBuf};
  use std::sync::atomic::{AtomicU16, Ordering as AtomicOrdering};

  use zeroize::Zeroizing;

  use super::host::fake::{Answer, Call, FakeHost};
  use super::script::{PROLOGUE, SHELL};
  use super::updates::stub::{self, Reply};
  use super::*;
  use crate::keyring::PinStore;
  use crate::runtime::{self, Bus, CoreOptions, Env};
  use crate::session::SessionCommand;

  const PKEXEC: &str = "/usr/bin/pkexec";

  struct NoPins;

  impl PinStore for NoPins {
    fn available(&self) -> bool {
      false
    }
    fn load(&self) -> Option<Zeroizing<String>> {
      None
    }
    fn store(&self, _pin: &str) {}
    fn clear(&self) {}
  }

  /// A GP Client release newer than this build, whatever its version.
  fn newer_app() -> String {
    let mut version = semver::Version::parse(APP_VERSION).unwrap();
    version.minor += 1;
    version.patch = 0;
    version.pre = semver::Prerelease::EMPTY;
    version.build = semver::BuildMetadata::EMPTY;
    version.to_string()
  }

  /// A release candidate of this build's release, which is no update.
  fn app_candidate() -> String {
    let version = semver::Version::parse(APP_VERSION).unwrap();
    format!("{}.{}.{}-rc.1", version.major, version.minor, version.patch)
  }

  fn release(version: &str) -> Release {
    Release {
      version: version.into(),
      url: format!("https://github.com/techneut92/gp-client/releases/tag/v{version}"),
    }
  }

  fn snapshot(
    app: Option<&str>,
    backend: Option<&str>,
    gate: Option<BackendGate>,
    running: Option<&str>,
  ) -> AppSnapshot {
    let mut snapshot = AppSnapshot::default();
    snapshot.updates.app = app.map(|v| Ok(release(v)));
    if let Some(version) = backend {
      record_backend(&mut snapshot, Ok(release(version)));
    }
    snapshot.system.gate = gate;
    snapshot.system.backend = running.map(|version| BackendInfo {
      version: version.into(),
      protocol: (5, 6),
    });
    snapshot
  }

  #[test]
  fn updates_compare_by_semver() {
    let cases = [
      (
        snapshot(Some(&newer_app()), None, None, None).app_update().is_some(),
        true,
      ),
      (
        snapshot(Some(APP_VERSION), None, None, None).app_update().is_some(),
        false,
      ),
      (
        snapshot(Some(&app_candidate()), None, None, None)
          .app_update()
          .is_some(),
        false,
      ),
      (snapshot(None, None, None, None).app_update().is_some(), false),
    ];
    for (index, (found, expected)) in cases.into_iter().enumerate() {
      assert_eq!(found, expected, "app case {index}");
    }

    let ok = Some(BackendGate::Ok);
    let backend = |latest, gate, running| snapshot(None, Some(latest), gate, running).backend_update().is_some();
    assert!(backend("1.7.2", ok, Some("1.7.0 (abcdef123)")));
    assert!(!backend("1.7.0", ok, Some("1.7.0 (abcdef123)")));
    assert!(
      !backend("1.7.0", ok, Some("1.7.0+build (abcdef123)")),
      "build metadata is no update"
    );
    assert!(backend("1.7.0", ok, Some("1.7.0-rc.1 (abcdef123)")));
    assert!(
      backend("1.7.0", Some(BackendGate::TooOld), None),
      "a 1.6.x service has no version"
    );
    assert!(
      !backend("1.7.2", ok, None),
      "a service from 1.7.0 on names its version; until it is read, nothing is offered"
    );
    let too_new = Some(BackendGate::TooNew);
    assert!(!backend("1.9.0", too_new, None), "no 1.x release is newer than it");
    assert!(!backend("1.9.0", too_new, Some("2.0.0 (abcdef123)")));
    assert!(!backend("1.7.2", Some(BackendGate::Missing), None), "S2");
    assert!(!backend("1.7.2", None, None), "the gate is not read yet");
  }

  /// A failed lookup is shown as the latest answer and offers no update (S1), but an install keeps
  /// naming the release an earlier lookup found.
  #[test]
  fn a_failed_lookup_keeps_the_known_backend_release_for_installs() {
    let mut snapshot = snapshot(None, None, Some(BackendGate::TooOld), None);
    assert_eq!(snapshot.backend_install_version(), FIRST_BACKEND);
    record_backend(&mut snapshot, Err(UpdateCheckError::Unreachable));
    assert_eq!(snapshot.backend_install_version(), FIRST_BACKEND);
    record_backend(&mut snapshot, Ok(release("1.8.1")));
    assert_eq!(snapshot.backend_install_version(), "1.8.1");
    record_backend(&mut snapshot, Err(UpdateCheckError::Server));
    assert_eq!(snapshot.updates.backend, Some(Err(UpdateCheckError::Server)));
    assert_eq!(snapshot.backend_update(), None);
    assert_eq!(snapshot.backend_install_version(), "1.8.1");
    assert_eq!(snapshot.system.install_options, install::options("1.8.1"));
  }

  /// An install puts a release in place before the running service reports it, which may take until
  /// a 1.6.x process or one with a tunnel restarts; until a newer release is out, nothing is offered.
  #[test]
  fn an_installed_release_is_not_offered_again() {
    let mut too_old = snapshot(None, Some("1.7.2"), Some(BackendGate::TooOld), None);
    assert!(too_old.backend_update().is_some());
    record_install(&mut too_old, "1.7.2");
    assert_eq!(too_old.backend_update(), None, "a 1.6.x process still runs");
    record_install(&mut too_old, "1.7.0");
    assert_eq!(
      too_old.updates.backend_installed.as_deref(),
      Some("1.7.2"),
      "the newest counts"
    );
    record_backend(&mut too_old, Ok(release("1.7.3")));
    assert_eq!(too_old.backend_update().map(|r| r.version.as_str()), Some("1.7.3"));

    let mut ok = snapshot(None, Some("1.7.2"), Some(BackendGate::Ok), Some("1.7.0 (abcdef123)"));
    assert!(ok.backend_update().is_some());
    record_install(&mut ok, "1.7.2");
    assert_eq!(ok.backend_update(), None, "the service before the install still runs");
    ok.system.backend.as_mut().unwrap().version = "1.7.2 (0123abcde)".into();
    assert_eq!(ok.backend_update(), None);
  }

  #[test]
  fn the_first_snapshot_already_holds_the_install_steps() {
    let snapshot = AppSnapshot::default();
    assert_eq!(snapshot.system.install_options, install::options(FIRST_BACKEND));
    assert_eq!(snapshot.system.install_options.len(), InstallKind::ALL.len());
    assert_eq!(snapshot.manual_app_update(), None);
  }

  struct Running {
    core: CoreHandle,
    /// Where a test writes what the session actor would.
    state: Arc<CoreState>,
    host: Arc<FakeHost>,
    /// The re-checks the session actor was asked for.
    checks: Arc<AtomicU16>,
    _root: tempfile::TempDir,
  }

  /// The session actor's part here: answers a re-check with the gate in the snapshot and counts it.
  async fn session(
    state: Arc<CoreState>,
    mut commands: mpsc::UnboundedReceiver<SessionCommand>,
    checks: Arc<AtomicU16>,
  ) {
    while let Some(command) = commands.recv().await {
      if let SessionCommand::CheckBackend { reply } = command {
        checks.fetch_add(1, AtomicOrdering::SeqCst);
        let _ = reply.send(state.app.borrow().system.gate.unwrap_or(BackendGate::Missing));
      }
    }
  }

  /// A core as tests start it (design 1.6), with its files under `root`; the helper prints versions.
  fn build(root: &Path) -> runtime::Started {
    let helper = root.join("gp-client-sso");
    write_helper(&helper);
    let env = Env {
      config_file: root.join("gp-client/config.json"),
      vault_file: root.join("gp-client/identities.enc"),
      host_config_dir: None,
      current_desktop: "COSMIC".into(),
      import: None,
      flatpak: false,
      pins: Box::new(NoPins),
    };
    let options = CoreOptions {
      bus: Bus::Session,
      helper,
    };
    runtime::build(options, env, &tokio::runtime::Handle::current())
  }

  /// Core with the system task on `host` and a release server at `api`.
  fn start(host: FakeHost, api: String, timeout: Duration) -> Running {
    let root = tempfile::tempdir().unwrap();
    let started = build(root.path());
    let host = Arc::new(host);
    let lookup = Lookup {
      connect_timeout: timeout,
      timeout,
      ..Lookup::at(&api)
    };
    tokio::spawn(run(
      Arc::clone(&started.state),
      started.system,
      started.handle.clone(),
      Arc::clone(&host) as Arc<dyn Host>,
      lookup,
    ));
    let checks = Arc::new(AtomicU16::new(0));
    tokio::spawn(session(
      Arc::clone(&started.state),
      started.session,
      Arc::clone(&checks),
    ));
    Running {
      core: started.handle,
      state: started.state,
      host,
      checks,
      _root: root,
    }
  }

  fn write_helper(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(
      path,
      "#!/bin/sh\necho 'gp-client-sso 2.0.0 (GTK 4.24.1, WebKitGTK 2.54.1)'\n",
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
  }

  fn fedora(exe: &str) -> FakeHost {
    let host = FakeHost {
      exe: Some(PathBuf::from(exe)),
      ..FakeHost::default()
    };
    host.answer(
      &[SHELL, "-c", host::PROBE],
      Answer::ok("ID=fedora\nPRETTY_NAME=\"Fedora Linux 44 (Workstation Edition)\"\n"),
    );
    host.answer(
      &["dnf", "repoquery"],
      Answer::ok("copr:copr.fedorainfracloud.org:techneut92:gp-client\n"),
    );
    host.answer(&[PKEXEC], Answer::ok(""));
    host
  }

  async fn settle(core: &CoreHandle, done: impl FnMut(&AppSnapshot) -> bool) -> AppSnapshot {
    let mut app = core.app();
    tokio::time::timeout(Duration::from_secs(30), app.wait_for(done))
      .await
      .expect("snapshot did not settle")
      .expect("core stopped")
      .clone()
  }

  /// The script a host call ran: the `sh -c` argument after its proxy prologue.
  fn script_of(call: &Call) -> Option<&str> {
    let at = call.argv.iter().position(|word| word == SHELL)?;
    match &call.argv[at..] {
      [_, flag, code, name] if flag == "-c" && name == "sh" => code.strip_prefix(PROLOGUE),
      _ => None,
    }
  }

  /// The backend version the last install named, from the commands pkexec got.
  fn installed_version(host: &FakeHost) -> String {
    let calls = host.calls();
    let call = calls
      .iter()
      .rfind(|call| call.argv.first().map(String::as_str) == Some(PKEXEC))
      .expect("no install ran");
    assert_eq!(install::AS_ROOT, [PKEXEC]);
    assert_eq!(call.argv[1], SHELL, "{:?}", call.argv);
    assert!(call.input.is_some(), "the proxy settings go on stdin");
    let script = script_of(call).expect("the commands go in argv");
    let marker = "/releases/download/v";
    let start = script.find(marker).expect("no release URL") + marker.len();
    script[start..].split('/').next().unwrap().to_owned()
  }

  /// A release server that takes the connection and never answers: the start and the diagnostics go
  /// on without it, and the lookups end at their timeout (Q18, G4). An install asks once more and
  /// then names the first backend.
  #[tokio::test]
  async fn an_offline_start_never_waits_on_the_network() {
    let server = stub::serve(|_| Reply::Hang).await;
    let timeout = Duration::from_secs(4);
    let running = start(fedora("/usr/bin/gp-client"), server.url(), timeout);
    let core = &running.core;
    let begun = Instant::now();

    let snapshot = settle(core, |s| s.system.running_as.is_some()).await;
    assert_eq!(snapshot.system.install_kind, Some(InstallKind::Dnf));
    assert_eq!(
      snapshot.system.running_as,
      Some(RunningAs::Package { from_repository: true })
    );
    assert_eq!(
      snapshot.system.os_name.as_deref(),
      Some("Fedora Linux 44 (Workstation Edition)")
    );
    assert_eq!(snapshot.system.install_options, install::options(FIRST_BACKEND));
    assert_eq!(
      snapshot.manual_app_update(),
      Some(ManualUpdate::Command("sudo dnf upgrade gp-client".into()))
    );
    let report = core.diagnostics().await.unwrap();
    assert!(
      report.starts_with(&format!("GP Client {APP_VERSION} (native package, dnf)\n")),
      "{report}"
    );
    assert!(report.contains("WebKitGTK: 2.54.1; GTK: 4.24.1"), "{report}");
    assert!(core.app().borrow().updates.checking, "the lookup still waits");
    assert!(begun.elapsed() < timeout, "something waited for the release server");

    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::Installed { reboot: false }
    );
    assert_eq!(installed_version(&running.host), FIRST_BACKEND);
    assert!(begun.elapsed() < timeout * 3, "the install waited past its own lookup");

    let snapshot = settle(core, |s| !s.updates.checking).await;
    assert_eq!(snapshot.updates.app, Some(Err(UpdateCheckError::Unreachable)));
    assert_eq!(snapshot.updates.backend, Some(Err(UpdateCheckError::Unreachable)));
    assert!(server.hits() >= 3);
  }

  /// The system task as `Core::start` runs it for a test's core, on the session bus: its check at start
  /// and a forced one answer that the update server is unreachable, with no connection opened, so no
  /// test run reaches GitHub. The app's core on the system bus asks GitHub over HTTPS.
  #[tokio::test]
  async fn a_test_core_never_looks_releases_up_on_github() {
    let github = release_lookup(Bus::System);
    assert_eq!(github.api.as_deref(), Some(updates::GITHUB_API));
    assert!(github.public);
    assert_eq!(release_lookup(Bus::Session).api, None);

    let root = tempfile::tempdir().unwrap();
    let started = build(root.path());
    assert_eq!(started.state.options.bus, Bus::Session);
    tokio::spawn(handle(
      Arc::clone(&started.state),
      started.system,
      started.handle.clone(),
    ));
    let core = &started.handle;
    let unreachable = Some(Err(UpdateCheckError::Unreachable));
    let snapshot = settle(core, |s| s.updates.app.is_some() && !s.updates.checking).await;
    assert_eq!(
      (&snapshot.updates.app, &snapshot.updates.backend),
      (&unreachable, &unreachable)
    );

    let mut app = core.app();
    app.borrow_and_update();
    core.check_updates(true);
    tokio::time::timeout(Duration::from_secs(30), app.changed())
      .await
      .expect("the forced check did not start")
      .unwrap();
    let snapshot = settle(core, |s| !s.updates.checking).await;
    assert_eq!(
      (&snapshot.updates.app, &snapshot.updates.backend),
      (&unreachable, &unreachable)
    );
    assert_eq!(snapshot.backend_install_version(), FIRST_BACKEND);
  }

  /// Backend 1.7.2 is the newest the app can use, and [`newer_app`] the newest GP Client.
  fn releases(path: &str) -> Reply {
    let page = if path.contains("GlobalProtect-openconnect-dw") {
      stub::listing(&updates::BACKEND, &["v2.0.0", "v1.7.2", "v1.6.9"])
    } else {
      let (newer, current) = (format!("v{}", newer_app()), format!("v{APP_VERSION}"));
      stub::listing(&updates::APP, &[&newer, &current])
    };
    Reply::Json(200, page)
  }

  #[tokio::test]
  async fn a_lookup_moves_the_install_steps_and_the_updates_to_the_latest_releases() {
    let server = stub::serve(releases).await;
    let running = start(fedora("/usr/bin/gp-client"), server.url(), Duration::from_secs(10));
    let core = &running.core;
    let mut events = core.events();
    let snapshot = settle(core, |s| s.updates.app.is_some() && !s.updates.checking).await;
    let newer = newer_app();
    assert_eq!(snapshot.app_update().map(|r| r.version.as_str()), Some(newer.as_str()));
    assert_eq!(snapshot.backend_update(), None, "the gate is not read yet");
    assert_eq!(snapshot.system.install_options, install::options("1.7.2"));

    core.install_backend(InstallKind::Apt).await.unwrap();
    assert_eq!(installed_version(&running.host), "1.7.2");

    assert_eq!(core.update_app().await.unwrap(), SelfUpdateOutcome::OpenedReleasePage);
    assert_eq!(
      events.recv().await.unwrap(),
      CoreEvent::OpenUrl(format!("https://github.com/techneut92/gp-client/releases/tag/v{newer}"))
    );

    let hits = server.hits();
    core.check_updates(false);
    settle(core, |s| !s.updates.checking).await;
    assert_eq!(server.hits(), hits, "answered from the cache");
    core.check_updates(true);
    tokio::time::timeout(Duration::from_secs(30), async {
      while server.hits() < hits + 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    })
    .await
    .expect("a forced check asks the server again");
  }

  /// The release server answers with `status`: 200 lists backend 1.7.2, anything else is an error.
  fn switchable() -> (Arc<AtomicU16>, impl Fn(&str) -> Reply + Send + Sync + 'static) {
    let status = Arc::new(AtomicU16::new(403));
    let answer = Arc::clone(&status);
    let reply = move |path: &str| match answer.load(AtomicOrdering::SeqCst) {
      200 => releases(path),
      code => Reply::Json(code, r#"{"message":"API rate limit exceeded"}"#.into()),
    };
    (status, reply)
  }

  /// An install without a known release asks once more instead of naming 1.7.0, and a later failed
  /// check does not take the known release back to 1.7.0.
  #[tokio::test]
  async fn installs_name_the_last_backend_release_a_lookup_found() {
    let (status, reply) = switchable();
    let server = stub::serve(reply).await;
    let running = start(fedora("/usr/bin/gp-client"), server.url(), Duration::from_secs(10));
    let core = &running.core;
    let snapshot = settle(core, |s| s.updates.backend.is_some() && !s.updates.checking).await;
    assert_eq!(snapshot.updates.backend, Some(Err(UpdateCheckError::Server)));
    assert_eq!(snapshot.system.install_options, install::options(FIRST_BACKEND));

    status.store(200, AtomicOrdering::SeqCst);
    core.install_backend(InstallKind::Apt).await.unwrap();
    assert_eq!(installed_version(&running.host), "1.7.2");
    let snapshot = core.app().borrow().clone();
    assert_eq!(snapshot.backend_install_version(), "1.7.2");
    assert_eq!(snapshot.system.install_options, install::options("1.7.2"));

    status.store(403, AtomicOrdering::SeqCst);
    core.check_updates(true);
    let snapshot = settle(core, |s| {
      s.updates.backend == Some(Err(UpdateCheckError::Server)) && !s.updates.checking
    })
    .await;
    assert_eq!(snapshot.system.install_options, install::options("1.7.2"));
    core.install_backend(InstallKind::Apt).await.unwrap();
    assert_eq!(installed_version(&running.host), "1.7.2");
  }

  /// `flatpak remotes --columns=name,url` with Flathub and the remote of a bundle, which has no URL.
  const REMOTES: &str = "flathub\thttps://dl.flathub.org/repo/\nio.github.techneut92.GPClient-origin\n";

  /// This app as a Flatpak of `branch` in the `scope` installation, installed from `remote`.
  fn flatpak(scope: &str, branch: &str, remote: &str, remotes: &str) -> FakeHost {
    let root = match scope {
      "system" => "/var/lib/flatpak",
      _ => "/home/u/.local/share/flatpak",
    };
    let host = FakeHost {
      flatpak_info: Some(format!(
        "[Application]\nname=io.github.techneut92.GPClient\nruntime=runtime/org.gnome.Platform/x86_64/51\n\n\
         [Instance]\napp-path={root}/app/io.github.techneut92.GPClient/x86_64/{branch}/abc/files\nbranch={branch}\n"
      )),
      ..fedora("/app/bin/gp-client")
    };
    host.answer(&["flatpak", "info"], Answer::ok(&format!("{remote}\n")));
    host.answer(&["flatpak", "remotes"], Answer::ok(remotes));
    host
  }

  fn bundle(scope: &str) -> FakeHost {
    flatpak(scope, "master", "io.github.techneut92.GPClient-origin", REMOTES)
  }

  fn self_updated(host: &FakeHost) -> bool {
    host
      .calls()
      .iter()
      .any(|call| script_of(call).is_some_and(|script| script.contains("flatpak install")))
  }

  #[tokio::test]
  async fn a_bundle_updates_itself_in_its_own_installation_and_flathub_never_does() {
    let server = stub::serve(releases).await;
    let host = bundle("system");
    host.answer(
      &[SHELL, "-c", PROLOGUE],
      Answer::exit(4, "checksum mismatch: io.github.techneut92.GPClient.flatpak"),
    );
    let running = start(host, server.url(), Duration::from_secs(10));
    let core = &running.core;
    let snapshot = settle(core, |s| s.system.running_as.is_some()).await;
    let expected = FlatpakInstall {
      origin: FlatpakOrigin::Bundle,
      scope: Some(FlatpakScope::System),
      branch: Some("master".into()),
      runtime: Some("GNOME Platform 51".into()),
    };
    assert_eq!(snapshot.system.running_as, Some(RunningAs::Flatpak(expected)));
    let query = argv(&[
      "flatpak",
      "info",
      "--system",
      "--show-origin",
      "io.github.techneut92.GPClient//master",
    ]);
    assert!(running.host.calls().iter().any(|call| call.argv == query));

    assert_eq!(core.update_app().await.unwrap(), SelfUpdateOutcome::ChecksumMismatch);
    let calls = running.host.calls();
    let call = calls
      .iter()
      .find(|call| script_of(call).is_some_and(|script| script.contains("flatpak install")))
      .expect("no self-update ran");
    assert_eq!(call.argv[0], SHELL, "runs as the user: {:?}", call.argv);
    let script = script_of(call).unwrap();
    let download = format!("/releases/download/v{}/", newer_app());
    assert!(script.contains(&download), "{script}");
    assert!(script.contains("flatpak install --system --reinstall"), "{script}");
    let snapshot = settle(core, |s| s.updates.app.is_some()).await;
    let Some(ManualUpdate::Command(manual)) = snapshot.manual_app_update() else {
      panic!("a bundle install updates by a command");
    };
    assert!(
      manual.contains(&download),
      "the manual step names the same release: {manual}"
    );

    let flathub = flatpak("user", "stable", "flathub", REMOTES);
    let running = start(flathub, server.url(), Duration::from_secs(10));
    let outcome = running.core.update_app().await.unwrap();
    assert!(matches!(outcome, SelfUpdateOutcome::Failed { .. }), "{outcome:?}");
    assert!(!self_updated(&running.host));
    let snapshot = running.core.app().borrow().clone();
    assert_eq!(
      snapshot.manual_app_update(),
      Some(ManualUpdate::Command(
        "flatpak update --user io.github.techneut92.GPClient".into()
      ))
    );
  }

  /// R20 when the update starts: a bundle install that was reinstalled from Flathub while the app ran
  /// is not replaced by the bundle again, and the snapshot follows the origin the host reports now.
  #[tokio::test]
  async fn the_origin_is_read_again_right_before_the_self_update() {
    let server = stub::serve(releases).await;
    let host = bundle("user");
    host.answer(&[SHELL, "-c", PROLOGUE], Answer::ok(""));
    let running = start(host, server.url(), Duration::from_secs(10));
    let snapshot = settle(&running.core, |s| s.system.running_as.is_some()).await;
    assert!(
      matches!(
        snapshot.system.running_as,
        Some(RunningAs::Flatpak(FlatpakInstall {
          origin: FlatpakOrigin::Bundle,
          ..
        }))
      ),
      "{:?}",
      snapshot.system.running_as
    );

    running.host.answer(&["flatpak", "info"], Answer::ok("flathub\n"));
    let outcome = running.core.update_app().await.unwrap();
    assert!(matches!(outcome, SelfUpdateOutcome::Failed { .. }), "{outcome:?}");
    assert!(!self_updated(&running.host));
    let query = argv(&[
      "flatpak",
      "info",
      "--user",
      "--show-origin",
      "io.github.techneut92.GPClient//master",
    ]);
    let queries = running.host.calls().iter().filter(|call| call.argv == query).count();
    assert_eq!(queries, 2, "at start and before the update");
    assert_eq!(
      running.core.app().borrow().manual_app_update(),
      Some(ManualUpdate::Command(
        "flatpak update --user io.github.techneut92.GPClient".into()
      ))
    );
  }

  /// R20 by the remote's URL: Flathub's Install button without a `flathub` remote installs the stable
  /// branch from `<app id>-origin`, the name a bundle's remote has. The bundle's master branch would go
  /// in beside it, so the app neither updates itself nor offers the bundle; a remote without a URL on
  /// another branch is no release bundle either. By the remote's name: a `flathub` remote that points
  /// at a mirror is Flathub, which updates the app.
  #[tokio::test]
  async fn a_flathub_install_from_its_website_never_updates_itself() {
    let server = stub::serve(releases).await;
    let bundle_remote = "io.github.techneut92.GPClient-origin";
    for (remote, remotes, branch, origin) in [
      (
        bundle_remote,
        format!("{bundle_remote}\thttps://dl.flathub.org/repo/\n"),
        "stable",
        FlatpakOrigin::Flathub,
      ),
      (
        bundle_remote,
        format!("{bundle_remote}\n"),
        "beta",
        FlatpakOrigin::Unknown,
      ),
      (
        "flathub",
        format!("flathub\thttps://mirror.sjtu.edu.cn/flathub\n{bundle_remote}\n"),
        "stable",
        FlatpakOrigin::Flathub,
      ),
    ] {
      let host = flatpak("user", branch, remote, &remotes);
      host.answer(&[SHELL, "-c", PROLOGUE], Answer::ok(""));
      let running = start(host, server.url(), Duration::from_secs(10));
      let snapshot = settle(&running.core, |s| {
        s.updates.app.is_some() && s.system.running_as.is_some()
      })
      .await;
      let Some(RunningAs::Flatpak(install)) = &snapshot.system.running_as else {
        panic!("{:?}", snapshot.system.running_as);
      };
      assert_eq!(install.origin, origin, "{remotes}");
      assert!(snapshot.app_update().is_some(), "a newer release is out");
      let outcome = running.core.update_app().await.unwrap();
      assert!(matches!(outcome, SelfUpdateOutcome::Failed { .. }), "{outcome:?}");
      assert!(!self_updated(&running.host));
      let query = format!("io.github.techneut92.GPClient//{branch}");
      assert!(running.host.calls().iter().any(|call| call.argv.last() == Some(&query)));
      assert_eq!(
        snapshot.manual_app_update(),
        Some(ManualUpdate::Command(
          "flatpak update --user io.github.techneut92.GPClient".into()
        ))
      );
    }
  }

  /// R20 fails closed: an origin query that fails once at start never lets the bundle replace what
  /// may be a Flathub install.
  #[tokio::test]
  async fn an_unread_origin_never_updates_itself() {
    let server = stub::serve(releases).await;
    let host = bundle("user");
    host.answer(
      &["flatpak", "info"],
      Answer::exit(1, "error: Failed to connect to the session helper"),
    );
    host.answer(&[SHELL, "-c", PROLOGUE], Answer::ok(""));
    let running = start(host, server.url(), Duration::from_secs(10));
    let snapshot = settle(&running.core, |s| {
      s.updates.app.is_some() && s.system.running_as.is_some()
    })
    .await;
    assert!(
      matches!(
        snapshot.system.running_as,
        Some(RunningAs::Flatpak(FlatpakInstall {
          origin: FlatpakOrigin::Unknown,
          ..
        }))
      ),
      "{:?}",
      snapshot.system.running_as
    );
    assert!(snapshot.app_update().is_some(), "a newer release is out");
    let outcome = running.core.update_app().await.unwrap();
    assert!(matches!(outcome, SelfUpdateOutcome::Failed { .. }), "{outcome:?}");
    assert!(!self_updated(&running.host));
    assert_eq!(
      running.core.app().borrow().manual_app_update(),
      Some(ManualUpdate::Command(
        "flatpak update --user io.github.techneut92.GPClient".into()
      ))
    );
  }

  /// Only an install that put the release in place stops the offer: a cancelled one leaves it.
  #[tokio::test]
  async fn the_backend_update_ends_with_the_install_that_put_it_in_place() {
    let server = stub::serve(releases).await;
    let host = fedora("/usr/bin/gp-client");
    host.answer(
      &[PKEXEC],
      Answer::exit(126, "Error executing command as another user: Not authorized"),
    );
    let running = start(host, server.url(), Duration::from_secs(10));
    let core = &running.core;
    running.state.app.send_modify(|s| {
      s.system.gate = Some(BackendGate::Ok);
      s.system.backend = Some(BackendInfo {
        version: "1.7.0 (abcdef123)".into(),
        protocol: (5, 6),
      });
    });
    let snapshot = settle(core, |s| s.backend_update().is_some()).await;
    assert_eq!(snapshot.backend_update().map(|r| r.version.as_str()), Some("1.7.2"));
    let report = core.diagnostics().await.unwrap();
    assert!(
      report.contains("\nBackend: 1.7.0 (abcdef123), protocol 5-6, gate ok\n"),
      "{report}"
    );

    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::Cancelled
    );
    assert!(core.app().borrow().backend_update().is_some(), "nothing was installed");

    running
      .host
      .answer(&[PKEXEC], Answer::exit(3, "gpservice: a tunnel is up"));
    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::RestartPending
    );
    let snapshot = core.app().borrow().clone();
    assert_eq!(snapshot.updates.backend_installed.as_deref(), Some("1.7.2"));
    assert_eq!(snapshot.backend_update(), None);
  }

  /// The gate is read again once an install put the backend in place, before the install answers.
  #[tokio::test]
  async fn an_install_that_put_the_backend_in_place_reads_the_gate_again() {
    let server = stub::serve(|_| Reply::Json(404, "{}".into())).await;
    let host = fedora("/usr/bin/gp-client");
    host.answer(
      &[PKEXEC],
      Answer::exit(126, "Error executing command as another user: Not authorized"),
    );
    let running = start(host, server.url(), Duration::from_secs(10));
    let core = &running.core;
    let checks = || running.checks.load(AtomicOrdering::SeqCst);
    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::Cancelled
    );
    assert_eq!(checks(), 0);
    running.host.answer(&[PKEXEC], Answer::ok(""));
    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::Installed { reboot: false }
    );
    assert_eq!(checks(), 1);
    running
      .host
      .answer(&[PKEXEC], Answer::exit(3, "gpservice: a tunnel is up"));
    assert_eq!(
      core.install_backend(InstallKind::Dnf).await.unwrap(),
      InstallOutcome::RestartPending
    );
    assert_eq!(checks(), 2);
  }

  #[tokio::test]
  async fn an_install_reports_what_the_script_and_pkexec_answered() {
    let server = stub::serve(|_| Reply::Json(404, "{}".into())).await;
    let host = fedora("/usr/bin/gp-client");
    host.answer(
      &[PKEXEC],
      Answer::exit(126, "Error executing command as another user: Not authorized"),
    );
    let running = start(host, server.url(), Duration::from_secs(10));
    assert_eq!(
      running.core.install_backend(InstallKind::Zypper).await.unwrap(),
      InstallOutcome::Cancelled
    );
    assert_eq!(installed_version(&running.host), FIRST_BACKEND);
    let snapshot = settle(&running.core, |s| s.updates.backend.is_some()).await;
    assert_eq!(snapshot.updates.backend, Some(Err(UpdateCheckError::NotFound)));
  }
}
