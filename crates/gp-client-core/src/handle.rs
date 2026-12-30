//! The UI's only way into core (design 1.6). Every action is one [`Command`] on one channel; queries
//! answer on a `oneshot`. State comes back only through the snapshots.

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::config::{ConfigError, InterfaceSize, LocaleChoice, SettingsForm};
use crate::identity::Identity;
use crate::import::ImportError;
use crate::pkcs11::{self, CertInfo};
use crate::protocol::{Failure, Secret};
use crate::session::snapshot::{AppSnapshot, ConnSnapshot, CoreEvent};
use crate::session::{ChallengeAnswer, ProbeForm, ProbeOutcome, SessionCommand};
use crate::system::{BackendGate, InstallKind, InstallOutcome, RestartKind, SelfUpdateOutcome, SystemCommand};
use crate::vault::VaultError;

pub(crate) enum Command {
  Store(StoreCommand),
  Session(SessionCommand),
  System(SystemCommand),
  PinTyped(Secret),
}

type Reply<T> = oneshot::Sender<T>;

pub(crate) enum StoreCommand {
  CreateVault {
    pin: Zeroizing<String>,
    remember: bool,
    reply: Reply<Result<(), VaultError>>,
  },
  Unlock {
    pin: Zeroizing<String>,
    reply: Reply<Result<(), VaultError>>,
  },
  ResetVault {
    reply: Reply<Result<(), VaultError>>,
  },
  Identity {
    name: String,
    reply: Reply<Result<Identity, VaultError>>,
  },
  SaveIdentity {
    previous_name: Option<String>,
    identity: Box<Identity>,
    reply: Reply<Result<(), VaultError>>,
  },
  DeleteIdentity {
    name: String,
    reply: Reply<Result<(), VaultError>>,
  },
  ForgetSignIn {
    name: String,
    reply: Reply<Result<(), VaultError>>,
  },
  Select {
    name: String,
  },
  ScanCerts {
    module: String,
    reply: Reply<Vec<CertInfo>>,
  },
  SaveSettings {
    form: SettingsForm,
    reply: Reply<Result<(), ConfigError>>,
  },
  SetLocale(LocaleChoice),
  SetInterfaceSize(InterfaceSize),
  SetTrayOnline(bool),
  ImportGpgui {
    reply: Reply<Result<usize, ImportError>>,
  },
  RemovePredecessor {
    reply: Reply<Result<(), ImportError>>,
  },
}

#[derive(Clone)]
pub struct CoreHandle {
  commands: mpsc::UnboundedSender<Command>,
  conn: watch::Receiver<ConnSnapshot>,
  app: watch::Receiver<AppSnapshot>,
  events: broadcast::Sender<CoreEvent>,
  runtime: tokio::runtime::Handle,
}

impl CoreHandle {
  pub(crate) fn new(
    commands: mpsc::UnboundedSender<Command>,
    conn: watch::Receiver<ConnSnapshot>,
    app: watch::Receiver<AppSnapshot>,
    events: broadcast::Sender<CoreEvent>,
    runtime: tokio::runtime::Handle,
  ) -> Self {
    Self {
      commands,
      conn,
      app,
      events,
      runtime,
    }
  }

  #[cfg_attr(windows, allow(dead_code, reason = "nothing on Windows calls it yet"))]
  pub(crate) fn runtime(&self) -> &tokio::runtime::Handle {
    &self.runtime
  }

  fn send(&self, command: Command) {
    if self.commands.send(command).is_err() {
      tracing::error!("core is gone; command dropped");
    }
  }

  fn ask<T>(&self, command: impl FnOnce(Reply<T>) -> Command) -> oneshot::Receiver<T> {
    let (reply, answer) = oneshot::channel();
    self.send(command(reply));
    answer
  }

  fn store<T>(&self, command: impl FnOnce(Reply<T>) -> StoreCommand) -> oneshot::Receiver<T> {
    self.ask(|reply| Command::Store(command(reply)))
  }

  fn session(&self, command: SessionCommand) {
    self.send(Command::Session(command));
  }

  fn system(&self, command: SystemCommand) {
    self.send(Command::System(command));
  }

  pub fn conn(&self) -> watch::Receiver<ConnSnapshot> {
    self.conn.clone()
  }

  pub fn app(&self) -> watch::Receiver<AppSnapshot> {
    self.app.clone()
  }

  pub fn events(&self) -> broadcast::Receiver<CoreEvent> {
    self.events.subscribe()
  }

  pub fn create_vault(&self, pin: Zeroizing<String>, remember: bool) -> oneshot::Receiver<Result<(), VaultError>> {
    self.store(|reply| StoreCommand::CreateVault { pin, remember, reply })
  }

  pub fn unlock(&self, pin: Zeroizing<String>) -> oneshot::Receiver<Result<(), VaultError>> {
    self.store(|reply| StoreCommand::Unlock { pin, reply })
  }

  pub fn reset_vault(&self) -> oneshot::Receiver<Result<(), VaultError>> {
    self.store(|reply| StoreCommand::ResetVault { reply })
  }

  /// The full identity, secrets included: for the editor only.
  pub fn identity(&self, name: &str) -> oneshot::Receiver<Result<Identity, VaultError>> {
    let name = name.to_owned();
    self.store(|reply| StoreCommand::Identity { name, reply })
  }

  /// Adds an identity, or replaces `previous_name` (a rename included) in one write.
  pub fn save_identity(
    &self,
    previous_name: Option<String>,
    identity: Identity,
  ) -> oneshot::Receiver<Result<(), VaultError>> {
    let identity = Box::new(identity);
    self.store(|reply| StoreCommand::SaveIdentity {
      previous_name,
      identity,
      reply,
    })
  }

  pub fn delete_identity(&self, name: &str) -> oneshot::Receiver<Result<(), VaultError>> {
    let name = name.to_owned();
    self.store(|reply| StoreCommand::DeleteIdentity { name, reply })
  }

  pub fn forget_sign_in(&self, name: &str) -> oneshot::Receiver<Result<(), VaultError>> {
    let name = name.to_owned();
    self.store(|reply| StoreCommand::ForgetSignIn { name, reply })
  }

  pub fn select(&self, name: &str) {
    self.send(Command::Store(StoreCommand::Select { name: name.to_owned() }));
  }

  pub fn connect(&self, name: &str) {
    self.session(SessionCommand::Connect { name: name.to_owned() });
  }

  /// Always accepted; cancels everything in flight.
  pub fn disconnect(&self) {
    self.session(SessionCommand::Disconnect);
  }

  pub fn answer(&self, answer: ChallengeAnswer) {
    self.session(SessionCommand::Answer(answer));
  }

  pub fn extend_session(&self) {
    self.session(SessionCommand::ExtendSession);
  }

  /// Starts or stops the statistics polling of the details panel.
  pub fn set_details_open(&self, open: bool) {
    self.session(SessionCommand::SetDetailsOpen(open));
  }

  /// The user typed `pin` in the editor. A card can get it with the next [`CoreHandle::probe`] or connect, also when one
  /// refused it before, but not when one called it incorrect.
  pub fn pin_typed(&self, pin: Secret) {
    self.send(Command::PinTyped(pin));
  }

  pub fn probe(&self, form: ProbeForm) -> oneshot::Receiver<ProbeOutcome> {
    let form = Box::new(form);
    self.ask(|reply| Command::Session(SessionCommand::Probe { form, reply }))
  }

  /// The local PKCS#11 modules that exist: a few `stat` calls, answered directly.
  pub fn pkcs11_modules(&self) -> Vec<String> {
    pkcs11::available_modules()
  }

  pub fn scan_certs(&self, module: &str) -> oneshot::Receiver<Vec<CertInfo>> {
    let module = module.to_owned();
    self.store(|reply| StoreCommand::ScanCerts { module, reply })
  }

  pub fn vpnc_scripts(&self) -> oneshot::Receiver<Result<Vec<String>, Failure>> {
    self.ask(|reply| Command::Session(SessionCommand::VpncScripts { reply }))
  }

  /// Re-check on the gate screens: reads the backend gate again, which may start the service, and
  /// answers it; `app().system.gate` follows.
  pub fn check_backend(&self) -> oneshot::Receiver<BackendGate> {
    self.ask(|reply| Command::Session(SessionCommand::CheckBackend { reply }))
  }

  pub fn save_settings(&self, form: SettingsForm) -> oneshot::Receiver<Result<(), ConfigError>> {
    self.store(|reply| StoreCommand::SaveSettings { form, reply })
  }

  pub fn set_locale(&self, choice: LocaleChoice) {
    self.send(Command::Store(StoreCommand::SetLocale(choice)));
  }

  pub fn set_interface_size(&self, size: InterfaceSize) {
    self.send(Command::Store(StoreCommand::SetInterfaceSize(size)));
  }

  /// The tray's watcher came or went; decides whether closing the main window hides or quits.
  pub fn set_tray_online(&self, online: bool) {
    self.send(Command::Store(StoreCommand::SetTrayOnline(online)));
  }

  pub fn check_updates(&self, force: bool) {
    self.system(SystemCommand::CheckUpdates { force });
  }

  pub fn install_backend(&self, kind: InstallKind) -> oneshot::Receiver<InstallOutcome> {
    self.ask(|reply| Command::System(SystemCommand::InstallBackend { kind, reply }))
  }

  pub fn update_app(&self) -> oneshot::Receiver<SelfUpdateOutcome> {
    self.ask(|reply| Command::System(SystemCommand::UpdateApp { reply }))
  }

  pub fn restart(&self, what: RestartKind) {
    self.system(SystemCommand::Restart(what));
  }

  pub fn diagnostics(&self) -> oneshot::Receiver<String> {
    self.ask(|reply| Command::System(SystemCommand::Diagnostics { reply }))
  }

  /// Imports the gpgui data, then removes the predecessor; answers how many files were imported.
  pub fn import_gpgui(&self) -> oneshot::Receiver<Result<usize, ImportError>> {
    self.store(|reply| StoreCommand::ImportGpgui { reply })
  }

  /// "Start fresh": removes the predecessor without importing.
  pub fn remove_predecessor(&self) -> oneshot::Receiver<Result<(), ImportError>> {
    self.store(|reply| StoreCommand::RemovePredecessor { reply })
  }

  /// Disconnects first, 3 s at most.
  pub fn quit(&self) -> oneshot::Receiver<()> {
    self.ask(|reply| Command::Session(SessionCommand::Quit { reply }))
  }

  /// A `globalprotectcallback:` URL forwarded by another instance; answers whether a waiting sign-in
  /// took it, which is the sender's reply (2.8).
  pub(crate) fn callback(&self, url: String) -> oneshot::Receiver<bool> {
    self.ask(|reply| Command::Session(SessionCommand::Callback { url, reply }))
  }
}

/// What a handle of [`CoreHandle::unserved`] sent, in order.
#[cfg(any(test, feature = "test-support"))]
pub struct Sent {
  commands: mpsc::UnboundedReceiver<Command>,
  _runtime: tokio::runtime::Runtime,
}

#[cfg(any(test, feature = "test-support"))]
impl Sent {
  /// The name of the [`CoreHandle`] method that sent the next command; a reply it waits for is dropped.
  pub fn try_next(&mut self) -> Option<&'static str> {
    self.next_held().map(|held| held.name())
  }

  /// The next command, held so the test can read it and answer it.
  pub fn next_held(&mut self) -> Option<Held> {
    self.commands.try_recv().ok().map(Held)
  }

  /// Like [`Sent::try_next`], followed by what sets two commands of one method apart and is no secret:
  /// the kind of an answer, its gateway, the flag of `set_details_open`, and the percentage of
  /// `set_interface_size`.
  pub fn try_next_detail(&mut self) -> Option<String> {
    self.next_held().map(|held| match held.0.detail() {
      Some(detail) => format!("{} {detail}", held.name()),
      None => held.name().to_owned(),
    })
  }
}

/// A command from [`Sent::next_held`]; dropping it drops the reply it waits for.
#[cfg(any(test, feature = "test-support"))]
pub struct Held(Command);

#[cfg(any(test, feature = "test-support"))]
impl Held {
  pub fn name(&self) -> &'static str {
    self.0.name()
  }

  /// What `save_identity` carries: the name it replaces and the identity.
  pub fn saved(&self) -> Option<(Option<&str>, &Identity)> {
    match &self.0 {
      Command::Store(StoreCommand::SaveIdentity {
        previous_name,
        identity,
        ..
      }) => Some((previous_name.as_deref(), identity)),
      _ => None,
    }
  }

  /// The form `probe` carries.
  pub fn probed(&self) -> Option<&ProbeForm> {
    match &self.0 {
      Command::Session(SessionCommand::Probe { form, .. }) => Some(form),
      _ => None,
    }
  }

  /// Answers `save_identity`, `delete_identity` or `forget_sign_in`.
  pub fn answer_vault(self, result: Result<(), VaultError>) {
    match self.0 {
      Command::Store(
        StoreCommand::SaveIdentity { reply, .. }
        | StoreCommand::DeleteIdentity { reply, .. }
        | StoreCommand::ForgetSignIn { reply, .. },
      ) => drop(reply.send(result)),
      other => panic!("{} has no vault answer", other.name()),
    }
  }

  pub fn answer_probe(self, outcome: ProbeOutcome) {
    match self.0 {
      Command::Session(SessionCommand::Probe { reply, .. }) => drop(reply.send(outcome)),
      other => panic!("{} is no probe", other.name()),
    }
  }

  pub fn answer_scripts(self, scripts: Result<Vec<String>, Failure>) {
    match self.0 {
      Command::Session(SessionCommand::VpncScripts { reply }) => drop(reply.send(scripts)),
      other => panic!("{} is no vpnc_scripts", other.name()),
    }
  }

  pub fn answer_certs(self, certs: Vec<CertInfo>) {
    match self.0 {
      Command::Store(StoreCommand::ScanCerts { reply, .. }) => drop(reply.send(certs)),
      other => panic!("{} is no scan_certs", other.name()),
    }
  }
}

#[cfg(any(test, feature = "test-support"))]
impl CoreHandle {
  /// A handle over `conn` and `app` that nothing serves, for tests: its commands go to [`Sent`].
  pub fn unserved(conn: watch::Receiver<ConnSnapshot>, app: watch::Receiver<AppSnapshot>) -> (Self, Sent) {
    let runtime = tokio::runtime::Builder::new_current_thread()
      .build()
      .expect("a current-thread runtime");
    let (commands, rx) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(4);
    let handle = Self::new(commands, conn, app, events, runtime.handle().clone());
    (
      handle,
      Sent {
        commands: rx,
        _runtime: runtime,
      },
    )
  }
}

#[cfg(any(test, feature = "test-support"))]
impl Command {
  fn detail(&self) -> Option<String> {
    match self {
      Command::Session(SessionCommand::Answer(answer)) => Some(match answer {
        ChallengeAnswer::Pin { .. } => "pin".into(),
        ChallengeAnswer::Mfa { .. } => "mfa".into(),
        ChallengeAnswer::Gateway { address, always, .. } => format!("gateway {address} always={always}"),
        ChallengeAnswer::GatewayAuto { .. } => "gateway_auto".into(),
        ChallengeAnswer::GatewayPassword { .. } => "gateway_password".into(),
        ChallengeAnswer::PastedCallback(_) => "pasted_callback".into(),
        ChallengeAnswer::AllowAdapters => "allow_adapters".into(),
        ChallengeAnswer::Cancel => "cancel".into(),
      }),
      Command::Session(SessionCommand::SetDetailsOpen(open)) => Some(open.to_string()),
      Command::Store(StoreCommand::SetInterfaceSize(size)) => Some(size.percent().to_string()),
      _ => None,
    }
  }

  fn name(&self) -> &'static str {
    match self {
      Command::Store(c) => match c {
        StoreCommand::CreateVault { .. } => "create_vault",
        StoreCommand::Unlock { .. } => "unlock",
        StoreCommand::ResetVault { .. } => "reset_vault",
        StoreCommand::Identity { .. } => "identity",
        StoreCommand::SaveIdentity { .. } => "save_identity",
        StoreCommand::DeleteIdentity { .. } => "delete_identity",
        StoreCommand::ForgetSignIn { .. } => "forget_sign_in",
        StoreCommand::Select { .. } => "select",
        StoreCommand::ScanCerts { .. } => "scan_certs",
        StoreCommand::SaveSettings { .. } => "save_settings",
        StoreCommand::SetLocale(_) => "set_locale",
        StoreCommand::SetInterfaceSize(_) => "set_interface_size",
        StoreCommand::SetTrayOnline(_) => "set_tray_online",
        StoreCommand::ImportGpgui { .. } => "import_gpgui",
        StoreCommand::RemovePredecessor { .. } => "remove_predecessor",
      },
      Command::Session(c) => match c {
        SessionCommand::Connect { .. } => "connect",
        SessionCommand::Disconnect => "disconnect",
        SessionCommand::Answer(_) => "answer",
        SessionCommand::ExtendSession => "extend_session",
        SessionCommand::SetDetailsOpen(_) => "set_details_open",
        SessionCommand::Probe { .. } => "probe",
        SessionCommand::VpncScripts { .. } => "vpnc_scripts",
        SessionCommand::CheckBackend { .. } => "check_backend",
        SessionCommand::Callback { .. } => "callback",
        SessionCommand::Quit { .. } => "quit",
      },
      Command::System(c) => match c {
        SystemCommand::CheckUpdates { .. } => "check_updates",
        SystemCommand::InstallBackend { .. } => "install_backend",
        SystemCommand::UpdateApp { .. } => "update_app",
        SystemCommand::Restart(_) => "restart",
        SystemCommand::Diagnostics { .. } => "diagnostics",
      },
      Command::PinTyped(_) => "pin_typed",
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_action_sends_exactly_one_command_of_its_own() {
    let (_, conn) = watch::channel(ConnSnapshot::default());
    let (_, app) = watch::channel(AppSnapshot::default());
    let (core, mut sent) = CoreHandle::unserved(conn, app);
    let settings = SettingsForm {
      tray_icon: crate::config::TrayIcon::Ring,
      run_at_startup: false,
      start_minimized: false,
      remember_unlock: false,
    };
    type Call = Box<dyn Fn(&CoreHandle)>;
    let calls: Vec<(&str, Call)> = vec![
      (
        "create_vault",
        Box::new(|c| drop(c.create_vault(Zeroizing::new("0000".into()), true))),
      ),
      ("unlock", Box::new(|c| drop(c.unlock(Zeroizing::new("0000".into()))))),
      ("reset_vault", Box::new(|c| drop(c.reset_vault()))),
      ("identity", Box::new(|c| drop(c.identity("a")))),
      (
        "save_identity",
        Box::new(|c| drop(c.save_identity(None, Identity::default()))),
      ),
      ("delete_identity", Box::new(|c| drop(c.delete_identity("a")))),
      ("forget_sign_in", Box::new(|c| drop(c.forget_sign_in("a")))),
      ("select", Box::new(|c| c.select("a"))),
      ("connect", Box::new(|c| c.connect("a"))),
      ("disconnect", Box::new(CoreHandle::disconnect)),
      ("answer", Box::new(|c| c.answer(ChallengeAnswer::Cancel))),
      ("extend_session", Box::new(CoreHandle::extend_session)),
      ("set_details_open", Box::new(|c| c.set_details_open(true))),
      ("pin_typed", Box::new(|c| c.pin_typed(Secret::new("0000")))),
      (
        "probe",
        Box::new(|c| {
          drop(c.probe(ProbeForm {
            draft: Identity::default(),
          }))
        }),
      ),
      ("scan_certs", Box::new(|c| drop(c.scan_certs("/m.so")))),
      ("vpnc_scripts", Box::new(|c| drop(c.vpnc_scripts()))),
      ("check_backend", Box::new(|c| drop(c.check_backend()))),
      (
        "save_settings",
        Box::new(move |c| drop(c.save_settings(settings.clone()))),
      ),
      ("set_locale", Box::new(|c| c.set_locale(LocaleChoice::System))),
      (
        "set_interface_size",
        Box::new(|c| c.set_interface_size(InterfaceSize::default())),
      ),
      ("set_tray_online", Box::new(|c| c.set_tray_online(true))),
      ("check_updates", Box::new(|c| c.check_updates(true))),
      (
        "install_backend",
        Box::new(|c| drop(c.install_backend(InstallKind::Dnf))),
      ),
      ("update_app", Box::new(|c| drop(c.update_app()))),
      ("restart", Box::new(|c| c.restart(RestartKind::App))),
      ("diagnostics", Box::new(|c| drop(c.diagnostics()))),
      ("import_gpgui", Box::new(|c| drop(c.import_gpgui()))),
      ("remove_predecessor", Box::new(|c| drop(c.remove_predecessor()))),
      ("quit", Box::new(|c| drop(c.quit()))),
      (
        "callback",
        Box::new(|c| drop(c.callback("globalprotectcallback:x".into()))),
      ),
    ];
    for (name, call) in &calls {
      call(&core);
      assert_eq!(sent.try_next(), Some(*name));
      assert_eq!(sent.try_next(), None, "{name} sent more than one command");
    }
    assert!(core.pkcs11_modules().iter().all(|m| std::path::Path::new(m).exists()));
    assert_eq!(sent.try_next(), None);
  }

  #[test]
  fn the_detail_tells_answers_and_the_details_flag_apart() {
    let (_, conn) = watch::channel(ConnSnapshot::default());
    let (_, app) = watch::channel(AppSnapshot::default());
    let (core, mut sent) = CoreHandle::unserved(conn, app);
    core.answer(ChallengeAnswer::GatewayAuto { prompt_id: 1 });
    core.answer(ChallengeAnswer::Gateway {
      prompt_id: 1,
      address: "gw".into(),
      always: true,
    });
    core.set_details_open(false);
    core.disconnect();
    assert_eq!(sent.try_next_detail().as_deref(), Some("answer gateway_auto"));
    assert_eq!(sent.try_next_detail().as_deref(), Some("answer gateway gw always=true"));
    assert_eq!(sent.try_next_detail().as_deref(), Some("set_details_open false"));
    assert_eq!(sent.try_next_detail().as_deref(), Some("disconnect"));
  }

  #[test]
  fn a_held_command_shows_what_it_carries_and_takes_its_answer() {
    let (_, conn) = watch::channel(ConnSnapshot::default());
    let (_, app) = watch::channel(AppSnapshot::default());
    let (core, mut sent) = CoreHandle::unserved(conn, app);
    let identity = Identity {
      name: "b".into(),
      ..Identity::default()
    };
    let mut saved = core.save_identity(Some("a".into()), identity.clone());
    let held = sent.next_held().expect("a command");
    assert_eq!(held.saved(), Some((Some("a"), &identity)));
    assert!(held.probed().is_none());
    held.answer_vault(Err(VaultError::DuplicateName));
    assert_eq!(saved.try_recv(), Ok(Err(VaultError::DuplicateName)));

    let mut probed = core.probe(ProbeForm {
      draft: identity.clone(),
    });
    let held = sent.next_held().expect("a command");
    assert_eq!(held.probed().map(|form| &form.draft), Some(&identity));
    held.answer_probe(ProbeOutcome::Saml {
      supports_browser: false,
    });
    assert!(probed.try_recv().is_ok());

    let mut scripts = core.vpnc_scripts();
    sent
      .next_held()
      .expect("a command")
      .answer_scripts(Ok(vec!["/etc/vpnc/x".into()]));
    assert_eq!(scripts.try_recv(), Ok(Ok(vec!["/etc/vpnc/x".to_owned()])));

    let mut certs = core.scan_certs("/m.so");
    sent.next_held().expect("a command").answer_certs(Vec::new());
    assert_eq!(certs.try_recv(), Ok(Vec::new()));
  }
}
