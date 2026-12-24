//! The encrypted identity store (design 6.3). Synchronous and slow by design (Argon2): the core runs every
//! call in `spawn_blocking`.
//!
//! Writes mutate a copy, encrypt it, write it atomically with mode 0600 and only then replace the
//! identities in memory. A plaintext that decrypts but does not decode leaves the vault `Unreadable`:
//! every write is refused and the file is never touched; only a reset removes it.

pub mod format;

use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use crate::config::legacy::LegacyConnection;
use crate::identity::Identity;
use crate::paths::write_atomic;
use crate::protocol::Secret;
use crate::session::snapshot::{IdentitySummary, VaultStatus};
use format::{Salt, VaultKey};

/// Every vault outcome the UI shows; `detail` is English and goes to the log only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
  WrongPin,
  TooShort,
  Locked,
  Unreadable,
  NotFound,
  DuplicateName,
  Write { detail: String },
}

/// The shortest master PIN a new vault accepts, in characters.
pub const MIN_PIN_CHARS: usize = 4;

pub struct Vault {
  path: PathBuf,
  state: State,
}

enum State {
  Absent,
  Locked,
  Unlocked {
    salt: Salt,
    key: VaultKey,
    identities: Vec<Identity>,
  },
  Unreadable,
}

impl Vault {
  /// Reads only whether a vault exists. A file of 28 bytes or less counts as none, as in 1.6.1.
  pub fn load(path: PathBuf) -> Self {
    let state = match std::fs::read(&path) {
      Ok(bytes) if format::salt_of(&bytes).is_some() => State::Locked,
      Ok(_) => State::Absent,
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::Absent,
      Err(e) => {
        tracing::warn!("vault file could not be read: {e}");
        State::Locked
      }
    };
    Self { path, state }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn status(&self) -> VaultStatus {
    VaultStatus {
      exists: !matches!(self.state, State::Absent),
      unlocked: matches!(self.state, State::Unlocked { .. }),
      unreadable: matches!(self.state, State::Unreadable),
      unlocking: false,
    }
  }

  /// First-time setup: a new salt, an empty identity list, written at once.
  pub fn create(&mut self, pin: &str) -> Result<(), VaultError> {
    if pin.chars().count() < MIN_PIN_CHARS {
      return Err(VaultError::TooShort);
    }
    if !matches!(self.state, State::Absent) {
      return Err(VaultError::Write {
        detail: "a vault already exists".into(),
      });
    }
    let salt = format::new_salt();
    let key = format::derive_key(pin, &salt);
    write_sealed(&self.path, &key, &salt, &[])?;
    self.state = State::Unlocked {
      salt,
      key,
      identities: Vec::new(),
    };
    Ok(())
  }

  /// Reads the file again and decrypts it with the PIN.
  pub fn unlock(&mut self, pin: &str) -> Result<(), VaultError> {
    let (bytes, salt) = self.read()?;
    self.open(format::derive_key(pin, &salt), &bytes)
  }

  /// [`Vault::unlock`] with the key already derived from this file's salt.
  pub fn unlock_with_key(&mut self, key: VaultKey) -> Result<(), VaultError> {
    let (bytes, _) = self.read()?;
    self.open(key, &bytes)
  }

  fn read(&mut self) -> Result<(Vec<u8>, Salt), VaultError> {
    match std::fs::read(&self.path) {
      Ok(bytes) => match format::salt_of(&bytes) {
        Some(salt) => Ok((bytes, salt)),
        None => {
          self.state = State::Absent;
          Err(VaultError::NotFound)
        }
      },
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
        self.state = State::Absent;
        Err(VaultError::NotFound)
      }
      Err(e) => {
        tracing::warn!("vault file could not be read: {e}");
        Err(VaultError::Unreadable)
      }
    }
  }

  /// Known limit: serde_json unescapes a string with an escape, such as a secret with `"`, `\` or a
  /// control character, in a private buffer it frees unwiped; only a zeroing allocator could clear it.
  fn open(&mut self, key: VaultKey, bytes: &[u8]) -> Result<(), VaultError> {
    let salt = format::salt_of(bytes).ok_or(VaultError::WrongPin)?;
    let plaintext = format::open(&key, bytes).map_err(|_| VaultError::WrongPin)?;
    match serde_json::from_slice::<Vec<Identity>>(&plaintext) {
      Ok(mut identities) => {
        let mut gone = false;
        for identity in &mut identities {
          for field in REMOVED {
            gone |= identity.rest.remove(field).is_some();
          }
        }
        let list = gone.then(|| identities.clone());
        self.state = State::Unlocked { salt, key, identities };
        // The cookies leave the disk now, not at some later write.
        if let Some(Err(e)) = list.map(|list| self.commit(list)) {
          tracing::warn!("the remembered sign-ins stay in the vault file until its next write: {e:?}");
        }
        Ok(())
      }
      Err(e) => {
        tracing::warn!(
          "vault decrypted but its identities do not decode: {:?} error at line {} column {}",
          e.classify(),
          e.line(),
          e.column()
        );
        self.state = State::Unreadable;
        Err(VaultError::Unreadable)
      }
    }
  }

  /// Forgotten PIN: removes the file; every saved identity is gone.
  pub fn reset(&mut self) -> Result<(), VaultError> {
    match std::fs::remove_file(&self.path) {
      Ok(()) => {}
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => return Err(VaultError::Write { detail: e.to_string() }),
    }
    self.state = State::Absent;
    Ok(())
  }

  pub fn identities(&self) -> Result<&[Identity], VaultError> {
    match &self.state {
      State::Unlocked { identities, .. } => Ok(identities),
      State::Unreadable => Err(VaultError::Unreadable),
      State::Absent | State::Locked => Err(VaultError::Locked),
    }
  }

  pub fn identity(&self, name: &str) -> Result<Identity, VaultError> {
    self
      .identities()?
      .iter()
      .find(|i| i.name == name)
      .cloned()
      .ok_or(VaultError::NotFound)
  }

  pub fn summaries(&self, allowed_vpnc_scripts: Option<&[String]>) -> Vec<IdentitySummary> {
    self
      .identities()
      .map(|list| list.iter().map(|i| i.summary(allowed_vpnc_scripts)).collect())
      .unwrap_or_default()
  }

  /// Adds an identity, or replaces `previous_name` in place: a rename is one write (M19).
  pub fn save_identity(&mut self, previous_name: Option<&str>, mut identity: Identity) -> Result<(), VaultError> {
    let mut list = self.identities()?.to_vec();
    let index = match previous_name {
      Some(previous) => Some(
        list
          .iter()
          .position(|i| i.name == previous)
          .ok_or(VaultError::NotFound)?,
      ),
      None => None,
    };
    if list
      .iter()
      .enumerate()
      .any(|(i, other)| Some(i) != index && other.name == identity.name)
    {
      return Err(VaultError::DuplicateName);
    }
    identity.reconcile(index.map(|i| &list[i]));
    match index {
      Some(i) => list[i] = identity,
      None => list.push(identity),
    }
    self.commit(list)
  }

  pub fn delete_identity(&mut self, name: &str) -> Result<(), VaultError> {
    let mut list = self.identities()?.to_vec();
    let before = list.len();
    list.retain(|i| i.name != name);
    if list.len() == before {
      return Err(VaultError::NotFound);
    }
    self.commit(list)
  }

  /// Changes one identity in a write-back; `change` returns false to leave it as it is.
  /// `Ok(false)` when nothing was written, also when the identity is gone.
  pub fn modify(&mut self, name: &str, change: impl FnOnce(&mut Identity) -> bool) -> Result<bool, VaultError> {
    let mut list = self.identities()?.to_vec();
    let Some(identity) = list.iter_mut().find(|i| i.name == name) else {
      return Ok(false);
    };
    if !change(identity) {
      return Ok(false);
    }
    self.commit(list)?;
    Ok(true)
  }

  /// Removes the remembered PIN `refused` of every identity that gives it to the card of `certificate`, whatever its
  /// name is by now. `Ok(false)` when none has it.
  pub fn forget_pin(&mut self, certificate: &str, refused: &Secret) -> Result<bool, VaultError> {
    let mut list = self.identities()?.to_vec();
    let mut forgotten = false;
    for identity in &mut list {
      forgotten |= identity.cert_uri().as_deref() == Some(certificate) && identity.forget_pin(refused);
    }
    if forgotten {
      self.commit(list)?;
    }
    Ok(forgotten)
  }

  /// The 1.6.1 migration: the connection settings that used to be global go onto every identity.
  pub fn seed_legacy(&mut self, legacy: &LegacyConnection) -> Result<(), VaultError> {
    let mut list = self.identities()?.to_vec();
    if list.is_empty() {
      return Ok(());
    }
    for identity in &mut list {
      legacy.seed(identity);
    }
    self.commit(list)
  }

  fn commit(&mut self, list: Vec<Identity>) -> Result<(), VaultError> {
    let State::Unlocked { salt, key, identities } = &mut self.state else {
      return Err(match self.state {
        State::Unreadable => VaultError::Unreadable,
        _ => VaultError::Locked,
      });
    };
    write_sealed(&self.path, key, salt, &list)?;
    *identities = list;
    Ok(())
  }
}

/// What 2.0 and 2.1 stored for "Remember sign-in", which is gone: the switch, and the portal's cookies.
const REMOVED: [&str; 2] = ["remember_sign_in", "saved_sign_in"];

fn write_sealed(path: &Path, key: &VaultKey, salt: &Salt, identities: &[Identity]) -> Result<(), VaultError> {
  let plaintext = plaintext(identities).map_err(|e| VaultError::Write { detail: e.to_string() })?;
  write_atomic(path, &format::seal(key, salt, &plaintext), 0o600).map_err(|e| VaultError::Write {
    detail: format!("writing {}: {e}", path.display()),
  })
}

/// The identities as JSON in one buffer of the exact size: a buffer that grows leaves copies of the
/// secrets in the memory it frees, which nothing zeroes.
fn plaintext(identities: &[Identity]) -> serde_json::Result<Zeroizing<Vec<u8>>> {
  let mut size = ByteCount(0);
  serde_json::to_writer(&mut size, identities)?;
  let mut plaintext = Zeroizing::new(Vec::with_capacity(size.0));
  serde_json::to_writer(&mut *plaintext, identities)?;
  Ok(plaintext)
}

struct ByteCount(usize);

impl std::io::Write for ByteCount {
  fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
    self.0 += buf.len();
    Ok(buf.len())
  }

  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }
}

#[cfg(test)]
mod tests {
  use zeroize::Zeroizing;

  use super::*;

  fn unlocked(dir: &Path, names: &[&str]) -> Vault {
    let identities = names
      .iter()
      .map(|n| Identity {
        name: (*n).into(),
        ..Identity::default()
      })
      .collect();
    let mut vault = Vault {
      path: dir.join("identities.enc"),
      state: State::Unlocked {
        salt: format::new_salt(),
        key: Zeroizing::new([7; format::KEY_LEN]),
        identities,
      },
    };
    let list = vault.identities().unwrap().to_vec();
    vault.commit(list).unwrap();
    vault
  }

  fn reopen(vault: &Vault) -> Vault {
    let State::Unlocked { key, .. } = &vault.state else {
      panic!("not unlocked")
    };
    let mut again = Vault::load(vault.path.clone());
    again.unlock_with_key(key.clone()).unwrap();
    again
  }

  fn names(vault: &Vault) -> Vec<String> {
    vault.identities().unwrap().iter().map(|i| i.name.clone()).collect()
  }

  #[test]
  fn absent_short_and_present_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identities.enc");
    assert!(!Vault::load(path.clone()).status().exists);
    std::fs::write(&path, [0u8; 28]).unwrap();
    assert!(!Vault::load(path.clone()).status().exists);
    let vault = unlocked(dir.path(), &["a"]);
    let status = Vault::load(vault.path.clone()).status();
    assert!(status.exists && !status.unlocked && !status.unreadable);
  }

  #[test]
  fn a_refused_pin_is_forgotten_for_its_certificate() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = unlocked(dir.path(), &["a", "same card", "other pin", "other certificate"]);
    let mut list = vault.identities().unwrap().to_vec();
    for (identity, (id, pin)) in list
      .iter_mut()
      .zip([("01", "1111"), ("01", "1111"), ("01", "2222"), ("02", "1111")])
    {
      identity.cert_id = id.into();
      identity.pin = pin.into();
    }
    vault.commit(list.clone()).unwrap();
    let uri = list[0].cert_uri().unwrap();
    assert_eq!(vault.forget_pin(&uri, &Secret::new("3333")), Ok(false));
    assert_eq!(vault.forget_pin(&uri, &Secret::new("1111")), Ok(true));
    let vault = reopen(&vault);
    let left: Vec<_> = vault.identities().unwrap().iter().map(|i| i.pin.expose()).collect();
    assert_eq!(left, ["", "", "2222", "1111"]);
  }

  #[test]
  fn the_master_pin_has_a_minimum_and_a_wrong_pin_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identities.enc");
    let mut vault = Vault::load(path.clone());
    assert_eq!(vault.create("123"), Err(VaultError::TooShort));
    assert!(!path.exists());
    vault.create("0000").unwrap();
    assert!(vault.status().unlocked);
    assert_eq!(
      vault.create("0000"),
      Err(VaultError::Write {
        detail: "a vault already exists".into()
      })
    );

    let mut locked = Vault::load(path);
    assert_eq!(locked.identities(), Err(VaultError::Locked));
    assert_eq!(locked.unlock("0001"), Err(VaultError::WrongPin));
    assert!(!locked.status().unlocked);
    locked.unlock("0000").unwrap();
    assert!(locked.identities().unwrap().is_empty());
  }

  #[test]
  fn a_plaintext_that_does_not_decode_makes_the_vault_unreadable_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identities.enc");
    let key = Zeroizing::new([3; format::KEY_LEN]);
    let bytes = format::seal(&key, &format::new_salt(), br#"{"not":"a list"}"#);
    std::fs::write(&path, &bytes).unwrap();

    let mut vault = Vault::load(path.clone());
    assert_eq!(vault.unlock_with_key(key), Err(VaultError::Unreadable));
    assert!(vault.status().unreadable);
    let write = vault.save_identity(None, Identity::default());
    assert_eq!(write, Err(VaultError::Unreadable));
    assert_eq!(vault.modify("x", |_| true), Err(VaultError::Unreadable));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    vault.reset().unwrap();
    assert!(!path.exists());
    assert!(!vault.status().exists);
  }

  #[derive(Clone, Default)]
  struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

  impl std::io::Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
      self.0.lock().unwrap().extend_from_slice(buf);
      Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
      Ok(())
    }
  }

  #[test]
  fn a_decode_failure_logs_no_value_from_the_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identities.enc");
    let key = Zeroizing::new([3; format::KEY_LEN]);
    let plaintext = br#"[{"name":"Work","last_cert":"cookie-SECRET-4711"}]"#;
    std::fs::write(&path, format::seal(&key, &format::new_salt(), plaintext)).unwrap();

    // With one subscriber in the process, a test on another thread that logs the same line first
    // decides that nobody listens to it.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
      .with_writer(move || writer.clone())
      .with_ansi(false)
      .finish();
    let result = tracing::subscriber::with_default(subscriber, || Vault::load(path).unlock_with_key(key));
    assert_eq!(result, Err(VaultError::Unreadable));
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("do not decode"), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
  }

  #[test]
  fn an_unlock_takes_the_remembered_sign_ins_off_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identities.enc");
    let key = Zeroizing::new([3; format::KEY_LEN]);
    let salt = format::new_salt();
    let before = br#"[{"name":"Work","portal":"vpn.example.com","remember_sign_in":true,"saved_sign_in":{"user_auth_cookie":"cookie-ABCDEF"},"from_a_later_2x":1}]"#;
    std::fs::write(&path, format::seal(&key, &salt, before)).unwrap();
    Vault::load(path.clone()).unlock_with_key(key.clone()).unwrap();
    let after = std::fs::read(&path).unwrap();
    let text = String::from_utf8(format::open(&key, &after).unwrap().to_vec()).unwrap();
    assert!(!text.contains("cookie") && !text.contains("sign_in"), "{text}");
    assert!(
      text.contains("vpn.example.com") && text.contains("from_a_later_2x"),
      "{text}"
    );

    Vault::load(path.clone()).unlock_with_key(key).unwrap();
    assert!(std::fs::read(&path).unwrap() == after, "nothing to remove, so no write");
  }

  #[test]
  fn a_rename_is_one_write_in_place_and_survives_a_reload() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = unlocked(dir.path(), &["a", "b", "c"]);
    let renamed = Identity {
      name: "b2".into(),
      password: Secret::new("hunter2-pw"),
      ..vault.identity("b").unwrap()
    };
    vault.save_identity(Some("b"), renamed).unwrap();
    assert_eq!(names(&vault), ["a", "b2", "c"]);
    assert_eq!(names(&reopen(&vault)), ["a", "b2", "c"]);
    assert_eq!(reopen(&vault).identity("b2").unwrap().password.expose(), "hunter2-pw");
  }

  #[test]
  fn duplicate_names_and_vanished_identities_are_refused_without_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = unlocked(dir.path(), &["a", "b"]);
    let before = std::fs::read(&vault.path).unwrap();
    let named = |n: &str| Identity {
      name: n.into(),
      ..Identity::default()
    };
    assert_eq!(vault.save_identity(None, named("a")), Err(VaultError::DuplicateName));
    assert_eq!(
      vault.save_identity(Some("a"), named("b")),
      Err(VaultError::DuplicateName)
    );
    assert_eq!(vault.save_identity(Some("gone"), named("z")), Err(VaultError::NotFound));
    assert_eq!(vault.delete_identity("gone"), Err(VaultError::NotFound));
    assert_eq!(vault.modify("gone", |_| true), Ok(false));
    assert_eq!(vault.modify("a", |_| false), Ok(false));
    assert_eq!(std::fs::read(&vault.path).unwrap(), before);
    vault.save_identity(Some("a"), named("a")).unwrap();
    vault.delete_identity("b").unwrap();
    assert_eq!(names(&reopen(&vault)), ["a"]);
  }

  #[test]
  fn a_failed_write_changes_nothing_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mut vault = unlocked(dir.path(), &["a"]);
    std::fs::remove_file(&vault.path).unwrap();
    std::fs::create_dir(&vault.path).unwrap();
    let result = vault.save_identity(
      None,
      Identity {
        name: "b".into(),
        ..Identity::default()
      },
    );
    assert!(matches!(result, Err(VaultError::Write { .. })));
    assert_eq!(names(&vault), ["a"]);
  }

  #[test]
  fn the_plaintext_is_written_into_one_buffer_of_its_exact_size() {
    let identities: Vec<Identity> = (0..20)
      .map(|i| Identity {
        name: format!("identity {i}"),
        password: Secret::new("p\"w".repeat(100)),
        ..Identity::default()
      })
      .collect();
    let plaintext = plaintext(&identities).unwrap();
    assert_eq!(*plaintext, serde_json::to_vec(&identities).unwrap());
    assert_eq!(plaintext.capacity(), plaintext.len());
  }

  #[test]
  fn writes_are_atomic_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let vault = unlocked(dir.path(), &["a"]);
    let file = std::fs::metadata(&vault.path).unwrap();
    assert!(file.is_file());
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
    let entries: Vec<_> = std::fs::read_dir(dir.path())
      .unwrap()
      .map(|e| e.unwrap().file_name())
      .collect();
    assert_eq!(entries, ["identities.enc"]);
  }
}
