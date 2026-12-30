//! The one store (design 1.5): the core's snapshots and events bridged into a GPUI entity, the UI
//! state that outlives window re-creation, and the reveal and extension-result edges derived from
//! snapshots, each computed once. Core's notices go to the desktop through one [`Notifier`] (1.14).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gp_client_core::config::ConfigError;
use gp_client_core::identity::Identity;
#[cfg(unix)]
use gp_client_core::notify::Notifier;
use gp_client_core::protocol::{DisconnectReason, Extension};
use gp_client_core::session::snapshot::{AppSnapshot, Challenge, ConnSnapshot, CoreEvent, Phase};
use gp_client_core::system::{BackendGate, InstallKind, InstallOutcome, RestartKind, SelfUpdateOutcome};
use gp_client_core::vault::VaultError;
use gp_client_core::{CertInfo, CoreHandle, ImportError};
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Pixels, Point, Task};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{oneshot, watch};
use zeroize::{Zeroize as _, Zeroizing};

#[cfg(windows)]
use crate::platform::notify::Notifier;
use crate::theme::motion::{EXTENSION_RESULT_VISIBLE, RECHECK_RESET, T_RECHECK_ROTATE};
use crate::{i18n, platform, windows};

/// Settings sections, in rail order; General is the default (S22).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum SettingsTab {
  Identities,
  #[default]
  General,
  Support,
  About,
}

/// What the main window shows beyond what the snapshots decide: the import, backend, setup and lock
/// screens follow `AppSnapshot`, the hero and cards follow `ConnSnapshot`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MainRoute {
  #[default]
  Status,
  /// The connection details in place of the connected card's body (1.18).
  Details,
}

/// A second open of another identity within this time discards unsaved edits (M17).
pub(crate) const DISCARD_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub(crate) struct EditorState {
  /// The identity the editor shows; `None` is a new identity.
  pub identity: Option<String>,
  /// The form as edited; `None` until the editor has loaded it.
  pub draft: Option<Identity>,
  pub dirty: bool,
  /// Another identity asked for while the draft is dirty, and when: the editor shows
  /// `manager_unsaved_switch` until the same request comes again within [`DISCARD_WINDOW`].
  pub pending: Option<(Option<String>, Instant)>,
  /// The rest of what the editor shows for this opening.
  pub session: crate::views::editor::Session,
}

impl EditorState {
  /// Opens `identity` unless that drops unsaved edits of another one, which takes a second request
  /// within [`DISCARD_WINDOW`] (M17). Returns whether the editor now shows `identity`.
  pub(crate) fn open(&mut self, identity: Option<String>, now: Instant) -> bool {
    if identity == self.identity {
      self.pending = None;
      return true;
    }
    let confirmed = self
      .pending
      .as_ref()
      .is_some_and(|(asked, at)| *asked == identity && now.duration_since(*at) < DISCARD_WINDOW);
    if self.dirty && !confirmed {
      self.pending = Some((identity, now));
      return false;
    }
    *self = Self {
      identity,
      ..Self::default()
    };
    true
  }
}

/// A panel the user opened that a re-created window shows open again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Disclosure {
  /// The PIN prompt's certificate list (ui-main 7.7).
  PinCertificates,
  /// The setup screen's note on automatic unlock (ui-main 9.1).
  AutoUnlockNote,
  /// The lock screen's reset warning (ui-main 9.2).
  ResetWarning,
}

/// The gateway picker's row (1.18).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GatewayChoice {
  /// "Automatic", answered with `GatewayAuto`.
  Automatic,
  Address(String),
}

/// What the user picked on the current prompt before answering it (ui-main 20); `None` is the
/// prompt's own default. The store drops it when the prompt changes or goes, except the gateway
/// sign-in username, which lasts until the attempt ends or a prompt of another kind appears, so a
/// refused password is asked again with the username the user typed (3.7).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PromptChoices {
  /// The PIN prompt's certificate, as the URI its answer carries; `None` is `preselect`. It stays when it is no longer
  /// listed.
  pub certificate: Option<String>,
  /// `None` is the prompt's `preferred` gateway.
  pub gateway: Option<GatewayChoice>,
  /// "Always use this gateway".
  pub always: bool,
  /// The gateway sign-in username; `None` is the prefilled one.
  pub username: Option<String>,
  /// The prompt is answered: the MFA card waits for the next prompt (5.1).
  pub answered: bool,
}

impl PromptChoices {
  /// The certificate that gets the PIN: the one chosen here, else the one the prompt chose. Nothing takes the place of
  /// one chosen here that is no longer listed.
  pub(crate) fn chosen_cert(&self, challenge: Option<&Challenge>) -> Option<String> {
    let Some(Challenge::Pin { certs, preselect, .. }) = challenge else {
      return None;
    };
    let listed = |uri: &String| certs.iter().any(|c| c.uri() == *uri);
    if self.certificate.is_some() {
      return self.certificate.clone().filter(listed);
    }
    let preselect = preselect.clone()?;
    Some(preselect)
      .filter(listed)
      .or_else(|| certs.first().map(CertInfo::uri))
  }
}

/// The setup and lock screens' vault call (ui-main 9).
#[derive(Debug, Default)]
pub(crate) struct VaultUi {
  /// The setup screen's "Unlock automatically".
  pub remember: bool,
  /// A create, unlock or reset is running.
  pub busy: bool,
  /// How the last one failed.
  pub error: Option<VaultError>,
}

/// The gpgui import (ui-main 10).
#[derive(Debug, Default)]
pub(crate) struct ImportUi {
  pub busy: bool,
  pub error: Option<ImportError>,
}

/// The backend install on the backend screen (ui-main 11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Install {
  /// Started; pkexec asks for the password.
  Asking,
  /// Still running after [`INSTALL_SLOW`].
  Running,
  Done(InstallOutcome),
}

/// The app update on the backend-too-new screen (ui-main 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppUpdate {
  /// Running, to the version a lookup found.
  Running(Option<String>),
  /// A successful lookup found nothing newer.
  NoUpdate,
  Done(SelfUpdateOutcome),
}

/// The backend screens' calls (ui-main 11, 12).
#[derive(Debug, Default)]
pub(crate) struct BackendUi {
  pub install: Option<Install>,
  pub update: Option<AppUpdate>,
  /// Re-check is running.
  pub checking: bool,
  /// The Re-check glyph: `Some(true)` turned by a check, `Some(false)` turning back after it, `None`
  /// at rest.
  pub turned: Option<bool>,
}

/// The install prompt turns into the progress line after this long (ui-main 11).
const INSTALL_SLOW: Duration = Duration::from_secs(4);

/// Typed secrets (1.5). A view clears its field on submit and cancel; the store clears the attempt's
/// fields when its prompt changes or goes, and the vault's once the vault exists or is unlocked.
#[derive(Default)]
pub(crate) struct Typed {
  pub mfa: Zeroizing<String>,
  pub pin: Zeroizing<String>,
  pub gateway_password: Zeroizing<String>,
  /// The browser wait card's pasted sign-in link, which carries the sign-in itself.
  pub browser_paste: Zeroizing<String>,
  pub setup_pin: Zeroizing<String>,
  pub setup_confirm: Zeroizing<String>,
  pub lock_pin: Zeroizing<String>,
}

impl fmt::Debug for Typed {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("Typed { .. }")
  }
}

/// One component's part in Settings' "Update all" (ui-settings 7.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum UpdateStep {
  #[default]
  Idle,
  Queued,
  /// Running for this many seconds.
  Running(u64),
  Done,
  Failed,
  /// Not run because the backend failed first (S6).
  Skipped,
}

impl UpdateStep {
  pub(crate) fn active(self) -> bool {
    matches!(self, Self::Queued | Self::Running(_))
  }
}

/// Settings' "Update all": the backend first, then the app, each with the outcome core answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UpdateRun {
  pub backend: UpdateStep,
  pub app: UpdateStep,
  /// The backend release the run installs.
  pub backend_version: String,
  /// The GP Client release the run updates to.
  pub app_version: String,
  pub backend_outcome: Option<InstallOutcome>,
  pub app_outcome: Option<SelfUpdateOutcome>,
  /// The run's result shows under the rows; "Check again" puts its own there.
  pub reported: bool,
}

impl UpdateRun {
  pub(crate) fn running(&self) -> bool {
    self.backend.active() || self.app.active()
  }

  /// A new run: the backend's install runs first when `backend`, the app's update after it when `app`.
  pub(crate) fn start(backend: bool, app: bool, backend_version: String, app_version: String) -> Self {
    Self {
      backend: if backend {
        UpdateStep::Running(0)
      } else {
        UpdateStep::Idle
      },
      app: match (app, backend) {
        (false, _) => UpdateStep::Idle,
        (true, true) => UpdateStep::Queued,
        (true, false) => UpdateStep::Running(0),
      },
      backend_version,
      app_version,
      backend_outcome: None,
      app_outcome: None,
      reported: true,
    }
  }

  /// One second more on the running step's clock.
  pub(crate) fn tick(&mut self) {
    for step in [&mut self.backend, &mut self.app] {
      if let UpdateStep::Running(secs) = step {
        *secs += 1;
      }
    }
  }

  /// Keeps the backend's outcome; returns whether the app's update runs now. A backend that did not
  /// install skips the app (S6). On Windows one whose user said no, or connected first, is left as it was, like
  /// the app.
  pub(crate) fn backend_finished(&mut self, outcome: InstallOutcome) -> bool {
    let installed = matches!(
      outcome,
      InstallOutcome::Installed { .. } | InstallOutcome::RestartPending
    );
    let left = outcome == InstallOutcome::ConnectionBegan || (cfg!(windows) && outcome == InstallOutcome::Cancelled);
    self.backend_outcome = Some(outcome);
    if !installed {
      self.backend = if left { UpdateStep::Idle } else { UpdateStep::Failed };
      if self.app == UpdateStep::Queued {
        self.app = UpdateStep::Skipped;
      }
      return false;
    }
    self.backend = UpdateStep::Done;
    if self.app != UpdateStep::Queued {
      return false;
    }
    self.app = UpdateStep::Running(0);
    true
  }

  /// Keeps the app's outcome: only an app that installed itself is "Updated" (S3); one that opened
  /// the release page, or whose user stopped the installer, is left as it was.
  pub(crate) fn app_finished(&mut self, outcome: SelfUpdateOutcome) {
    self.app = match outcome {
      SelfUpdateOutcome::Installed => UpdateStep::Done,
      SelfUpdateOutcome::OpenedReleasePage | SelfUpdateOutcome::Cancelled => UpdateStep::Idle,
      SelfUpdateOutcome::ChecksumMismatch | SelfUpdateOutcome::Failed { .. } => UpdateStep::Failed,
    };
    self.app_outcome = Some(outcome);
  }

  /// The restart the run's outcomes need: a reboot after an image-based backend install wins over
  /// restarting an app that installed itself (S4).
  pub(crate) fn restart(&self) -> Option<RestartKind> {
    if matches!(self.backend_outcome, Some(InstallOutcome::Installed { reboot: true })) {
      Some(RestartKind::Reboot)
    } else if self.app_outcome == Some(SelfUpdateOutcome::Installed) {
      Some(RestartKind::App)
    } else {
      None
    }
  }
}

/// What a view needs across window re-creation (reveal on COSMIC re-creates the window); a view keeps
/// only what it can rebuild from this and the snapshots. The calls whose reply a window shows run
/// here, so a new window shows them running and how they ended.
#[derive(Debug, Default)]
pub(crate) struct UiState {
  pub main_route: MainRoute,
  pub settings_tab: SettingsTab,
  /// The scroll offset of each settings tab, so switching tabs keeps each one's place (S17).
  pub settings_scroll: HashMap<SettingsTab, Point<Pixels>>,
  pub settings_update: UpdateRun,
  /// Why the last settings save failed, until a save succeeds or settings closes (S10).
  pub settings_save_error: Option<ConfigError>,
  /// A save succeeded and its "Saved" toast has not shown yet.
  pub settings_saved: bool,
  pub editor: EditorState,
  pub disclosures: HashSet<Disclosure>,
  pub prompt: PromptChoices,
  pub typed: Typed,
  /// The backend screen's "System type"; `None` is the detected kind (1.16).
  pub install_kind: Option<InstallKind>,
  /// The session row's inline result of an extension, for [`EXTENSION_RESULT_VISIBLE`]: `true`
  /// extended, `false` failed (1.18).
  pub extension_result: Option<bool>,
  /// The user closed the notice about gateways the engine cannot serve, for this connection.
  pub skipped_closed: bool,
  pub vault: VaultUi,
  pub import: ImportUi,
  pub backend: BackendUi,
}

impl UiState {
  /// Drops what the next connection snapshot ends: prompt input, choices and the certificate list
  /// when the prompt changes or goes, the gateway sign-in username when its attempt ends, the details
  /// and an extension result when the connection goes.
  fn on_conn(&mut self, old: &ConnSnapshot, new: &ConnSnapshot) {
    let same_prompt = prompt(old) == prompt(new);
    if !same_prompt {
      self.typed.mfa.zeroize();
      self.typed.pin.zeroize();
      self.typed.gateway_password.zeroize();
      self.typed.browser_paste.zeroize();
      self.prompt = PromptChoices {
        username: self.prompt.username.take(),
        ..PromptChoices::default()
      };
      self.disclosures.remove(&Disclosure::PinCertificates);
    } else if let Some(chosen) = self.prompt.chosen_cert(old.challenge.as_ref()) {
      // On Windows a card can go in or out while the question is open. What is typed is the PIN of the chosen one.
      self.prompt.certificate = Some(chosen);
      if self.prompt.chosen_cert(new.challenge.as_ref()).is_none() {
        self.typed.pin.zeroize();
      }
    }
    if !(same_prompt && new.challenge.is_some()) && !gateway_sign_in_goes_on(old, new) {
      self.prompt.username = None;
    }
    if new.connected.is_none() && !matches!(new.phase, Phase::Reconnecting { .. }) {
      self.main_route = MainRoute::Status;
      self.extension_result = None;
      self.skipped_closed = false;
    }
    if new.seq != old.seq {
      self.skipped_closed = false;
    }
  }

  /// Drops the setup screen's state once the vault exists, the lock screen's once it is unlocked, the
  /// import's once it is done, and the backend screens' once the backend passes the gate.
  fn on_app(&mut self, app: &AppSnapshot) {
    if app.system.gate == Some(BackendGate::Ok) {
      self.install_kind = None;
      self.backend.install = None;
      self.backend.update = None;
    }
    if app.vault.exists {
      self.typed.setup_pin.zeroize();
      self.typed.setup_confirm.zeroize();
      self.disclosures.remove(&Disclosure::AutoUnlockNote);
      self.vault.remember = false;
    }
    if app.vault.unlocked {
      self.typed.lock_pin.zeroize();
      self.disclosures.remove(&Disclosure::ResetWarning);
      self.vault.error = None;
    }
    if !app.import.available {
      self.import.error = None;
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StoreEvent {
  LocaleChanged,
  CallbackRejected,
}

/// What one connection snapshot changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ConnEdges {
  /// A prompt appeared or the attempt failed: the main window must be visible (1.8).
  pub reveal: bool,
  /// An extension result arrived: `true` extended, `false` failed.
  pub extension: Option<bool>,
}

/// One prompt: its kind and, where the core numbers prompts, its id.
fn challenge_key(challenge: &Challenge) -> (u8, u64) {
  match challenge {
    Challenge::Pin { .. } => (1, 0),
    Challenge::Mfa { prompt_id, .. } => (2, *prompt_id),
    Challenge::Gateway { prompt_id, .. } => (3, *prompt_id),
    Challenge::GatewaySignIn { prompt_id, .. } => (4, *prompt_id),
    Challenge::BrowserWait { .. } => (5, 0),
    Challenge::OtherAdapters { .. } => (6, 0),
  }
}

/// The current prompt of an attempt.
fn prompt(conn: &ConnSnapshot) -> Option<(u64, (u8, u64))> {
  conn.challenge.as_ref().map(|c| (conn.seq, challenge_key(c)))
}

/// Whether `new` is still the attempt of `old` and its gateway sign-in may be asked again: a refused
/// password comes back as a new prompt, after a step without one (3.7). A prompt of another kind ends
/// the gateway sign-in.
fn gateway_sign_in_goes_on(old: &ConnSnapshot, new: &ConnSnapshot) -> bool {
  let sign_in = |conn: &ConnSnapshot| matches!(conn.challenge, None | Some(Challenge::GatewaySignIn { .. }));
  new.seq == old.seq
    && new.identity == old.identity
    && matches!(new.phase, Phase::Preparing | Phase::Authenticating | Phase::Connecting)
    && sign_in(old)
    && sign_in(new)
}

fn extension_at(extension: &Extension) -> Option<(u64, bool)> {
  match extension {
    Extension::Extended { at } => Some((*at, true)),
    Extension::Failed { at, .. } => Some((*at, false)),
    Extension::None | Extension::InProgress => None,
  }
}

/// Edge memory. An attempt is `ConnSnapshot.seq`, which bumps on every GUI connect command; a failure
/// is keyed by its value too, so another program's failed attempt in the same `seq` reveals as well,
/// and keying by `seq` also catches edges the watch channel coalesced away.
#[derive(Debug, Default)]
pub(crate) struct Edges {
  primed: bool,
  failed: Option<(u64, DisconnectReason)>,
  challenge: Option<(u64, (u8, u64))>,
  extension: Option<(u64, u64)>,
}

impl Edges {
  pub(crate) fn conn(&mut self, conn: &ConnSnapshot) -> ConnEdges {
    let seq = conn.seq;
    let failed = conn
      .ended
      .as_ref()
      .filter(|reason| matches!(reason, DisconnectReason::Failed { .. }))
      .map(|reason| (seq, reason.clone()));
    let challenge = prompt(conn);
    let extension = conn
      .connected
      .as_ref()
      .and_then(|c| c.session.as_ref())
      .and_then(|s| extension_at(&s.extension))
      .map(|(at, extended)| ((seq, at), extended));
    let reveal = (failed.is_some() && failed != self.failed) || (challenge.is_some() && challenge != self.challenge);
    let extension = extension.filter(|(key, _)| self.extension != Some(*key));
    self.failed = failed;
    self.challenge = challenge;
    if let Some((key, _)) = extension {
      self.extension = Some(key);
    }
    if !std::mem::replace(&mut self.primed, true) {
      return ConnEdges::default();
    }
    ConnEdges {
      reveal,
      extension: extension.map(|(_, extended)| extended),
    }
  }
}

pub(crate) struct Store {
  pub conn: ConnSnapshot,
  pub app: AppSnapshot,
  pub ui: UiState,
  edges: Edges,
  ticker: Option<Task<()>>,
  extension_timer: Option<Task<()>>,
  calls: Calls,
  /// `None` in the headless tests, which show nothing on the desktop.
  notifier: Option<Notifier>,
}

/// The tasks of the calls in [`UiState`]; dropping one cancels it.
#[derive(Default)]
struct Calls {
  vault: Option<Task<()>>,
  import: Option<Task<()>>,
  install: Option<Task<()>>,
  install_slow: Option<Task<()>>,
  update: Option<Task<()>>,
  check: Option<Task<()>>,
}

impl EventEmitter<StoreEvent> for Store {}

struct StoreGlobal(Entity<Store>);

impl Global for StoreGlobal {}

struct CoreGlobal(CoreHandle);

impl Global for CoreGlobal {}

pub(crate) fn entity(cx: &App) -> Entity<Store> {
  cx.global::<StoreGlobal>().0.clone()
}

/// The handle views call core through.
pub(crate) fn core(cx: &App) -> CoreHandle {
  cx.global::<CoreGlobal>().0.clone()
}

/// The handle of a core that is not there, for the clicks in the demo.
#[cfg(feature = "demo")]
#[allow(dead_code, reason = "only the demo calls it")]
pub(crate) fn set_core(core: CoreHandle, cx: &mut App) {
  cx.set_global(CoreGlobal(core));
}

/// The handle for calls a view makes while it is built, which capture renders without a core.
pub(crate) fn try_core(cx: &App) -> Option<CoreHandle> {
  cx.try_global::<CoreGlobal>().map(|core| core.0.clone())
}

/// Shows core's notices on the desktop.
pub(crate) fn notifier(core: &CoreHandle, _cx: &App) -> Notifier {
  #[cfg(unix)]
  return Notifier::start(core);
  #[cfg(windows)]
  return Notifier::start(core, _cx);
}

/// Creates the store from the core's current snapshots, bridges the core's receivers into it and
/// starts the one notifier.
pub(crate) fn init(core: CoreHandle, cx: &mut App) -> Entity<Store> {
  let (conn, app, events) = (core.conn(), core.app(), core.events());
  let notifier = notifier(&core, cx);
  cx.set_global(CoreGlobal(core));
  start(conn, app, events, Some(notifier), cx)
}

/// The store over three receivers, with one bridge task each.
pub(crate) fn start(
  mut conn_rx: watch::Receiver<ConnSnapshot>,
  mut app_rx: watch::Receiver<AppSnapshot>,
  mut events: broadcast::Receiver<CoreEvent>,
  notifier: Option<Notifier>,
  cx: &mut App,
) -> Entity<Store> {
  let conn = conn_rx.borrow_and_update().clone();
  let app = app_rx.borrow_and_update().clone();
  i18n::apply(app.config.locale.as_deref());
  i18n::share_sso_strings();
  let store = cx.new(|_| Store {
    conn: ConnSnapshot::default(),
    app: AppSnapshot::default(),
    ui: UiState::default(),
    edges: Edges::default(),
    ticker: None,
    extension_timer: None,
    calls: Calls::default(),
    notifier,
  });
  cx.set_global(StoreGlobal(store.clone()));
  store.update(cx, |store, cx| {
    store.set_app(app, cx);
    store.set_conn(conn, cx);
  });

  let weak = store.downgrade();
  cx.spawn(async move |cx| {
    while conn_rx.changed().await.is_ok() {
      let snapshot = conn_rx.borrow_and_update().clone();
      if weak.update(cx, |store, cx| store.set_conn(snapshot, cx)).is_err() {
        break;
      }
    }
  })
  .detach();
  let weak = store.downgrade();
  cx.spawn(async move |cx| {
    while app_rx.changed().await.is_ok() {
      let snapshot = app_rx.borrow_and_update().clone();
      if weak.update(cx, |store, cx| store.set_app(snapshot, cx)).is_err() {
        break;
      }
    }
  })
  .detach();
  let weak = store.downgrade();
  cx.spawn(async move |cx| {
    loop {
      let event = match events.recv().await {
        Ok(event) => event,
        Err(RecvError::Lagged(missed)) => {
          tracing::warn!("missed {missed} core events");
          continue;
        }
        Err(RecvError::Closed) => break,
      };
      if weak.update(cx, |store, cx| store.on_event(event, cx)).is_err() {
        break;
      }
    }
  })
  .detach();
  store
}

impl Store {
  fn set_conn(&mut self, conn: ConnSnapshot, cx: &mut Context<Self>) {
    let edges = self.edges.conn(&conn);
    let details = self.ui.main_route == MainRoute::Details;
    self.ui.on_conn(&self.conn, &conn);
    self.conn = conn;
    // The details close with the connection; their polling stops with them (1.18).
    if details
      && self.ui.main_route == MainRoute::Status
      && let Some(core) = try_core(cx)
    {
      core.set_details_open(false);
    }
    if let Some(extended) = edges.extension {
      self.show_extension_result(extended, cx);
    }
    // Deferred: opening a window draws it at once, and its views read this store, which is leased
    // until this update returns.
    if edges.reveal {
      cx.defer(windows::reveal_if_closed);
    }
    if self.conn.connected.is_none() {
      self.ticker = None;
    } else if self.ticker.is_none() {
      self.ticker = Some(self.tick(cx));
    }
    cx.notify();
  }

  /// One ticker while connected: the elapsed clock and the session countdown re-render from it (D9).
  fn tick(&self, cx: &mut Context<Self>) -> Task<()> {
    cx.spawn(async move |this, cx| {
      loop {
        cx.background_executor().timer(Duration::from_secs(1)).await;
        if this.update(cx, |_, cx| cx.notify()).is_err() {
          break;
        }
      }
    })
  }

  fn show_extension_result(&mut self, extended: bool, cx: &mut Context<Self>) {
    self.ui.extension_result = Some(extended);
    self.extension_timer = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(EXTENSION_RESULT_VISIBLE).await;
      let _ = this.update(cx, |store, cx| {
        store.ui.extension_result = None;
        store.extension_timer = None;
        cx.notify();
      });
    }));
  }

  fn set_app(&mut self, app: AppSnapshot, cx: &mut Context<Self>) {
    let relocalized = i18n::apply(app.config.locale.as_deref());
    let resized = self.app.config.interface_size != app.config.interface_size;
    self.ui.on_app(&app);
    self.app = app;
    if resized {
      cx.defer(windows::fit);
    }
    if relocalized {
      i18n::share_sso_strings();
      windows::relocalize(cx);
      cx.emit(StoreEvent::LocaleChanged);
    }
    cx.notify();
  }

  fn on_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
    match event {
      // Core sends each notice once per backend owner and attempt (1.14); the store adds none.
      CoreEvent::Notify(notice) => {
        if let Some(notifier) = &self.notifier {
          let text = i18n::notice(&notice, unix_now());
          #[cfg(unix)]
          notifier.show(&notice, text);
          #[cfg(windows)]
          notifier.show(&notice, text, cx);
        }
      }
      CoreEvent::OpenUrl(url) => platform::open_url(&url, cx),
      CoreEvent::CallbackRejected => cx.emit(StoreEvent::CallbackRejected),
    }
  }

  /// Creates the vault with the setup screen's PIN and choice (ui-main 9.1).
  pub(crate) fn create_vault(&mut self, pin: Zeroizing<String>, cx: &mut Context<Self>) {
    if self.ui.vault.busy {
      return;
    }
    let remember = self.ui.vault.remember && self.app.keyring_available;
    let answer = core(cx).create_vault(pin, remember);
    self.vault_call(answer, cx);
  }

  pub(crate) fn unlock(&mut self, pin: Zeroizing<String>, cx: &mut Context<Self>) {
    if self.ui.vault.busy {
      return;
    }
    let answer = core(cx).unlock(pin);
    self.vault_call(answer, cx);
  }

  fn vault_call(&mut self, answer: oneshot::Receiver<Result<(), VaultError>>, cx: &mut Context<Self>) {
    self.ui.vault.busy = true;
    self.ui.vault.error = None;
    self.calls.vault = Some(cx.spawn(async move |this, cx| {
      let result = answer.await;
      let _ = this.update(cx, |store, cx| {
        store.ui.vault.busy = false;
        store.ui.vault.error = result.ok().and_then(Result::err);
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// The lock screen's reset: closes the warning and drops the typed PIN.
  pub(crate) fn reset_vault(&mut self, cx: &mut Context<Self>) {
    let answer = core(cx).reset_vault();
    self.ui.disclosures.remove(&Disclosure::ResetWarning);
    self.ui.typed.lock_pin.zeroize();
    self.ui.vault.error = None;
    self.calls.vault = Some(cx.spawn(async move |this, cx| {
      if let Ok(Err(e)) = answer.await {
        let _ = this.update(cx, |store, cx| {
          store.ui.vault.error = Some(e);
          cx.notify();
        });
      }
    }));
    cx.notify();
  }

  /// The gpgui import, or "start fresh" without it (ui-main 10).
  pub(crate) fn import(&mut self, import: bool, cx: &mut Context<Self>) {
    if self.ui.import.busy {
      return;
    }
    let core = core(cx);
    self.ui.import.busy = true;
    self.ui.import.error = None;
    self.calls.import = Some(cx.spawn(async move |this, cx| {
      let result = if import {
        core.import_gpgui().await.map(|r| r.map(|_| ()))
      } else {
        core.remove_predecessor().await
      };
      let _ = this.update(cx, |store, cx| {
        store.ui.import.busy = false;
        store.ui.import.error = result.ok().and_then(Result::err);
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn gate_passed(&self) -> bool {
    self.app.system.gate == Some(BackendGate::Ok)
  }

  /// Installs or updates the backend (ui-main 11); the outcome stays until the gate passes.
  pub(crate) fn install_backend(&mut self, kind: InstallKind, cx: &mut Context<Self>) {
    if matches!(self.ui.backend.install, Some(Install::Asking | Install::Running)) {
      return;
    }
    let answer = core(cx).install_backend(kind);
    self.ui.backend.install = Some(Install::Asking);
    self.calls.install_slow = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(INSTALL_SLOW).await;
      let _ = this.update(cx, |store, cx| {
        if store.ui.backend.install == Some(Install::Asking) {
          store.ui.backend.install = Some(Install::Running);
          cx.notify();
        }
      });
    }));
    self.calls.install = Some(cx.spawn(async move |this, cx| {
      let outcome = answer
        .await
        .unwrap_or_else(|_| InstallOutcome::Failed { detail: String::new() });
      let _ = this.update(cx, |store, cx| {
        store.calls.install_slow = None;
        store.ui.backend.install = (!store.gate_passed()).then_some(Install::Done(outcome));
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// "Update GP Client" when the backend is newer (ui-main 12). Core finds the release itself, so
  /// only a successful lookup that found nothing newer stops it.
  pub(crate) fn update_app(&mut self, cx: &mut Context<Self>) {
    if matches!(self.ui.backend.update, Some(AppUpdate::Running(_))) {
      return;
    }
    let looked_up = matches!(self.app.updates.app, Some(Ok(_)));
    let version = self.app.app_update().map(|r| r.version.clone());
    if looked_up && version.is_none() {
      self.ui.backend.update = Some(AppUpdate::NoUpdate);
      cx.notify();
      return;
    }
    let answer = core(cx).update_app();
    self.ui.backend.update = Some(AppUpdate::Running(version));
    self.calls.update = Some(cx.spawn(async move |this, cx| {
      let outcome = answer.await;
      let _ = this.update(cx, |store, cx| {
        let shown = !store.gate_passed();
        store.ui.backend.update = outcome.ok().filter(|_| shown).map(AppUpdate::Done);
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// Re-check: asks the gate again; the glyph turns while it runs and turns back after (1.6.1).
  pub(crate) fn check_backend(&mut self, cx: &mut Context<Self>) {
    if self.ui.backend.checking {
      return;
    }
    let answer = core(cx).check_backend();
    self.ui.backend.checking = true;
    self.ui.backend.turned = Some(true);
    self.calls.check = Some(cx.spawn(async move |this, cx| {
      let _ = answer.await;
      let set = |turned: Option<bool>, cx: &mut gpui_kit::AsyncApp| {
        this.update(cx, |store, cx| {
          store.ui.backend.checking = false;
          store.ui.backend.turned = turned;
          cx.notify();
        })
      };
      let _ = set(Some(true), cx);
      cx.background_executor().timer(RECHECK_RESET).await;
      let _ = set(Some(false), cx);
      cx.background_executor().timer(T_RECHECK_ROTATE).await;
      let _ = set(None, cx);
    }));
    cx.notify();
  }
}

pub(crate) fn unix_now() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A store over test channels, as `app::run` sets it up, for the headless tests.
#[cfg(all(test, feature = "capture"))]
pub(crate) mod headless {
  use std::cell::RefCell;
  use std::rc::Rc;

  use gp_client_core::Sent;
  use gpui_kit::{TestAppContext, TestDispatcher};

  use super::*;

  /// Core's side of a headless store: the senders its bridge tasks read, what the store emitted, and
  /// the commands sent through `store::core`.
  pub(crate) struct Core {
    pub conn: watch::Sender<ConnSnapshot>,
    pub app: watch::Sender<AppSnapshot>,
    pub store: Entity<Store>,
    pub emitted: Rc<RefCell<Vec<StoreEvent>>>,
    pub events: broadcast::Sender<CoreEvent>,
    pub sent: Sent,
    _locale: i18n::GlobalLocale,
  }

  /// A test context that measures text as the screen shows it, for tests of what fits. The usual one makes
  /// every character the same width.
  pub(crate) fn real_text() -> TestAppContext {
    let text = crate::theme::fonts::tests::text_system();
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, text)
  }

  /// An app snapshot in English, the language the tests assert in.
  pub(crate) fn english() -> AppSnapshot {
    let mut app = AppSnapshot::default();
    app.config.locale = Some("en".into());
    app
  }

  pub(crate) fn start(app: AppSnapshot, cx: &mut TestAppContext) -> Core {
    start_with(ConnSnapshot::default(), app, cx)
  }

  /// The only way the headless tests open windows: with the toolkit, the window registry and the store
  /// `app::run` sets up, so a view that reads the store at build or render finds it.
  pub(crate) fn start_with(conn: ConnSnapshot, app: AppSnapshot, cx: &mut TestAppContext) -> Core {
    let locale = i18n::global_locale();
    let (conn, conn_rx) = watch::channel(conn);
    let (app, app_rx) = watch::channel(app);
    let (events, events_rx) = broadcast::channel(16);
    let (handle, sent) = CoreHandle::unserved(conn_rx.clone(), app_rx.clone());
    let emitted = Rc::<RefCell<Vec<StoreEvent>>>::default();
    let record = emitted.clone();
    let store = cx.update(|cx| {
      gpui_kit::init(cx);
      windows::init(cx);
      cx.set_global(CoreGlobal(handle));
      let store = super::start(conn_rx, app_rx, events_rx, None, cx);
      cx.subscribe(&store, move |_, event, _| record.borrow_mut().push(event.clone()))
        .detach();
      store
    });
    Core {
      conn,
      app,
      store,
      emitted,
      events,
      sent,
      _locale: locale,
    }
  }

  /// A store over `core`, a core that serves its commands, as `app::run` sets it up without the
  /// notifier; the locale guard goes with it.
  pub(crate) fn serve(core: CoreHandle, cx: &mut TestAppContext) -> (Entity<Store>, i18n::GlobalLocale) {
    let locale = i18n::global_locale();
    let store = cx.update(|cx| {
      gpui_kit::init(cx);
      windows::init(cx);
      let (conn, app, events) = (core.conn(), core.app(), core.events());
      cx.set_global(CoreGlobal(core));
      super::start(conn, app, events, None, cx)
    });
    (store, locale)
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use gp_client_core::protocol::{
    ConnectedInfo, Failure, FailureKind, Gateway, SessionInfo, SessionWarning, SignInUse, TunnelConfiguration,
    TunnelTransport,
  };
  use gp_client_core::session::snapshot::{GatewaySignInPrompt, Step};

  use super::*;

  fn connected(session: Option<SessionInfo>) -> Option<Arc<ConnectedInfo>> {
    Some(Arc::new(ConnectedInfo {
      portal: "vpn.example.com".into(),
      gateway: Gateway {
        name: "Amsterdam".into(),
        address: "gw.example.com".into(),
      },
      gateways: Vec::new(),
      established_at: 0,
      session,
      tunnel: TunnelConfiguration {
        interface: "tun0".into(),
        ipv4: None,
        ipv6: None,
        gateway_ip: "192.0.2.1".into(),
        dns: Vec::new(),
        search_domains: Vec::new(),
        split_dns: Vec::new(),
        included_routes: Vec::new(),
        excluded_routes: Vec::new(),
        mtu: 1400,
        truncated: false,
      },
      transport: TunnelTransport::Esp,
      skipped: Vec::new(),
      sign_in: SignInUse::Interactive,
      engine: None,
      advised_engine: None,
    }))
  }

  fn snapshot(seq: u64, phase: Phase) -> ConnSnapshot {
    ConnSnapshot {
      seq,
      phase,
      ..ConnSnapshot::default()
    }
  }

  fn session(extension: Extension) -> SessionInfo {
    SessionInfo {
      expires_at: Some(10_000),
      lifetime_warning: Some(SessionWarning {
        prior_secs: 600,
        message: String::new(),
      }),
      inactivity_warning: None,
      admin_logout_message: None,
      can_extend: true,
      extension,
    }
  }

  fn failed(seq: u64, kind: FailureKind) -> ConnSnapshot {
    ConnSnapshot {
      ended: Some(DisconnectReason::Failed {
        failure: Failure {
          kind,
          detail: String::new(),
          server: None,
          unsupported: None,
        },
      }),
      ..snapshot(seq, Phase::Idle)
    }
  }

  /// Desktop notices for these are core's (1.14); the store neither reveals nor shows anything.
  #[test]
  fn connects_reconnects_and_endings_other_than_a_failure_are_no_store_edges() {
    let mut edges = Edges::default();
    edges.conn(&snapshot(1, Phase::Idle));
    let up = ConnSnapshot {
      connected: connected(Some(session(Extension::None))),
      ..snapshot(2, Phase::Connected)
    };
    let reconnecting = ConnSnapshot {
      connected: connected(None),
      ..snapshot(
        2,
        Phase::Reconnecting {
          retry: 1,
          gives_up_at: 9,
        },
      )
    };
    let ended = |reason| ConnSnapshot {
      ended: Some(reason),
      ..snapshot(2, Phase::Idle)
    };
    for conn in [
      up.clone(),
      reconnecting,
      up,
      ended(DisconnectReason::User),
      ended(DisconnectReason::Dropped {
        retries: 3,
        failure: None,
      }),
      ended(DisconnectReason::SessionEnded {
        message: Some("Bye".into()),
      }),
      ended(DisconnectReason::SmartCardRemoved),
      ended(DisconnectReason::ExternalRequest),
      ended(DisconnectReason::ControllerLost),
    ] {
      assert_eq!(edges.conn(&conn), ConnEdges::default(), "{:?}", conn.ended);
    }
  }

  #[test]
  fn a_failure_reveals_once_and_another_failure_in_the_same_seq_again() {
    let mut edges = Edges::default();
    edges.conn(&snapshot(1, Phase::Idle));
    let reveals = |edges: &mut Edges, conn: &ConnSnapshot| edges.conn(conn).reveal;
    assert!(reveals(&mut edges, &failed(1, FailureKind::Network)));
    assert!(!reveals(&mut edges, &failed(1, FailureKind::Network)));
    assert!(reveals(&mut edges, &failed(1, FailureKind::PortalRejected)));
    assert!(!reveals(&mut edges, &snapshot(1, Phase::Idle)));
    assert!(reveals(&mut edges, &failed(1, FailureKind::PortalRejected)));
  }

  #[test]
  fn a_coalesced_new_attempt_still_reveals() {
    let mut edges = Edges::default();
    edges.conn(&snapshot(1, Phase::Idle));
    assert!(edges.conn(&failed(1, FailureKind::Network)).reveal);
    assert!(edges.conn(&failed(2, FailureKind::Network)).reveal);
  }

  #[test]
  fn the_first_snapshot_primes_without_edges() {
    let mut edges = Edges::default();
    let prompt = ConnSnapshot {
      challenge: Some(Challenge::Mfa {
        prompt_id: 1,
        message: String::new(),
      }),
      ..failed(4, FailureKind::Network)
    };
    assert_eq!(edges.conn(&prompt), ConnEdges::default());
    assert_eq!(edges.conn(&prompt), ConnEdges::default());
    let mut edges = Edges::default();
    let extended = ConnSnapshot {
      connected: connected(Some(session(Extension::Extended { at: 5 }))),
      ..snapshot(4, Phase::Connected)
    };
    assert_eq!(edges.conn(&extended), ConnEdges::default());
    assert_eq!(edges.conn(&extended), ConnEdges::default());
  }

  #[test]
  fn a_new_prompt_reveals_once() {
    let mut edges = Edges::default();
    edges.conn(&snapshot(1, Phase::Preparing));
    let mfa = ConnSnapshot {
      challenge: Some(Challenge::Mfa {
        prompt_id: 1,
        message: String::new(),
      }),
      ..snapshot(1, Phase::Authenticating)
    };
    assert!(edges.conn(&mfa).reveal);
    assert!(!edges.conn(&mfa).reveal);
    let next = ConnSnapshot {
      challenge: Some(Challenge::Mfa {
        prompt_id: 2,
        message: String::new(),
      }),
      ..snapshot(1, Phase::Authenticating)
    };
    assert!(edges.conn(&next).reveal);
  }

  #[test]
  fn an_extension_result_shows_once() {
    let mut edges = Edges::default();
    edges.conn(&ConnSnapshot {
      connected: connected(Some(session(Extension::None))),
      ..snapshot(1, Phase::Connected)
    });
    let done = ConnSnapshot {
      connected: connected(Some(session(Extension::Extended { at: 5 }))),
      ..snapshot(1, Phase::Connected)
    };
    assert_eq!(
      edges.conn(&done),
      ConnEdges {
        reveal: false,
        extension: Some(true)
      }
    );
    assert_eq!(edges.conn(&done), ConnEdges::default());
  }

  #[test]
  fn another_identity_opens_on_a_second_request_within_five_seconds_while_dirty() {
    let t0 = Instant::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    let mut editor = EditorState::default();
    assert!(editor.open(Some("a".into()), t0));
    editor.dirty = true;
    assert!(editor.open(Some("a".into()), t0));
    assert!(editor.dirty);

    assert!(!editor.open(Some("b".into()), t0));
    assert_eq!(editor.identity.as_deref(), Some("a"));
    assert!(!editor.open(None, at(1)));
    assert!(!editor.open(Some("b".into()), at(2)));
    assert!(!editor.open(Some("b".into()), at(2) + DISCARD_WINDOW));
    assert!(editor.dirty);
    assert!(editor.open(Some("b".into()), at(11)));
    assert_eq!(editor.identity.as_deref(), Some("b"));
    assert!(!editor.dirty && editor.draft.is_none() && editor.pending.is_none());
    assert!(editor.open(None, at(11)));
  }

  #[test]
  fn a_pin_goes_only_with_the_certificate_it_was_typed_for() {
    let cert = |id: &&str| CertInfo {
      manufacturer: "piv_II".into(),
      id: (*id).into(),
      ..CertInfo::default()
    };
    let uri = |id: &str| cert(&id).uri();
    let asks = |ids: &[&str], preselect: Option<&str>| ConnSnapshot {
      challenge: Some(Challenge::Pin {
        card: String::new(),
        module: String::new(),
        certs: ids.iter().map(cert).collect(),
        preselect: preselect.map(uri),
        missing: false,
      }),
      ..snapshot(1, Phase::Preparing)
    };
    let chosen = |ui: &UiState, conn: &ConnSnapshot| ui.prompt.chosen_cert(conn.challenge.as_ref());
    let nothing = asks(&[], None);
    let one = asks(&["one"], Some("one"));
    let both = asks(&["one", "other"], Some("one"));
    let newer_first = asks(&["other", "one"], Some("other"));
    let other = asks(&["other"], Some("other"));
    let other_only_listed = asks(&["other"], None);

    let mut ui = UiState::default();
    assert_eq!(chosen(&ui, &nothing), None);
    assert_eq!(chosen(&ui, &other_only_listed), None);
    assert_eq!(chosen(&ui, &asks(&["one", "other"], Some("gone"))), Some(uri("one")));
    ui.typed.pin.push_str("0000");
    ui.on_conn(&nothing, &one);
    assert_eq!(chosen(&ui, &one), Some(uri("one")));
    assert_eq!(ui.typed.pin.as_str(), "0000", "typed before the card went in");
    ui.on_conn(&one, &newer_first);
    assert_eq!(chosen(&ui, &newer_first), Some(uri("one")));
    assert_eq!(ui.typed.pin.as_str(), "0000", "its card is still there");
    ui.on_conn(&newer_first, &other);
    assert_eq!(chosen(&ui, &other), None, "its card is out");
    assert!(ui.typed.pin.is_empty());
    ui.on_conn(&other, &both);
    assert_eq!(chosen(&ui, &both), Some(uri("one")), "its card is back");

    ui.prompt.certificate = Some(uri("other"));
    ui.typed.pin.push_str("1111");
    ui.on_conn(&both, &both);
    assert_eq!(chosen(&ui, &both), Some(uri("other")));
    assert_eq!(ui.typed.pin.as_str(), "1111");
    ui.on_conn(&both, &one);
    assert_eq!(
      chosen(&ui, &one),
      None,
      "nor does the stored one take the place of a pick"
    );
    assert!(ui.typed.pin.is_empty());
  }

  #[test]
  fn typed_secrets_never_print() {
    let mut ui = UiState::default();
    ui.typed.pin.push_str("482915");
    assert!(!format!("{ui:?}").contains("482915"));
  }

  #[test]
  fn the_end_of_a_prompt_clears_its_input_and_the_end_of_a_connection_its_views() {
    let mut ui = UiState::default();
    let mfa = |prompt_id| ConnSnapshot {
      challenge: Some(Challenge::Mfa {
        prompt_id,
        message: String::new(),
      }),
      ..snapshot(1, Phase::Authenticating)
    };
    let choices = |gateway| PromptChoices {
      certificate: Some("pkcs11:id=%04".into()),
      gateway: Some(gateway),
      always: true,
      username: Some("jdoe".into()),
      answered: true,
    };
    let address = || GatewayChoice::Address("gw2.example.com".into());
    let fill = |ui: &mut UiState, gateway| {
      ui.typed.mfa.push_str("123456");
      ui.typed.pin.push_str("0000");
      ui.typed.gateway_password.push_str("secret");
      ui.typed.browser_paste.push_str("globalprotectcallback:abc");
      ui.prompt = choices(gateway);
      ui.disclosures.insert(Disclosure::PinCertificates);
    };
    let cleared = |ui: &UiState| {
      ui.typed.mfa.is_empty()
        && ui.typed.pin.is_empty()
        && ui.typed.gateway_password.is_empty()
        && ui.typed.browser_paste.is_empty()
        && ui.prompt == PromptChoices::default()
        && ui.disclosures.is_empty()
    };
    fill(&mut ui, address());
    ui.on_conn(&mfa(1), &mfa(1));
    assert_eq!(ui.typed.mfa.as_str(), "123456");
    assert_eq!(ui.typed.browser_paste.as_str(), "globalprotectcallback:abc");
    assert_eq!(ui.prompt, choices(address()));
    ui.on_conn(&mfa(1), &mfa(2));
    assert!(cleared(&ui));
    fill(&mut ui, GatewayChoice::Automatic);
    ui.on_conn(&mfa(2), &snapshot(1, Phase::Connecting));
    assert!(cleared(&ui));

    let up = ConnSnapshot {
      connected: connected(None),
      ..snapshot(1, Phase::Connected)
    };
    ui.main_route = MainRoute::Details;
    ui.extension_result = Some(true);
    ui.skipped_closed = true;
    let reconnecting = snapshot(
      1,
      Phase::Reconnecting {
        retry: 1,
        gives_up_at: 9,
      },
    );
    ui.on_conn(&up, &reconnecting);
    assert_eq!((ui.main_route, ui.extension_result), (MainRoute::Details, Some(true)));
    assert!(ui.skipped_closed);
    let mut next = up.clone();
    next.seq += 1;
    ui.on_conn(&up, &next);
    assert!(!ui.skipped_closed, "the next connection, its start unseen");
    ui.skipped_closed = true;
    ui.on_conn(&up, &snapshot(1, Phase::Idle));
    assert_eq!((ui.main_route, ui.extension_result), (MainRoute::Status, None));
    assert!(!ui.skipped_closed);
  }

  /// A refused password comes back as a new prompt after a step without one (3.7): the typed password
  /// goes, the typed username stays until the attempt ends or a prompt of another kind appears.
  #[test]
  fn a_refused_gateway_password_is_asked_again_with_the_typed_username() {
    let work = |conn: ConnSnapshot| ConnSnapshot {
      identity: Some("Work".into()),
      ..conn
    };
    let sign_in = |prompt_id, rejected| {
      work(ConnSnapshot {
        challenge: Some(Challenge::GatewaySignIn {
          prompt_id,
          gateway: Gateway {
            name: "Amsterdam".into(),
            address: "gw.example.com".into(),
          },
          prompt: GatewaySignInPrompt::Password {
            username_label: "Username".into(),
            password_label: "Password".into(),
            rejected,
          },
        }),
        ..snapshot(1, Phase::Authenticating)
      })
    };
    let signing_in = work(ConnSnapshot {
      step: Some(Step::SigningInToGateway),
      ..snapshot(1, Phase::Authenticating)
    });
    let typed = |ui: &mut UiState| {
      ui.prompt.username = Some("jdoe-admin".into());
      ui.typed.gateway_password.push_str("wrong");
    };
    let kept =
      |ui: &UiState| ui.prompt.username.as_deref() == Some("jdoe-admin") && ui.typed.gateway_password.is_empty();

    let mut ui = UiState::default();
    typed(&mut ui);
    ui.on_conn(&sign_in(1, false), &signing_in);
    ui.on_conn(&signing_in, &signing_in);
    ui.on_conn(&signing_in, &sign_in(2, true));
    assert!(kept(&ui));
    typed(&mut ui);
    ui.on_conn(&sign_in(2, true), &sign_in(2, true));
    assert_eq!(ui.typed.gateway_password.as_str(), "wrong");
    // The watch channel may coalesce the step between the two prompts.
    ui.on_conn(&sign_in(2, true), &sign_in(3, true));
    assert!(kept(&ui));

    let mfa = ConnSnapshot {
      challenge: Some(Challenge::Mfa {
        prompt_id: 4,
        message: String::new(),
      }),
      ..signing_in.clone()
    };
    for end in [
      mfa,
      work(failed(1, FailureKind::Network)),
      work(snapshot(2, Phase::Preparing)),
      ConnSnapshot {
        identity: Some("Lab".into()),
        ..signing_in.clone()
      },
    ] {
      let mut ui = UiState::default();
      typed(&mut ui);
      ui.on_conn(&sign_in(1, false), &signing_in);
      ui.on_conn(&signing_in, &end);
      assert_eq!(ui.prompt, PromptChoices::default(), "{end:?}");
    }
  }

  #[test]
  fn the_backend_screen_choice_lasts_until_the_backend_passes_the_gate() {
    let mut ui = UiState {
      install_kind: Some(InstallKind::Apt),
      ..UiState::default()
    };
    let mut app = AppSnapshot::default();
    for gate in [None, Some(BackendGate::Missing), Some(BackendGate::TooOld)] {
      app.system.gate = gate;
      ui.on_app(&app);
      assert_eq!(ui.install_kind, Some(InstallKind::Apt), "{gate:?}");
    }
    ui.backend.install = Some(Install::Done(InstallOutcome::Installed { reboot: false }));
    ui.backend.update = Some(AppUpdate::NoUpdate);
    app.system.gate = Some(BackendGate::Ok);
    ui.on_app(&app);
    assert_eq!(ui.install_kind, None);
    assert_eq!((ui.backend.install, ui.backend.update), (None, None));
  }

  #[test]
  fn the_vault_pins_clear_once_they_have_done_their_job() {
    let mut ui = UiState::default();
    ui.typed.setup_pin.push_str("1234");
    ui.typed.setup_confirm.push_str("1234");
    ui.typed.lock_pin.push_str("9999");
    ui.disclosures.insert(Disclosure::AutoUnlockNote);
    ui.vault.remember = true;
    let mut app = AppSnapshot::default();
    ui.on_app(&app);
    assert_eq!(ui.typed.setup_pin.as_str(), "1234");
    app.vault.exists = true;
    ui.on_app(&app);
    assert!(ui.typed.setup_pin.is_empty() && ui.typed.setup_confirm.is_empty() && ui.disclosures.is_empty());
    assert!(!ui.vault.remember);
    assert_eq!(ui.typed.lock_pin.as_str(), "9999");
    ui.vault.error = Some(VaultError::WrongPin);
    ui.disclosures.insert(Disclosure::ResetWarning);
    app.vault.unlocked = true;
    ui.on_app(&app);
    assert!(ui.typed.lock_pin.is_empty() && ui.vault.error.is_none() && ui.disclosures.is_empty());
  }

  #[cfg(feature = "capture")]
  mod headless {
    use std::time::{SystemTime, UNIX_EPOCH};

    use gp_client_core::system::Release;
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::store::headless::{english, start, start_with};
    use crate::windows::Surface;

    fn mfa() -> ConnSnapshot {
      ConnSnapshot {
        challenge: Some(Challenge::Mfa {
          prompt_id: 1,
          message: String::new(),
        }),
        ..snapshot(1, Phase::Authenticating)
      }
    }

    fn main_open(cx: &mut TestAppContext) -> bool {
      cx.update(|cx| windows::is_open(Surface::Main, cx))
    }

    /// Opening a window draws it at once, and a view that reads the leased store would panic.
    #[gpui_kit::test]
    fn a_prompt_reveals_the_main_window_after_the_store_update(cx: &mut TestAppContext) {
      let core = start(english(), cx);
      cx.update(|cx| {
        core.store.update(cx, |store, cx| {
          store.set_conn(mfa(), cx);
          assert!(!windows::is_open(Surface::Main, cx));
        })
      });
      assert!(main_open(cx));
    }

    #[gpui_kit::test]
    fn a_prompt_from_core_opens_the_closed_main_window(cx: &mut TestAppContext) {
      let core = start(english(), cx);
      cx.run_until_parked();
      assert!(!main_open(cx));
      core.conn.send_replace(mfa());
      cx.run_until_parked();
      assert!(main_open(cx));
    }

    /// Core sends the desktop notices (1.14); a second set from the store would show each one twice.
    #[gpui_kit::test]
    fn the_store_adds_no_notice_of_its_own_and_passes_core_events_on(cx: &mut TestAppContext) {
      let mut app = english();
      app.updates.app = Some(Ok(Release {
        version: "99.0.0".into(),
        url: "https://github.com/techneut92/gp-client/releases/tag/v99.0.0".into(),
      }));
      let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
      let ending = SessionInfo {
        expires_at: Some(now + 300),
        ..session(Extension::None)
      };
      let up = |extension| ConnSnapshot {
        connected: connected(Some(SessionInfo {
          extension,
          ..ending.clone()
        })),
        ..snapshot(1, Phase::Connected)
      };
      let core = start_with(up(Extension::None), app, cx);
      cx.executor().advance_clock(Duration::from_secs(5));
      cx.run_until_parked();
      core.conn.send_replace(up(Extension::Extended { at: now }));
      cx.run_until_parked();
      core.conn.send_replace(ConnSnapshot {
        ended: Some(DisconnectReason::Dropped {
          retries: 2,
          failure: None,
        }),
        ..snapshot(1, Phase::Idle)
      });
      cx.run_until_parked();
      assert!(core.emitted.borrow().is_empty());
      assert!(!main_open(cx));

      core
        .events
        .send(CoreEvent::CallbackRejected)
        .expect("the store listens");
      cx.run_until_parked();
      assert_eq!(*core.emitted.borrow(), [StoreEvent::CallbackRejected]);
    }

    /// As in 1.6.1, only http and https URLs open (gpui-capabilities 8.2).
    #[gpui_kit::test]
    fn a_url_from_core_opens_only_when_it_is_http_or_https(cx: &mut TestAppContext) {
      let core = start(english(), cx);
      let open = |url: &str, cx: &mut TestAppContext| {
        core
          .events
          .send(CoreEvent::OpenUrl(url.into()))
          .expect("the store listens");
        cx.run_until_parked();
        cx.opened_url()
      };
      for url in ["file:///etc/passwd", "smb://host/share", "x-other-app:run"] {
        assert_eq!(open(url, cx), None, "{url}");
      }
      let page = "http://127.0.0.1:41823/9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d";
      assert_eq!(open(page, cx).as_deref(), Some(page));
    }

    #[gpui_kit::test]
    fn an_extension_result_shows_for_its_time(cx: &mut TestAppContext) {
      let core = start(english(), cx);
      let up = |extension| ConnSnapshot {
        connected: connected(Some(session(extension))),
        ..snapshot(1, Phase::Connected)
      };
      core.conn.send_replace(up(Extension::None));
      cx.run_until_parked();
      core.conn.send_replace(up(Extension::Failed {
        at: 5,
        failure: Failure {
          kind: FailureKind::Network,
          detail: String::new(),
          server: None,
          unsupported: None,
        },
      }));
      cx.run_until_parked();
      let shown = |cx: &mut TestAppContext| cx.update(|cx| core.store.read(cx).ui.extension_result);
      assert_eq!(shown(cx), Some(false));
      cx.executor()
        .advance_clock(EXTENSION_RESULT_VISIBLE - Duration::from_millis(1));
      cx.run_until_parked();
      assert_eq!(shown(cx), Some(false));
      cx.executor().advance_clock(Duration::from_millis(1));
      cx.run_until_parked();
      assert_eq!(shown(cx), None);
    }
  }
}
