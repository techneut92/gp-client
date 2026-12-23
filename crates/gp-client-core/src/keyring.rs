//! The remembered master PIN: the 1.6.1 Secret Service item, unchanged. Best-effort: a missing, locked
//! or broken secret store reads as "nothing stored". Blocking D-Bus calls: core calls them in
//! `spawn_blocking`.

#[cfg(unix)]
use std::{sync::Arc, time::Duration};

#[cfg(unix)]
use keyring_core::CredentialStore;
use keyring_core::{Entry, Error};
use zeroize::Zeroizing;

#[cfg(unix)]
use crate::APP_ID;

#[cfg(unix)]
const ACCOUNT: &str = "vault-master-pin";
#[cfg(unix)]
const SECRET_SERVICE: &str = "org.freedesktop.secrets";
#[cfg(unix)]
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the remembered PIN lives; [`SecretService`] in the app.
pub(crate) trait PinStore: Send + Sync {
  /// Whether a secret store runs or can be started. Never touches the stored item, so it never unlocks
  /// the keyring and never prompts.
  fn available(&self) -> bool;
  fn load(&self) -> Option<Zeroizing<String>>;
  fn store(&self, pin: &str);
  fn clear(&self);
}

pub(crate) struct SecretService;

/// Nothing keeps the PIN on Windows yet.
#[cfg(windows)]
fn entry() -> Option<Entry> {
  None
}

/// The item through libdbus, found by its service and user attributes as keyring 3 wrote it in 1.6.1.
#[cfg(unix)]
fn entry() -> Option<Entry> {
  dbus_secret_service_keyring_store::Store::new()
    .and_then(|store| {
      let store: Arc<CredentialStore> = store;
      Entry::new_in_store(&store, APP_ID, ACCOUNT)
    })
    .inspect_err(|e| tracing::debug!("secret service unavailable: {e}"))
    .ok()
}

impl PinStore for SecretService {
  /// Asks the session bus whether `org.freedesktop.secrets` has an owner or can be activated; the
  /// Flatpak may talk to that name, so its bus proxy answers too.
  #[cfg(unix)]
  fn available(&self) -> bool {
    let probe = async {
      let bus = zbus::connection::Builder::session()
        .method_timeout(PROBE_TIMEOUT)
        .build()
        .await?;
      let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
      let name = zbus::names::BusName::try_from(SECRET_SERVICE)?;
      zbus::Result::Ok(
        dbus.name_has_owner(name).await?
          || dbus
            .list_activatable_names()
            .await?
            .iter()
            .any(|n| n.as_str() == SECRET_SERVICE),
      )
    };
    zbus::block_on(probe)
      .inspect_err(|e| tracing::debug!("secret service unavailable: {e}"))
      .unwrap_or(false)
  }

  #[cfg(windows)]
  fn available(&self) -> bool {
    false
  }

  fn load(&self) -> Option<Zeroizing<String>> {
    match entry()?.get_password() {
      Ok(pin) => Some(Zeroizing::new(pin)),
      Err(Error::NoEntry) => None,
      Err(e) => {
        tracing::warn!("could not read the unlock PIN from the keyring: {e}");
        None
      }
    }
  }

  fn store(&self, pin: &str) {
    if let Some(e) = entry()
      && let Err(err) = e.set_password(pin)
    {
      tracing::warn!("could not store the unlock PIN in the keyring: {err}");
    }
  }

  fn clear(&self) {
    if let Some(e) = entry() {
      match e.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => {}
        Err(err) => tracing::warn!("could not clear the unlock PIN from the keyring: {err}"),
      }
    }
  }
}
