//! A core for tests (design 7.2): its store and system task are the real ones, on a [`FakeHost`] and a
//! release server on loopback, with its files in a temporary directory, and without a keyring. Its
//! session actor only answers a re-check of the backend with the gate a test wrote. Core's own tests
//! and those of the crates above it use it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::host::{Host, PROBE};
use super::install::AS_ROOT;
use super::script::{PROLOGUE, SHELL};
use super::updates::{APP, BACKEND, Lookup, stub};
use super::{BackendGate, run};
use crate::CoreHandle;
#[cfg(windows)]
use crate::cards::Cards;
use crate::keyring::PinStore;
use crate::runtime::{self, Bus, CoreOptions, CoreState, Env, LookForAdapters, lock};
use crate::session::SessionCommand;
#[cfg(windows)]
use crate::session::snapshot::Phase;
use crate::session::snapshot::{AppSnapshot, OtherAdapter};
#[cfg(windows)]
use crate::sso::handler::Links;

#[cfg(windows)]
pub use super::host::fake::Elevated;
pub use super::host::fake::{Answer, Call, FakeHost};
pub use super::updates::stub::{Reply, Server, serve};
#[cfg(windows)]
pub use crate::cards::test_cards::TestCards;

/// The start of the backend install, which runs through pkexec.
pub const INSTALL: &[&str] = AS_ROOT;
/// The start of the Flatpak self-update, which runs as the user.
pub const SELF_UPDATE: &[&str] = &[SHELL, "-c", PROLOGUE];
/// `flatpak remotes --columns=name,url` with Flathub and the remote of a bundle, which has no URL.
pub const REMOTES: &str = "flathub\thttps://dl.flathub.org/repo/\nio.github.techneut92.GPClient-origin\n";

/// A page of GP Client's releases: the complete release of each tag.
pub fn app_releases(tags: &[&str]) -> String {
  stub::listing(&APP, tags)
}

/// A page of the backend's releases: the complete release of each tag.
pub fn backend_releases(tags: &[&str]) -> String {
  stub::listing(&BACKEND, tags)
}

/// What a release server answers that has one release of the backend, with `program` for Windows, and none of this app.
#[cfg(windows)]
pub fn program_release(version: &str, program: &'static [u8]) -> impl Fn(&str) -> Reply + Send + Sync + use<> {
  let name = super::install::program(version);
  let page = backend_releases(&[&format!("v{version}")]);
  let base = format!("/{}/releases/download/v{version}", BACKEND.slug);
  let sums = format!("{}  {name}\n", crate::installer::sha256(program).expect("CNG answers"));
  move |path| match path.strip_prefix(&base) {
    Some("/SHA256SUMS") => Reply::Bytes(sums.clone().into()),
    Some(asset) if asset[1..] == name => Reply::Bytes(program.to_vec()),
    Some(_) => Reply::Json(404, String::new()),
    None if for_backend(path) => Reply::Json(200, page.clone()),
    None => Reply::Json(200, "[]".into()),
  }
}

/// Whether a request to the release server asks for the backend's releases.
pub fn for_backend(path: &str) -> bool {
  stub::asks_for(&BACKEND, path)
}

/// A Fedora host where GP Client came from COPR, at `exe`; the backend install succeeds.
pub fn fedora(exe: &str) -> FakeHost {
  let host = FakeHost {
    exe: Some(PathBuf::from(exe)),
    ..FakeHost::default()
  };
  host.answer(
    &[SHELL, "-c", PROBE],
    Answer::ok("ID=fedora\nPRETTY_NAME=\"Fedora Linux 44 (Workstation Edition)\"\n"),
  );
  host.answer(
    &["dnf", "repoquery"],
    Answer::ok("copr:copr.fedorainfracloud.org:techneut92:gp-client\n"),
  );
  host.answer(INSTALL, Answer::ok(""));
  host
}

/// This app as the installer put it on Windows.
#[cfg(windows)]
pub fn windows() -> FakeHost {
  let programs = PathBuf::from(std::env::var_os("ProgramFiles").expect("Windows names the folder"));
  FakeHost {
    exe: Some(programs.join(r"GP Client\gp-client.exe")),
    os_name: Some("Windows 11 Pro".into()),
    ..FakeHost::default()
  }
}

/// An image-based Fedora host, where a backend install takes a reboot.
pub fn fedora_atomic(exe: &str) -> FakeHost {
  let host = fedora(exe);
  host.answer(
    &[SHELL, "-c", PROBE],
    Answer::ok("GP_CLIENT_OSTREE=1\nID=fedora\nPRETTY_NAME=\"Fedora Linux 44.20261201.0 (Silverblue)\"\n"),
  );
  host
}

/// This app as a Flatpak of `branch` in the `scope` installation (`system` or `user`), installed from
/// `remote`, on Fedora.
pub fn flatpak(scope: &str, branch: &str, remote: &str, remotes: &str) -> FakeHost {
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

/// This app as the GitHub release's bundle in the `scope` installation, which updates itself.
pub fn bundle(scope: &str) -> FakeHost {
  flatpak(scope, "master", "io.github.techneut92.GPClient-origin", REMOTES)
}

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

/// The files of core and the host's `~/.config` under `root`.
fn env(root: &Path) -> Env {
  Env {
    config_file: root.join("gp-client/config.json"),
    vault_file: root.join("gp-client/identities.enc"),
    host_config_dir: Some(root.join("host-config")),
    #[cfg(windows)]
    run_key: None,
    #[cfg(windows)]
    links: None,
    #[cfg(windows)]
    cards: Cards::Test(TestCards::default()),
    other_adapters: None,
    #[cfg(windows)]
    updates_dir: root.join("updates"),
    current_desktop: "COSMIC".into(),
    import: None,
    flatpak: false,
    pins: Box::new(NoPins),
  }
}

/// The network adapters of other programs that a tunnel can hit, as a test has them. Each clone is the same list.
#[derive(Clone, Default)]
pub struct TestAdapters(Arc<Mutex<Option<Vec<OtherAdapter>>>>);

impl TestAdapters {
  /// Each with its device instance ID and its name.
  pub fn set(&self, adapters: &[(&str, &str)]) {
    let adapters = adapters.iter().map(|(id, name)| OtherAdapter {
      id: (*id).to_owned(),
      name: (*name).to_owned(),
    });
    *lock(&self.0) = Some(adapters.collect());
  }

  /// The look at them fails from now on.
  pub fn fail(&self) {
    *lock(&self.0) = None;
  }

  fn look(self) -> LookForAdapters {
    Arc::new(move || lock(&self.0).clone().expect("the look fails"))
  }
}

/// Starts core as the app does, but in `root` and without the keyring, where a tunnel can hit `adapters`.
#[cfg(unix)]
pub fn start_with_adapters(root: &Path, options: CoreOptions, adapters: TestAdapters) -> anyhow::Result<CoreHandle> {
  let env = Env {
    other_adapters: Some(adapters.look()),
    ..env(root)
  };
  runtime::Core::start_in(options, env)
}

/// Starts core as the app does, but in `root` and without the keyring and the registry. The tests of the
/// session need it on Windows, where a process of their own has no profile of its own.
#[cfg(windows)]
pub fn start(root: &Path, options: CoreOptions) -> anyhow::Result<CoreHandle> {
  runtime::Core::start_in(options, env(root))
}

/// [`start`], where a sign-in in the browser ends with links of `scheme`, a name of the test's own, that start this
/// program with `arguments`, where Windows lists `cards`, and where a tunnel can hit `adapters`.
#[cfg(windows)]
pub fn start_with_links(
  root: &Path,
  options: CoreOptions,
  scheme: &str,
  arguments: &str,
  cards: TestCards,
  adapters: Option<TestAdapters>,
) -> anyhow::Result<CoreHandle> {
  let links = Links {
    scheme: scheme.to_owned(),
    arguments: arguments.to_owned(),
  };
  let env = Env {
    links: Some(links),
    cards: Cards::Test(cards),
    other_adapters: adapters.map(TestAdapters::look),
    ..env(root)
  };
  runtime::Core::start_in(options, env)
}

/// [`start`] on `host`, with the release server at `api`. Within a tokio runtime.
#[cfg(windows)]
pub fn start_with_updates(root: &Path, options: CoreOptions, host: FakeHost, api: &str) -> CoreHandle {
  let started = runtime::build(options, env(root), &tokio::runtime::Handle::current());
  tokio::spawn(crate::session::handle(Arc::clone(&started.state), started.session));
  let lookup = Lookup {
    may_find_none: true,
    ..Lookup::at(api)
  };
  let handle = started.handle.clone();
  tokio::spawn(run(started.state, started.system, handle, Arc::new(host), lookup));
  started.handle
}

/// A core as tests start it (design 1.6), in `root`; the sign-in helper prints versions. Within a tokio
/// runtime.
pub(crate) fn build(root: &Path) -> runtime::Started {
  let helper = root.join("gp-client-sso");
  write_helper(&helper);
  let options = CoreOptions {
    bus: Bus::Session,
    helper,
  };
  runtime::build(options, env(root), &tokio::runtime::Handle::current())
}

/// Windows starts no script by this name, so there the versions stay unknown.
#[cfg(windows)]
fn write_helper(_path: &Path) {}

#[cfg(unix)]
fn write_helper(path: &Path) {
  use std::os::unix::fs::PermissionsExt;
  std::fs::write(
    path,
    "#!/bin/sh\necho 'gp-client-sso 2.0.0 (GTK 4.24.1, WebKitGTK 2.54.1)'\n",
  )
  .expect("the helper is written");
  std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("the helper is executable");
}

/// The session actor's part here: answers a re-check with the gate in the snapshot and counts it.
async fn session(state: Arc<CoreState>, mut commands: mpsc::UnboundedReceiver<SessionCommand>, checks: Arc<AtomicU16>) {
  while let Some(command) = commands.recv().await {
    if let SessionCommand::CheckBackend { reply } = command {
      checks.fetch_add(1, Ordering::SeqCst);
      let _ = reply.send(state.app.borrow().system.gate.unwrap_or(BackendGate::Missing));
    }
  }
}

/// A started core; it stops with the runtime it was started on.
pub struct Served {
  pub core: CoreHandle,
  pub host: Arc<FakeHost>,
  state: Arc<CoreState>,
  checks: Arc<AtomicU16>,
  root: tempfile::TempDir,
}

impl Served {
  /// Starts core on the current tokio runtime with the system task on `host` and the release server at
  /// `api`, whose lookups give up after `timeout`.
  pub fn start(host: FakeHost, api: &str, timeout: Duration) -> Self {
    let root = tempfile::tempdir().expect("a temporary directory");
    let started = build(root.path());
    let host = Arc::new(host);
    let lookup = Lookup {
      connect_timeout: timeout,
      timeout,
      may_find_none: host.os_name.is_some(),
      ..Lookup::at(api)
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
    Self {
      core: started.handle,
      host,
      state: started.state,
      checks,
      root,
    }
  }

  /// Writes what the session actor would, such as the backend gate and the running service's version.
  pub fn publish(&self, change: impl FnOnce(&mut AppSnapshot)) {
    self.state.app.send_modify(change);
  }

  /// The phase of the connection, as the session actor would write it.
  #[cfg(windows)]
  pub fn connection(&self, phase: Phase) {
    self.state.conn.send_modify(|conn| conn.phase = phase);
  }

  /// The re-checks of the backend gate the session actor was asked for.
  pub fn checks(&self) -> u16 {
    self.checks.load(Ordering::SeqCst)
  }

  /// Where core keeps its config and vault, `gp-client/`, and the host's `~/.config`, `host-config/`.
  pub fn root(&self) -> &Path {
    self.root.path()
  }
}
