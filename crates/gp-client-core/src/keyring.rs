//! The remembered master PIN: the 1.6.1 Secret Service item, unchanged, and on Windows an item in the
//! Credential Manager of the user. Best-effort: a missing, locked or broken secret store reads as "nothing
//! stored". Blocking calls: core makes them in `spawn_blocking`.

#[cfg(windows)]
use std::collections::HashMap;
#[cfg(unix)]
use std::{sync::Arc, time::Duration};

#[cfg(unix)]
use keyring_core::CredentialStore;
#[cfg(windows)]
use keyring_core::api::CredentialStoreApi;
use keyring_core::{Entry, Error};
use zeroize::Zeroizing;

use crate::APP_ID;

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

#[cfg(windows)]
fn entry() -> Option<Entry> {
  entry_of(APP_ID)
}

/// The item stays on this machine: unless told so it can leave with a roaming profile.
#[cfg(windows)]
fn entry_of(service: &str) -> Option<Entry> {
  windows_native_keyring_store::Store::new()
    .and_then(|store| store.build(service, ACCOUNT, Some(&HashMap::from([("persistence", "Local")]))))
    .inspect_err(|e| tracing::debug!("the Credential Manager is unavailable: {e}"))
    .ok()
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

  /// Making the entry reads nothing.
  #[cfg(windows)]
  fn available(&self) -> bool {
    entry().is_some()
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

#[cfg(all(test, windows))]
mod tests {
  use super::*;

  /// An item of its own for a test, removed at its end.
  struct TestEntry(Entry);

  impl Drop for TestEntry {
    fn drop(&mut self) {
      let _ = self.0.delete_credential();
    }
  }

  #[test]
  fn an_item_in_the_credential_manager_stays_on_this_machine() {
    let service = format!("{APP_ID}.test.{}", uuid::Uuid::new_v4());
    let item = || entry_of(&service).unwrap();
    let guard = TestEntry(item());
    assert!(matches!(item().get_password(), Err(Error::NoEntry)));
    for pin in ["0000", "a longer one"] {
      item().set_password(pin).unwrap();
      assert_eq!(item().get_password().unwrap(), pin);
    }
    assert_eq!(item().get_attributes().unwrap()["persistence"], "Local");
    guard.0.delete_credential().unwrap();
    assert!(matches!(item().delete_credential(), Err(Error::NoEntry)));
  }
}
