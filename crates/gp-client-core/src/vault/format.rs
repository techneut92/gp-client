//! The 1.6.1 vault file, byte for byte: `[16 salt][12 nonce][ChaCha20-Poly1305 ciphertext and tag]`, no
//! associated data, key = Argon2id (v0x13, m = 64 MiB, t = 3, p = 1) of the master PIN and the salt.
//! The parameters are fixed: changing them makes every existing vault unreadable.

use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, OsRng};
use chacha20poly1305::{AeadCore, ChaCha20Poly1305, Key, KeyInit, Nonce};
use zeroize::Zeroizing;

pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
pub const KEY_LEN: usize = 32;
const HEADER_LEN: usize = SALT_LEN + NONCE_LEN;

pub type Salt = [u8; SALT_LEN];
pub type VaultKey = Zeroizing<[u8; KEY_LEN]>;

/// Decryption failed: the PIN is wrong or the file was altered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrongKey;

pub fn new_salt() -> Salt {
  let mut salt = [0u8; SALT_LEN];
  OsRng.fill_bytes(&mut salt);
  salt
}

/// The salt of a file 1.6.1 would accept as a vault (longer than the header), else `None`.
pub fn salt_of(file: &[u8]) -> Option<Salt> {
  (file.len() > HEADER_LEN).then(|| file[..SALT_LEN].try_into().expect("checked length"))
}

/// Argon2id over the PIN's UTF-8 bytes. Slow on purpose: call it off the UI thread and the async workers.
pub fn derive_key(pin: &str, salt: &Salt) -> VaultKey {
  let params = argon2::Params::new(64 * 1024, 3, 1, Some(KEY_LEN)).expect("fixed Argon2 parameters are valid");
  let mut key = Zeroizing::new([0u8; KEY_LEN]);
  argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
    .hash_password_into(pin.as_bytes(), salt, key.as_mut())
    .expect("salt and output lengths are valid");
  key
}

/// Encrypts `plaintext` with a fresh nonce into the file layout.
pub fn seal(key: &VaultKey, salt: &Salt, plaintext: &[u8]) -> Vec<u8> {
  let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
  let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
  let ciphertext = cipher
    .encrypt(&nonce, plaintext)
    .expect("ChaCha20-Poly1305 encryption of an in-memory buffer cannot fail");
  let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
  out.extend_from_slice(salt);
  out.extend_from_slice(&nonce);
  out.extend_from_slice(&ciphertext);
  out
}

/// Decrypts a vault file with a derived key.
pub fn open(key: &VaultKey, file: &[u8]) -> Result<Zeroizing<Vec<u8>>, WrongKey> {
  if file.len() <= HEADER_LEN {
    return Err(WrongKey);
  }
  let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
  cipher
    .decrypt(Nonce::from_slice(&file[SALT_LEN..HEADER_LEN]), &file[HEADER_LEN..])
    .map(Zeroizing::new)
    .map_err(|_| WrongKey)
}

/// Derives the key from the file's own salt and decrypts.
pub fn open_with_pin(pin: &str, file: &[u8]) -> Result<Zeroizing<Vec<u8>>, WrongKey> {
  let salt = salt_of(file).ok_or(WrongKey)?;
  open(&derive_key(pin, &salt), file)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn key(byte: u8) -> VaultKey {
    Zeroizing::new([byte; KEY_LEN])
  }

  #[test]
  fn seal_then_open_round_trips_with_a_fresh_nonce_each_time() {
    let salt = new_salt();
    let a = seal(&key(1), &salt, b"[]");
    let b = seal(&key(1), &salt, b"[]");
    assert_eq!(&a[..SALT_LEN], &salt);
    assert_ne!(a[SALT_LEN..HEADER_LEN], b[SALT_LEN..HEADER_LEN]);
    assert_eq!(&*open(&key(1), &a).unwrap(), b"[]");
    assert_eq!(salt_of(&a), Some(salt));
  }

  #[test]
  fn a_wrong_key_a_flipped_bit_or_a_short_file_does_not_open() {
    let mut file = seal(&key(1), &new_salt(), b"[]");
    assert_eq!(open(&key(2), &file), Err(WrongKey));
    let last = file.len() - 1;
    file[last] ^= 1;
    assert_eq!(open(&key(1), &file), Err(WrongKey));
    assert_eq!(open(&key(1), &[0; HEADER_LEN]), Err(WrongKey));
    assert_eq!(salt_of(&[0; HEADER_LEN]), None);
  }
}
