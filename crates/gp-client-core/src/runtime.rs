//! Core's runtime (design 1.4) and the store: config, vault and the desktop files, published as
//! [`AppSnapshot`]. One router task hands each [`Command`] to the store, the session actor or the system
//! task. Argon2, the keyring and file I/O run in `spawn_blocking`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use anyhow::Context as _;
use gp_sso::contract::SessionCookie;
use tokio::sync::{broadcast, mpsc, watch};
use zeroize::Zeroizing;

use crate::card_pins::{CardPins, Given};
#[cfg(windows)]
use crate::cards::Cards;
use crate::config::legacy::LegacyConnection;
use crate::config::{Config, ConfigError, ConfigStore, LocaleChoice, SettingsForm};
use crate::handle::{Command, CoreHandle, StoreCommand};
use crate::identity::Identity;
use crate::import::{self, ImportError};
use crate::keyring::{PinStore, SecretService};
#[cfg(unix)]
use crate::pkcs11;
use crate::pkcs11::CertInfo;
use crate::protocol::Secret;
use crate::session::snapshot::{AppSnapshot, ConnSnapshot, CoreEvent, ImportState, OtherAdapter, VaultStatus};
use crate::session::{self, SessionCommand};
#[cfg(windows)]
use crate::sso::handler::Links;
use crate::system::{self, SystemCommand};
#[cfg(unix)]
use crate::tiling;
use crate::vault::{Vault, VaultError};
use crate::{autostart, paths};

/// The D-Bus bus the backend is reached on, or its named pipe on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bus {
  /// The installed service.
  System,
  /// Tests against the mock service.
  Session,
  #[cfg(windows)]
  Pipe {
    /// Without the `\\.\pipe\` before it.
    name: String,
    trust: Trust,
  },
}

/// Who may serve the pipe. Anything else gets nothing, not even the first message.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
  /// The process that Windows runs as the installed service.
  Service,
  /// Whatever an administrator runs, for a service in a console, which Windows does not know as one. No release
  /// build has this.
  #[cfg(debug_assertions)]
  Administrators,
  /// What the user who runs this process serves, such as the mock service.
  #[cfg(any(test, feature = "test-support"))]
  SameUser,
}

#[derive(Debug, Clone)]
pub struct CoreOptions {
  pub bus: Bus,
  /// The SSO helper binary.
  pub helper: PathBuf,
}

impl Default for CoreOptions {
  fn default() -> Self {
    Self {
      bus: Bus::System,
      helper: paths::helper_binary(),
    }
  }
}

pub struct Core;

impl Core {
  /// Loads the config and the vault state, starts core's runtime and tasks, and returns the handle.
  /// Call it before the toolkit starts; the first snapshot is complete when this returns.
  pub fn start(options: CoreOptions) -> anyhow::Result<CoreHandle> {
    Self::start_in(options, Env::here()?)
  }

  pub(crate) fn start_in(options: CoreOptions, env: Env) -> anyhow::Result<CoreHandle> {
    let runtime = runtime()?;
    let started = build(options, env, runtime.handle());
    runtime.spawn(session::handle(Arc::clone(&started.state), started.session));
    runtime.spawn(system::handle(started.state, started.system, started.handle.clone()));
    Ok(started.handle)
  }
}

/// Two workers, never dropped: core lives as long as the process.
fn runtime() -> anyhow::Result<&'static tokio::runtime::Runtime> {
  static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
  if let Some(runtime) = RUNTIME.get() {
    return Ok(runtime);
  }
  let runtime = tokio::runtime::Builder::new_multi_thread()
    .worker_threads(2)
    .thread_name("gp-core")
    .enable_all()
    .build()
    .context("starting core's runtime")?;
  Ok(RUNTIME.get_or_init(|| runtime))
}

pub(crate) type LookForAdapters = Arc<dyn Fn() -> Vec<OtherAdapter> + Send + Sync>;

/// Where core reads and writes outside its own runtime state.
pub(crate) struct Env {
  pub config_file: PathBuf,
  pub vault_file: PathBuf,
  /// The host's `~/.config`, for the autostart entry and the tiling rules.
  pub host_config_dir: Option<PathBuf>,
  /// The key of the user whose values Windows runs at sign-in; `None` in tests, which leave it alone.
  #[cfg(windows)]
  pub run_key: Option<String>,
  /// The links that a sign-in in the browser ends with; `None` in tests without links of their own.
  #[cfg(windows)]
  pub links: Option<Links>,
  #[cfg(windows)]
  pub cards: Cards,
  /// The network adapters of others that a tunnel can remove or stop now; `None` where it leaves them alone. Blocks.
  pub other_adapters: Option<LookForAdapters>,
  /// The folder for the installer of an update, which each update empties.
  #[cfg(windows)]
  pub updates_dir: PathBuf,
  /// `XDG_CURRENT_DESKTOP`, for the tiling rules.
  pub current_desktop: String,
  pub import: Option<import::Locations>,
  pub flatpak: bool,
  pub pins: Box<dyn PinStore>,
}

impl Env {
  fn here() -> anyhow::Result<Self> {
    Ok(Self {
      config_file: paths::config_file().context("no config directory")?,
      vault_file: paths::vault_file().context("no config directory")?,
      host_config_dir: paths::host_config_dir(),
      #[cfg(windows)]
      run_key: Some(autostart::RUN_KEY.to_owned()),
      #[cfg(windows)]
      links: Some(Links::of_a_sign_in()),
      #[cfg(windows)]
      cards: Cards::of_the_user(),
      #[cfg(unix)]
      other_adapters: None,
      #[cfg(windows)]
      other_adapters: Some(Arc::new(crate::adapters::at_risk)),
      #[cfg(windows)]
      updates_dir: paths::updates_dir().context("no folder for local data")?,
      current_desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
      import: import::Locations::here(),
      flatpak: paths::is_flatpak(),
      pins: Box::new(SecretService),
    })
  }
}

/// The identity provider's session cookies for one identity. A sign-in holds on to those that were there at its start,
/// so what it brings stays with an identity that got another name, and goes nowhere when the identity was deleted or
/// has another sign-in by then.
pub(crate) type SessionCookies = Arc<Mutex<Vec<SessionCookie>>>;

/// The name that the identity of an attempt has now, for what the attempt writes back to it.
pub(crate) type CurrentName = Arc<Mutex<String>>;

pub(crate) struct CoreState {
  #[allow(dead_code, reason = "read by the session actor")]
  pub options: CoreOptions,
  pub env: Env,
  #[allow(dead_code, reason = "written by the session actor")]
  pub conn: watch::Sender<ConnSnapshot>,
  pub app: watch::Sender<AppSnapshot>,
  #[allow(dead_code, reason = "written by the session actor")]
  pub events: broadcast::Sender<CoreEvent>,
  vault: Arc<tokio::sync::Mutex<Vault>>,
  config: Mutex<ConfigStore>,
  /// The backend's `VpncScripts()` list, once known; `None` flags no script.
  allowed_vpnc_scripts: Mutex<Option<Vec<String>>>,
  /// Per identity, kept while the app runs and never written to disk: the sign-in helper ends after each sign-in, and
  /// its cookie file only keeps cookies with an expiry date.
  session_cookies: Mutex<HashMap<String, SessionCookies>>,
  /// Those that an attempt still holds; a rename changes them.
  current_names: Mutex<Vec<Weak<Mutex<String>>>>,
  card_pins: Mutex<CardPins>,
  /// An update that the user started ends the backend and brings another.
  backend_replaced: AtomicBool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a remembered PIN may stay: Remember unlock is on, or unknown while the config is unreadable.
fn pin_kept(store: &ConfigStore) -> bool {
  store.unreadable() || store.config().remember_unlock
}

/// `(run_at_startup, start_minimized)`, which the autostart entry follows; `None` while the config is
/// unreadable, when the entry is left alone.
fn autostart_settings(store: &ConfigStore) -> Option<(bool, bool)> {
  let config = store.config();
  (!store.unreadable()).then_some((config.run_at_startup, config.start_minimized))
}

impl CoreState {
  /// Runs `op` on the vault on a blocking thread, then publishes the vault and the identities.
  /// Lock order: the vault, then the config.
  pub(crate) async fn vault_op<T: Send + 'static>(
    self: &Arc<Self>,
    op: impl FnOnce(&mut Vault, &CoreState) -> T + Send + 'static,
  ) -> T {
    let mut vault = Arc::clone(&self.vault).lock_owned().await;
    let state = Arc::clone(self);
    tokio::task::spawn_blocking(move || {
      let out = op(&mut vault, &state);
      state.publish_vault(&vault);
      out
    })
    .await
    .expect("vault operation panicked")
  }

  /// Runs `op` on a blocking thread; for file I/O that does not touch the vault.
  async fn blocking<T: Send + 'static>(self: &Arc<Self>, op: impl FnOnce(&CoreState) -> T + Send + 'static) -> T {
    let state = Arc::clone(self);
    tokio::task::spawn_blocking(move || op(&state))
      .await
      .expect("blocking operation panicked")
  }

  /// The smart-card certificates to choose from. Linux reads them from the card through `module`, Windows has them
  /// in its store and is asked whether their card is there. Blocks.
  pub(crate) fn certificates(&self, module: &str) -> Vec<CertInfo> {
    #[cfg(unix)]
    let (found, source) = (pkcs11::enumerate(module), "pkcs11-tool not run");
    #[cfg(windows)]
    let (found, source) = {
      let _ = module;
      (self.env.cards.list(), "the certificates of Windows not read")
    };
    found
      .inspect_err(|e| tracing::warn!("{source}: {e}"))
      .unwrap_or_default()
  }

  pub(crate) fn card_pins(&self) -> MutexGuard<'_, CardPins> {
    lock(&self.card_pins)
  }

  /// What `read` says of the PINs once no card looks at `pin` any more: until then nobody knows whether it is refused.
  pub(crate) async fn after_look<T>(&self, pin: &Secret, read: impl FnOnce(&mut CardPins) -> T) -> T {
    loop {
      let over = {
        let mut pins = self.card_pins();
        match pins.looking(pin) {
          Some(over) => over,
          None => return read(&mut pins),
        }
      };
      over.cancelled().await;
    }
  }

  /// The card refused a PIN: it is remembered no longer, so that the next connect asks for one.
  pub(crate) async fn forget_card_pin(self: &Arc<Self>, (certificate, refused): Given) {
    let forgotten = self
      .vault_op(move |vault, _| vault.forget_pin(&certificate, &refused))
      .await;
    if let Err(e) = forgotten {
      tracing::warn!("a refused PIN stays in the vault: {e:?}");
    }
  }

  /// Whether a backend that leaves now, or is not there, is no fault.
  pub(crate) fn backend_is_replaced(&self) -> bool {
    self.backend_replaced.load(Ordering::SeqCst)
  }

  #[cfg(windows)]
  pub(crate) fn replace_backend(&self, replaced: bool) {
    self.backend_replaced.store(replaced, Ordering::SeqCst);
  }

  pub(crate) fn session_cookies(&self, identity: &str) -> SessionCookies {
    let mut all = lock(&self.session_cookies);
    Arc::clone(all.entry(identity.to_owned()).or_default())
  }

  fn rename_session_cookies(&self, before: &str, after: String) {
    let mut all = lock(&self.session_cookies);
    if let Some(cookies) = all.remove(before) {
      all.insert(after, cookies);
    }
  }

  fn drop_session_cookies(&self, identity: &str) {
    if let Some(cookies) = lock(&self.session_cookies).remove(identity) {
      lock(&cookies).clear();
    }
  }

  pub(crate) fn config(&self) -> Config {
    lock(&self.config).config().clone()
  }

  /// Runs `op` on the config store, then publishes the config. Blocking.
  fn with_config<T>(&self, op: impl FnOnce(&mut ConfigStore) -> T) -> T {
    let mut store = lock(&self.config);
    let out = op(&mut store);
    self.publish_config(&store);
    out
  }

  /// Changes the config, writes it when it changed and publishes it. Blocking. A write that turns
  /// Remember unlock off also clears the remembered PIN, so the keyring agrees with the saved config.
  /// That includes the first write over an unreadable config, whose own setting was unknown until the
  /// write replaced it (design 6.2), whatever setting the write was for.
  pub(crate) fn update_config(&self, change: impl FnOnce(&mut Config)) -> Result<bool, ConfigError> {
    let (written, turned_off) = self.with_config(|store| {
      let kept = pin_kept(store);
      store.update(change).map(|written| (written, kept && !pin_kept(store)))
    })?;
    if turned_off {
      self.env.pins.clear();
    }
    Ok(written)
  }

  /// Clears the remembered PIN unless the config in effect keeps it. Blocking.
  fn clear_pin_unless_kept(&self) {
    let kept = pin_kept(&lock(&self.config));
    if !kept {
      self.env.pins.clear();
    }
  }

  fn update_selection(&self, change: impl FnOnce(&mut Option<String>)) {
    if let Err(e) = self.with_config(|store| store.remember(|c| change(&mut c.selected_identity))) {
      tracing::warn!("selection not saved: {e:?}");
    }
  }

  /// Lets a tunnel hit these network adapters of others from now on. Blocking.
  pub(crate) fn allow_adapters(&self, ids: Vec<String>) {
    if let Err(e) = self.with_config(|store| store.remember(|c| c.allowed_adapters.extend(ids))) {
      tracing::warn!("the allowed network adapters not saved: {e:?}");
    }
  }

  fn publish_config(&self, store: &ConfigStore) {
    self.app.send_if_modified(|s| {
      let changed = s.config != *store.config() || s.config_unreadable != store.unreadable();
      s.config.clone_from(store.config());
      s.config_unreadable = store.unreadable();
      changed
    });
  }

  fn publish_vault(&self, vault: &Vault) {
    let allowed = lock(&self.allowed_vpnc_scripts);
    let identities = vault.summaries(allowed.as_deref());
    self.app.send_modify(|s| {
      s.vault = VaultStatus {
        unlocking: s.vault.unlocking,
        ..vault.status()
      };
      s.identities = identities;
    });
  }

  #[allow(dead_code, reason = "called by the session actor after VpncScripts()")]
  pub(crate) async fn set_allowed_vpnc_scripts(self: &Arc<Self>, scripts: Option<Vec<String>>) {
    *lock(&self.allowed_vpnc_scripts) = scripts;
    self.vault_op(|_, _| ()).await;
  }

  pub(crate) async fn identity(&self, name: &str) -> Result<Identity, VaultError> {
    self.vault.lock().await.identity(name)
  }

  /// The identity of an attempt, and its name from now on.
  pub(crate) async fn identity_to_connect(&self, name: &str) -> Result<(Identity, CurrentName), VaultError> {
    // Held to the end: a rename takes the vault too, so the name misses none.
    let vault = self.vault.lock().await;
    let identity = vault.identity(name)?;
    let current = CurrentName::new(Mutex::new(name.to_owned()));
    let mut names = lock(&self.current_names);
    names.retain(|name| name.strong_count() > 0);
    names.push(Arc::downgrade(&current));
    Ok((identity, current))
  }

  fn rename_current(&self, before: &str, after: &str) {
    for name in lock(&self.current_names).iter().filter_map(Weak::upgrade) {
      let mut name = lock(&name);
      if *name == before {
        after.clone_into(&mut name);
      }
    }
  }
}

pub(crate) struct Started {
  pub handle: CoreHandle,
  pub state: Arc<CoreState>,
  pub session: mpsc::UnboundedReceiver<SessionCommand>,
  pub system: mpsc::UnboundedReceiver<SystemCommand>,
}

/// Loads the state, publishes the first snapshot and starts the router, the store and the start-up
/// work. The session and system receivers are for their tasks.
pub(crate) fn build(options: CoreOptions, env: Env, runtime: &tokio::runtime::Handle) -> Started {
  let config = ConfigStore::load(env.config_file.clone());
  let vault = Vault::load(env.vault_file.clone());
  let import_available = env.import.as_ref().is_some_and(import::Locations::available);
  let first = AppSnapshot {
    vault: VaultStatus {
      unlocking: vault.status().exists && config.config().remember_unlock,
      ..vault.status()
    },
    config: config.config().clone(),
    config_unreadable: config.unreadable(),
    import: ImportState {
      available: import_available,
      predecessor_installed: import_available && import::predecessor_installed(env.flatpak),
    },
    ..AppSnapshot::default()
  };
  let (app, app_rx) = watch::channel(first);
  let (conn, conn_rx) = watch::channel(ConnSnapshot::default());
  let (events, _) = broadcast::channel(32);
  let state = Arc::new(CoreState {
    options,
    env,
    conn,
    app,
    events: events.clone(),
    vault: Arc::new(tokio::sync::Mutex::new(vault)),
    config: Mutex::new(config),
    allowed_vpnc_scripts: Mutex::new(None),
    session_cookies: Mutex::default(),
    current_names: Mutex::default(),
    card_pins: Mutex::default(),
    backend_replaced: AtomicBool::default(),
  });

  let (commands, commands_rx) = mpsc::unbounded_channel();
  let (store_tx, store_rx) = mpsc::unbounded_channel();
  let (session_tx, session_rx) = mpsc::unbounded_channel();
  let (system_tx, system_rx) = mpsc::unbounded_channel();
  runtime.spawn(route(Arc::clone(&state), commands_rx, store_tx, session_tx, system_tx));
  runtime.spawn(store(Arc::clone(&state), store_rx));
  let desktop = Arc::clone(&state);
  runtime.spawn_blocking(move || {
    sync_desktop_files(&desktop);
    probe_keyring(&desktop);
  });
  runtime.spawn(remembered_unlock(Arc::clone(&state)));
  Started {
    handle: CoreHandle::new(commands, conn_rx, app_rx, events, runtime.clone()),
    state,
    session: session_rx,
    system: system_rx,
  }
}

async fn route(
  state: Arc<CoreState>,
  mut commands: mpsc::UnboundedReceiver<Command>,
  store: mpsc::UnboundedSender<StoreCommand>,
  session: mpsc::UnboundedSender<SessionCommand>,
  system: mpsc::UnboundedSender<SystemCommand>,
) {
  while let Some(command) = commands.recv().await {
    let delivered = match command {
      Command::Store(c) => store.send(c).is_ok(),
      Command::Session(c) => session.send(c).is_ok(),
      Command::System(c) => system.send(c).is_ok(),
      // Here, so that it is known before the command that follows it.
      Command::PinTyped(pin) => {
        state.card_pins().typed(&pin);
        true
      }
    };
    if !delivered {
      tracing::error!("a core task has stopped; command dropped");
    }
  }
}

/// The unlock with the remembered PIN, which can wait on a keyring prompt. The desktop files and the
/// keyring probe run beside it, so the float rules are in place before the first window maps.
async fn remembered_unlock(state: Arc<CoreState>) {
  let unlocking = state.app.borrow().vault.unlocking;
  if !unlocking {
    return;
  }
  state
    .vault_op(|vault, state| {
      let Some(pin) = state.env.pins.load() else { return };
      match vault.unlock(&pin) {
        Ok(()) => migrate_legacy(vault, state),
        Err(e) => tracing::info!("the remembered PIN did not unlock the vault: {e:?}"),
      }
    })
    .await;
  state.app.send_modify(|s| s.vault.unlocking = false);
}

/// Whether a Secret Service answers, at start and after a reset; it never reads the stored PIN, so it
/// never prompts.
fn probe_keyring(state: &CoreState) {
  let available = state.env.pins.available();
  state
    .app
    .send_if_modified(|s| std::mem::replace(&mut s.keyring_available, available) != available);
}

/// Writes or removes what starts the app at sign-in.
fn apply_autostart(env: &Env, enabled: bool, minimized: bool) -> std::io::Result<()> {
  #[cfg(unix)]
  return match &env.host_config_dir {
    Some(dir) => autostart::apply(dir, enabled, minimized, env.flatpak),
    None => Err(std::io::Error::other("no home directory")),
  };
  #[cfg(windows)]
  return match &env.run_key {
    Some(key) => autostart::apply(key, enabled, minimized),
    None => Ok(()),
  };
}

/// The autostart entry follows the settings, except while the config is unreadable; the tiling rules
/// go in at every start.
fn sync_desktop_files(state: &CoreState) {
  #[cfg(unix)]
  let Some(dir) = &state.env.host_config_dir else { return };
  let store = lock(&state.config);
  if let Some((enabled, minimized)) = autostart_settings(&store)
    && let Err(e) = apply_autostart(&state.env, enabled, minimized)
  {
    tracing::warn!("autostart entry not updated: {e}");
  }
  drop(store);
  #[cfg(unix)]
  tiling::ensure(dir, &state.env.current_desktop);
}

/// The 1.6.1 migration of the formerly global connection settings, once, after an unlock. An unreadable
/// config counts as migrated (see [`ConfigStore::load`]).
fn migrate_legacy(vault: &mut Vault, state: &CoreState) {
  let legacy = {
    let store = lock(&state.config);
    if store.config().conn_migrated_to_identity {
      return;
    }
    LegacyConnection::from_config(store.config())
  };
  if let Err(e) = vault.seed_legacy(&legacy) {
    tracing::warn!("connection settings not moved to the identities: {e:?}");
    return;
  }
  if let Err(e) = state.update_config(|c| c.conn_migrated_to_identity = true) {
    tracing::warn!("migration flag not saved: {e:?}");
  }
}

async fn store(state: Arc<CoreState>, mut commands: mpsc::UnboundedReceiver<StoreCommand>) {
  while let Some(command) = commands.recv().await {
    match command {
      StoreCommand::CreateVault { pin, remember, reply } => {
        let _ = reply.send(create_vault(&state, pin, remember).await);
      }
      StoreCommand::Unlock { pin, reply } => {
        let result = state
          .vault_op(move |vault, state| {
            vault.unlock(&pin)?;
            if state.config().remember_unlock {
              state.env.pins.store(&pin);
            }
            migrate_legacy(vault, state);
            Ok(())
          })
          .await;
        let _ = reply.send(result);
      }
      StoreCommand::ResetVault { reply } => {
        let result = state
          .vault_op(|vault, state| {
            vault.reset()?;
            for (_, cookies) in lock(&state.session_cookies).drain() {
              lock(&cookies).clear();
            }
            state.env.pins.clear();
            state.update_selection(|selected| *selected = None);
            probe_keyring(state);
            Ok(())
          })
          .await;
        let _ = reply.send(result);
      }
      StoreCommand::Identity { name, reply } => {
        let _ = reply.send(state.identity(&name).await);
      }
      StoreCommand::SaveIdentity {
        previous_name,
        mut identity,
        reply,
      } => {
        let result = state
          .vault_op(move |vault, state| {
            // The form can still have one that its card refused since it was opened.
            let given = identity
              .cert_uri()
              .map(|certificate| (certificate, identity.pin.clone()));
            if let Some(given) = given.filter(|given| state.card_pins().refused_by_its_card(given)) {
              identity.forget_pin(&given.1);
            }
            let name = identity.name.clone();
            let before = previous_name.as_deref().unwrap_or(&name);
            let same = vault
              .identity(before)
              .is_ok_and(|before| before.signs_in_like(&identity));
            vault.save_identity(previous_name.as_deref(), *identity)?;
            state.rename_current(before, &name);
            if same {
              state.rename_session_cookies(before, name.clone());
            } else {
              state.drop_session_cookies(before);
            }
            if let Some(previous) = previous_name {
              follow_selection(state, &previous, Some(name));
            }
            Ok(())
          })
          .await;
        let _ = reply.send(result);
      }
      StoreCommand::DeleteIdentity { name, reply } => {
        let result = state
          .vault_op(move |vault, state| {
            vault.delete_identity(&name)?;
            state.drop_session_cookies(&name);
            follow_selection(state, &name, None);
            Ok(())
          })
          .await;
        let _ = reply.send(result);
      }
      StoreCommand::ForgetSignIn { name, reply } => {
        let result = state
          .vault_op(move |vault, state| {
            vault.identity(&name)?;
            state.drop_session_cookies(&name);
            vault
              .modify(&name, |identity| {
                if !identity.sso_origins.is_empty() {
                  identity.sso_forget_pending = true;
                }
                true
              })
              .map(drop)
          })
          .await;
        let _ = reply.send(result);
      }
      StoreCommand::Select { name } => {
        state
          .blocking(move |s| s.update_selection(|selected| *selected = Some(name)))
          .await;
      }
      StoreCommand::ScanCerts { module, reply } => {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
          let certs = tokio::task::spawn_blocking(move || state.certificates(&module))
            .await
            .unwrap_or_default();
          let _ = reply.send(certs);
        });
      }
      StoreCommand::SaveSettings { form, reply } => {
        let _ = reply.send(state.blocking(move |s| save_settings(s, &form)).await);
      }
      StoreCommand::SetLocale(choice) => {
        state
          .blocking(move |s| {
            let locale = match choice {
              LocaleChoice::System => None,
              LocaleChoice::Fixed(locale) => Some(locale),
            };
            if let Err(e) = s.update_config(|c| c.locale = locale) {
              tracing::warn!("language not saved: {e:?}");
            }
          })
          .await;
      }
      StoreCommand::SetInterfaceSize(size) => {
        state
          .blocking(move |s| {
            if let Err(e) = s.update_config(|c| c.interface_size = size) {
              tracing::warn!("size of the interface not saved: {e:?}");
            }
          })
          .await;
      }
      StoreCommand::SetTrayOnline(online) => {
        state
          .app
          .send_if_modified(|s| std::mem::replace(&mut s.tray_online, online) != online);
      }
      StoreCommand::ImportGpgui { reply } => {
        let _ = reply.send(import_gpgui(&state).await);
      }
      StoreCommand::RemovePredecessor { reply } => {
        let result = state
          .blocking(|s| {
            let locations = s.env.import.as_ref().ok_or_else(no_home)?;
            locations.remove_predecessor(s.env.flatpak)?;
            s.app.send_modify(|a| a.import.available = false);
            Ok(())
          })
          .await;
        let _ = reply.send(result);
      }
    }
  }
}

async fn create_vault(state: &Arc<CoreState>, pin: Zeroizing<String>, remember: bool) -> Result<(), VaultError> {
  state
    .vault_op(move |vault, state| {
      vault.create(&pin)?;
      let saved = state.update_config(|c| c.remember_unlock = remember);
      if let Err(e) = &saved {
        tracing::warn!("unlock preference not saved: {e:?}");
      }
      // A stored PIN belongs to an older vault, so it goes even while the config is unreadable.
      if saved.is_ok() && state.config().remember_unlock {
        state.env.pins.store(&pin);
      } else {
        state.env.pins.clear();
      }
      migrate_legacy(vault, state);
      Ok(())
    })
    .await
}

/// Keeps `config.selected_identity` on a renamed identity and drops it with a deleted one.
fn follow_selection(state: &CoreState, previous: &str, next: Option<String>) {
  if next.as_deref() == Some(previous) {
    return;
  }
  state.update_selection(|selected| {
    if selected.as_deref() == Some(previous) {
      *selected = next;
    }
  });
}

/// Remember unlock off clears the PIN at every save, also an unchanged one, which retries a clear that
/// failed; not while the config is unreadable, whose own setting is unknown. The autostart entry is
/// written only when its settings changed, or when this save replaced an unreadable config, so a save
/// of another setting never reports an entry it did not touch; the next start retries a failed one.
fn save_settings(state: &CoreState, form: &SettingsForm) -> Result<(), ConfigError> {
  let before = autostart_settings(&lock(&state.config));
  state.update_config(|c| {
    c.tray_icon = form.tray_icon.as_str().to_owned();
    c.run_at_startup = form.run_at_startup;
    c.start_minimized = form.start_minimized;
    c.remember_unlock = form.remember_unlock;
  })?;
  state.clear_pin_unless_kept();
  let after = autostart_settings(&lock(&state.config));
  if after == before {
    return Ok(());
  }
  let Some((enabled, minimized)) = after else {
    return Ok(());
  };
  apply_autostart(&state.env, enabled, minimized).map_err(|e| ConfigError::Autostart { detail: e.to_string() })
}

fn no_home() -> ImportError {
  ImportError::Import {
    detail: "no home directory".into(),
  }
}

/// Imports, reloads the vault state, then removes the predecessor.
async fn import_gpgui(state: &Arc<CoreState>) -> Result<usize, ImportError> {
  state
    .vault_op(|vault, state| {
      let locations = state.env.import.as_ref().ok_or_else(no_home)?;
      let imported = state.with_config(|store| locations.import(store))?;
      *vault = Vault::load(vault.path().to_path_buf());
      locations.remove_predecessor(state.env.flatpak)?;
      state.app.send_modify(|a| a.import.available = false);
      Ok(imported)
    })
    .await
}

#[cfg(test)]
mod tests {
  use std::path::Path;
  use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
  use std::time::Duration;

  use super::*;
  use crate::config::{InterfaceSize, TrayIcon};
  use crate::vault::format;

  /// Counts the reads of the stored PIN and the probes; the probe answers `available`. A read waits
  /// while an [`OpenPrompt`] lives.
  #[derive(Clone)]
  struct MemoryPins {
    pin: Arc<Mutex<Option<String>>>,
    available: Arc<AtomicBool>,
    prompt: Arc<AtomicBool>,
    loads: Arc<AtomicUsize>,
    probes: Arc<AtomicUsize>,
  }

  impl Default for MemoryPins {
    fn default() -> Self {
      Self {
        pin: Arc::default(),
        available: Arc::new(AtomicBool::new(true)),
        prompt: Arc::default(),
        loads: Arc::default(),
        probes: Arc::default(),
      }
    }
  }

  impl MemoryPins {
    fn get(&self) -> Option<String> {
      lock(&self.pin).clone()
    }

    fn open_prompt(&self) -> OpenPrompt {
      self.prompt.store(true, Ordering::SeqCst);
      OpenPrompt(Arc::clone(&self.prompt))
    }
  }

  /// A keyring prompt nobody has answered yet; dropping it answers, also when a test panics, so the
  /// runtime is not left waiting on the blocked read.
  struct OpenPrompt(Arc<AtomicBool>);

  impl Drop for OpenPrompt {
    fn drop(&mut self) {
      self.0.store(false, Ordering::SeqCst);
    }
  }

  impl PinStore for MemoryPins {
    fn available(&self) -> bool {
      self.probes.fetch_add(1, Ordering::SeqCst);
      self.available.load(Ordering::SeqCst)
    }
    fn load(&self) -> Option<Zeroizing<String>> {
      self.loads.fetch_add(1, Ordering::SeqCst);
      while self.prompt.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
      }
      self.get().map(Zeroizing::new)
    }
    fn store(&self, pin: &str) {
      *lock(&self.pin) = Some(pin.to_owned());
    }
    fn clear(&self) {
      *lock(&self.pin) = None;
    }
  }

  fn env(root: &Path, pins: &MemoryPins) -> Env {
    Env {
      config_file: root.join("gp-client/config.json"),
      vault_file: root.join("gp-client/identities.enc"),
      host_config_dir: Some(root.join("host-config")),
      #[cfg(windows)]
      run_key: None,
      #[cfg(windows)]
      links: None,
      #[cfg(windows)]
      cards: Cards::Test(Default::default()),
      other_adapters: None,
      #[cfg(windows)]
      updates_dir: root.join("updates"),
      current_desktop: "COSMIC".into(),
      import: Some(import::Locations {
        ours: root.join("gp-client"),
        sources: vec![root.join("gpgui-ng")],
      }),
      flatpak: false,
      pins: Box::new(pins.clone()),
    }
  }

  fn start(root: &Path, pins: &MemoryPins) -> Started {
    let options = CoreOptions {
      bus: Bus::Session,
      helper: PathBuf::from("/nonexistent/gp-client-sso"),
    };
    build(options, env(root, pins), &tokio::runtime::Handle::current())
  }

  async fn settle(app: &mut watch::Receiver<AppSnapshot>, done: impl FnMut(&AppSnapshot) -> bool) -> AppSnapshot {
    tokio::time::timeout(Duration::from_secs(120), app.wait_for(done))
      .await
      .expect("snapshot did not settle")
      .expect("core stopped")
      .clone()
  }

  fn named(name: &str) -> Identity {
    Identity {
      name: name.into(),
      portal: "vpn.example.com".into(),
      ..Identity::default()
    }
  }

  fn autostart_entry(root: &Path) -> PathBuf {
    root.join("host-config/autostart/gp-client.desktop")
  }

  #[cfg(unix)]
  fn cosmic_rules(root: &Path) -> PathBuf {
    root.join("host-config/cosmic/com.system76.CosmicSettings.WindowRules/v1/tiling_exception_custom")
  }

  #[tokio::test]
  async fn first_run_creates_remembers_edits_and_resets() {
    let root = tempfile::tempdir().unwrap();
    let pins = MemoryPins::default();
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    settle(&mut app, |s| s.keyring_available).await;
    assert!(!app.borrow().vault.exists);
    #[cfg(unix)]
    assert!(autostart_entry(root.path()).exists(), "run_at_startup defaults to on");
    #[cfg(unix)]
    assert!(cosmic_rules(root.path()).exists());
    assert!(!root.path().join("host-config/pop-shell").exists());

    let short = core.create_vault(Zeroizing::new("123".into()), true).await.unwrap();
    assert_eq!(short, Err(VaultError::TooShort));
    core
      .create_vault(Zeroizing::new("0000".into()), true)
      .await
      .unwrap()
      .unwrap();
    let snapshot = app.borrow().clone();
    assert!(snapshot.vault.unlocked && snapshot.vault.exists);
    assert!(snapshot.config.remember_unlock && snapshot.config.conn_migrated_to_identity);
    assert_eq!(pins.get().as_deref(), Some("0000"));

    core.save_identity(None, named("Work")).await.unwrap().unwrap();
    core.select("Work");
    settle(&mut app, |s| s.config.selected_identity.as_deref() == Some("Work")).await;
    let renamed = Identity {
      mtu: 1300,
      ..named("Office")
    };
    core.save_identity(Some("Work".into()), renamed).await.unwrap().unwrap();
    let snapshot = app.borrow().clone();
    assert_eq!(
      snapshot.identities.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
      ["Office"]
    );
    assert_eq!(snapshot.config.selected_identity.as_deref(), Some("Office"));
    assert_eq!(core.identity("Office").await.unwrap().unwrap().mtu, 1300);
    assert_eq!(
      core.save_identity(None, named("Office")).await.unwrap(),
      Err(VaultError::DuplicateName)
    );
    core.delete_identity("Office").await.unwrap().unwrap();
    assert!(app.borrow().identities.is_empty());
    assert_eq!(app.borrow().config.selected_identity, None);

    let form = SettingsForm {
      tray_icon: TrayIcon::Ring,
      run_at_startup: false,
      start_minimized: true,
      remember_unlock: false,
    };
    core.save_settings(form).await.unwrap().unwrap();
    assert_eq!(pins.get(), None);
    assert!(!autostart_entry(root.path()).exists());
    assert_eq!(app.borrow().config.tray_icon(), TrayIcon::Ring);

    let large = InterfaceSize::STEPS[5];
    core.set_locale(LocaleChoice::Fixed("fy".into()));
    core.set_interface_size(large);
    core.set_tray_online(true);
    settle(&mut app, |s| s.tray_online && s.config.interface_size == large).await;
    let saved = ConfigStore::load(root.path().join("gp-client/config.json"));
    assert_eq!(saved.config().locale.as_deref(), Some("fy"));
    assert_eq!(saved.config().interface_size, large);

    core.reset_vault().await.unwrap().unwrap();
    assert!(!root.path().join("gp-client/identities.enc").exists());
    assert!(!app.borrow().vault.exists);
  }

  fn legacy_install(root: &Path, config: &str) -> Vec<u8> {
    let dir = root.join("gp-client");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.json"), config).unwrap();
    let mut vault = Vault::load(dir.join("identities.enc"));
    vault.create("0000").unwrap();
    vault.save_identity(None, named("Work")).unwrap();
    vault
      .modify("Work", |i| {
        i.sso_origins = vec!["https://idp.example.com".into()];
        true
      })
      .unwrap();
    std::fs::read(dir.join("identities.enc")).unwrap()
  }

  #[tokio::test]
  async fn the_remembered_pin_unlocks_at_start_and_the_legacy_settings_move_once() {
    let root = tempfile::tempdir().unwrap();
    legacy_install(
      root.path(),
      r#"{"remember_unlock":true,"conn_migrated_to_identity":false,"os":"Linux","mtu":1300,"url":"old"}"#,
    );
    let pins = MemoryPins::default();
    pins.store("0000");
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    let snapshot = settle(&mut app, |s| s.vault.unlocked && !s.vault.unlocking).await;
    assert!(snapshot.config.conn_migrated_to_identity);
    assert_eq!(snapshot.config.rest["url"], "old");
    let work = core.identity("Work").await.unwrap().unwrap();
    assert_eq!(
      (work.os.as_str(), work.mtu, work.user_agent.as_str()),
      ("Linux", 1300, "PAN GlobalProtect")
    );

    core.forget_sign_in("Work").await.unwrap().unwrap();
    let work = core.identity("Work").await.unwrap().unwrap();
    assert!(work.sso_forget_pending);
    assert_eq!(work.sso_origins.len(), 1);
    assert_eq!(core.forget_sign_in("Gone").await.unwrap(), Err(VaultError::NotFound));
  }

  /// The General tab as `Config::default()` has it.
  fn default_settings() -> SettingsForm {
    SettingsForm {
      tray_icon: TrayIcon::Shield,
      run_at_startup: true,
      start_minimized: false,
      remember_unlock: false,
    }
  }

  #[tokio::test]
  async fn an_unreadable_config_is_left_alone_and_never_starts_the_legacy_migration() {
    let root = tempfile::tempdir().unwrap();
    let config_file = root.path().join("gp-client/config.json");
    let invalid = root.path().join("gp-client/config.json.invalid");
    let vault_before = legacy_install(root.path(), r#"{"remember_unlock": tru"#);
    let pins = MemoryPins::default();
    pins.store("0000");
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    let snapshot = settle(&mut app, |s| s.keyring_available).await;
    assert!(snapshot.config_unreadable && snapshot.vault.exists && !snapshot.vault.unlocked);
    assert!(!autostart_entry(root.path()).exists());

    core.unlock(Zeroizing::new("0000".into())).await.unwrap().unwrap();
    core.select("Work");
    core.save_settings(default_settings()).await.unwrap().unwrap();
    assert_eq!(pins.get().as_deref(), Some("0000"), "its remember setting is unknown");
    assert!(app.borrow().config_unreadable);
    assert_eq!(core.identity("Work").await.unwrap().unwrap().os, "");
    assert_eq!(app.borrow().config.selected_identity.as_deref(), Some("Work"));
    assert_eq!(
      std::fs::read(root.path().join("gp-client/identities.enc")).unwrap(),
      vault_before
    );
    assert_eq!(std::fs::read(&config_file).unwrap(), br#"{"remember_unlock": tru"#);
    assert!(!invalid.exists());

    let tuned = Identity {
      os: "Linux".into(),
      auth_view: "browser".into(),
      mtu: 1300,
      ..core.identity("Work").await.unwrap().unwrap()
    };
    core.save_identity(Some("Work".into()), tuned).await.unwrap().unwrap();
    core.set_locale(LocaleChoice::Fixed("nl".into()));
    settle(&mut app, |s| !s.config_unreadable).await;
    assert_eq!(std::fs::read(&invalid).unwrap(), br#"{"remember_unlock": tru"#);
    let written = ConfigStore::load(config_file);
    assert!(written.config().conn_migrated_to_identity);
    assert_eq!(written.config().selected_identity.as_deref(), Some("Work"));

    let restarted = start(root.path(), &pins).handle;
    settle(&mut restarted.app(), |s| s.keyring_available).await;
    restarted.unlock(Zeroizing::new("0000".into())).await.unwrap().unwrap();
    let work = restarted.identity("Work").await.unwrap().unwrap();
    assert_eq!(
      (work.os.as_str(), work.auth_view.as_str(), work.mtu),
      ("Linux", "browser", 1300)
    );
  }

  /// The first write over an unreadable config saves Remember unlock off, so the PIN goes with it.
  #[tokio::test]
  async fn a_language_change_over_an_unreadable_config_clears_the_remembered_pin() {
    let root = tempfile::tempdir().unwrap();
    legacy_install(root.path(), r#"{"remember_unlock": tru"#);
    let pins = MemoryPins::default();
    pins.store("0000");
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    settle(&mut app, |s| s.keyring_available).await;
    assert_eq!(pins.get().as_deref(), Some("0000"), "its remember setting is unknown");

    core.set_locale(LocaleChoice::Fixed("nl".into()));
    settle(&mut app, |s| !s.config_unreadable).await;
    // The store runs its commands in order, so the language change is done when this answers.
    let _ = core.identity("Work").await.unwrap();
    let saved = ConfigStore::load(root.path().join("gp-client/config.json"));
    assert!(!saved.unreadable() && !saved.config().remember_unlock);
    assert_eq!(pins.get(), None);
  }

  /// The entry is a link outside the Flatpak's grants, which cannot be written.
  #[cfg(unix)]
  #[tokio::test]
  async fn a_settings_save_writes_the_autostart_entry_only_when_its_settings_change() {
    let root = tempfile::tempdir().unwrap();
    let entry = autostart_entry(root.path());
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    let outside = root.path().join("outside-the-grants/gp-client.desktop");
    std::os::unix::fs::symlink(&outside, &entry).unwrap();
    let pins = MemoryPins::default();
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    settle(&mut app, |s| s.keyring_available).await;

    let ring = SettingsForm {
      tray_icon: TrayIcon::Ring,
      ..default_settings()
    };
    core.save_settings(ring.clone()).await.unwrap().unwrap();
    assert_eq!(app.borrow().config.tray_icon(), TrayIcon::Ring);
    let minimized = SettingsForm {
      start_minimized: true,
      ..ring
    };
    let saved = core.save_settings(minimized).await.unwrap();
    assert!(matches!(saved, Err(ConfigError::Autostart { .. })), "{saved:?}");
    assert!(app.borrow().config.start_minimized);
    assert_eq!(std::fs::read_link(&entry).unwrap(), outside);
  }

  #[cfg(windows)]
  #[tokio::test]
  async fn what_starts_at_sign_in_follows_the_settings() {
    let root = tempfile::tempdir().unwrap();
    let key = autostart::TestKey::new();
    let env = Env {
      run_key: Some(key.0.clone()),
      ..env(root.path(), &MemoryPins::default())
    };
    let options = CoreOptions {
      bus: Bus::Session,
      helper: PathBuf::from("gp-client-sso.exe"),
    };
    let core = build(options, env, &tokio::runtime::Handle::current()).handle;
    settle(&mut core.app(), |s| s.keyring_available).await;
    let shown = key.value().expect("run_at_startup defaults to on");
    let minimized = SettingsForm {
      start_minimized: true,
      ..default_settings()
    };
    core.save_settings(minimized).await.unwrap().unwrap();
    assert_eq!(key.value(), Some(format!("{shown} --hidden")));
    let off = SettingsForm {
      run_at_startup: false,
      ..default_settings()
    };
    core.save_settings(off).await.unwrap().unwrap();
    assert_eq!(key.value(), None);
  }

  /// The probe never reads the PIN, and a remembered PIN that cannot be read (a locked keyring, a
  /// dismissed prompt) still leaves the keyring available.
  #[tokio::test]
  async fn a_start_reads_the_stored_pin_once_and_only_when_remember_unlock_is_on() {
    for (config, stored, loads, unlocked) in [
      (None, None, 0, false),
      (
        Some(r#"{"remember_unlock":false,"conn_migrated_to_identity":true}"#),
        Some("0000"),
        0,
        false,
      ),
      (
        Some(r#"{"remember_unlock":true,"conn_migrated_to_identity":true}"#),
        Some("0000"),
        1,
        true,
      ),
      (
        Some(r#"{"remember_unlock":true,"conn_migrated_to_identity":true}"#),
        None,
        1,
        false,
      ),
    ] {
      let root = tempfile::tempdir().unwrap();
      if let Some(config) = config {
        legacy_install(root.path(), config);
      }
      let pins = MemoryPins::default();
      if let Some(pin) = stored {
        pins.store(pin);
      }
      let core = start(root.path(), &pins).handle;
      let snapshot = settle(&mut core.app(), |s| s.keyring_available && !s.vault.unlocking).await;
      assert_eq!(pins.loads.load(Ordering::SeqCst), loads, "{config:?} {stored:?}");
      assert_eq!(snapshot.vault.unlocked, unlocked, "{config:?} {stored:?}");
    }
  }

  #[tokio::test]
  async fn the_desktop_files_and_the_probe_do_not_wait_for_the_remembered_pin() {
    let root = tempfile::tempdir().unwrap();
    legacy_install(
      root.path(),
      r#"{"remember_unlock":true,"conn_migrated_to_identity":true}"#,
    );
    let pins = MemoryPins::default();
    pins.store("0000");
    let prompt = pins.open_prompt();
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    let snapshot = settle(&mut app, |s| s.keyring_available).await;
    assert!(snapshot.vault.unlocking && !snapshot.vault.unlocked);
    #[cfg(unix)]
    assert!(autostart_entry(root.path()).exists());
    #[cfg(unix)]
    assert!(cosmic_rules(root.path()).exists());

    drop(prompt);
    settle(&mut app, |s| s.vault.unlocked && !s.vault.unlocking).await;
  }

  #[tokio::test]
  async fn the_keyring_is_probed_again_after_a_reset() {
    let root = tempfile::tempdir().unwrap();
    let pins = MemoryPins::default();
    pins.available.store(false, Ordering::SeqCst);
    let core = start(root.path(), &pins).handle;
    tokio::time::timeout(Duration::from_secs(120), async {
      while pins.probes.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
    })
    .await
    .expect("no probe at start");
    core
      .create_vault(Zeroizing::new("0000".into()), false)
      .await
      .unwrap()
      .unwrap();
    assert!(!core.app().borrow().keyring_available);

    pins.available.store(true, Ordering::SeqCst);
    core.reset_vault().await.unwrap().unwrap();
    assert!(core.app().borrow().keyring_available);
    assert_eq!(pins.loads.load(Ordering::SeqCst), 0);
  }

  #[tokio::test]
  async fn the_remembered_pin_is_cleared_whenever_remember_unlock_is_off() {
    let root = tempfile::tempdir().unwrap();
    let pins = MemoryPins::default();
    pins.store("9999");
    let core = start(root.path(), &pins).handle;
    settle(&mut core.app(), |s| s.keyring_available).await;
    core
      .create_vault(Zeroizing::new("0000".into()), false)
      .await
      .unwrap()
      .unwrap();
    assert_eq!(pins.get(), None, "left by an older vault");

    pins.store("0000");
    core.save_settings(default_settings()).await.unwrap().unwrap();
    assert_eq!(pins.get(), None, "a clear that failed before is retried");
  }

  /// The config write fails after the vault write: Remember unlock stays off, so no PIN stays stored.
  #[tokio::test]
  async fn a_new_vault_keeps_the_pin_only_when_remember_unlock_was_saved() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("gp-client/.config.json.tmp/in-the-way")).unwrap();
    let pins = MemoryPins::default();
    pins.store("9999");
    let core = start(root.path(), &pins).handle;
    settle(&mut core.app(), |s| s.keyring_available).await;
    core
      .create_vault(Zeroizing::new("0000".into()), true)
      .await
      .unwrap()
      .unwrap();
    let snapshot = core.app().borrow().clone();
    assert!(snapshot.vault.unlocked && !snapshot.config.remember_unlock);
    assert!(!root.path().join("gp-client/config.json").exists());
    assert_eq!(pins.get(), None);
  }

  #[tokio::test]
  async fn the_gpgui_import_copies_reloads_and_removes() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("gpgui-ng");
    std::fs::create_dir_all(&source).unwrap();
    let key = zeroize::Zeroizing::new([9u8; format::KEY_LEN]);
    std::fs::write(
      source.join("identities.enc"),
      format::seal(&key, &format::new_salt(), b"[]"),
    )
    .unwrap();
    std::fs::write(source.join("config.json"), br#"{"tray_icon":"ring"}"#).unwrap();

    let pins = MemoryPins::default();
    let core = start(root.path(), &pins).handle;
    let mut app = core.app();
    let first = settle(&mut app, |s| s.keyring_available).await;
    assert!(first.import.available && !first.vault.exists);

    assert_eq!(core.import_gpgui().await.unwrap(), Ok(2));
    let snapshot = app.borrow().clone();
    assert!(!snapshot.import.available && snapshot.vault.exists);
    assert_eq!(snapshot.config.tray_icon(), TrayIcon::Ring);
    assert!(!source.exists());
  }
}
