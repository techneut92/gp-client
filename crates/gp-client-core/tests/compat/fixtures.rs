//! Shared by the migration tests: the 1.6.1 fixtures, copied into a temp dir so a save never touches them.
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::path::{Path, PathBuf};

use gp_client_core::vault::format::{self, VaultKey};
use serde_json::Value;

/// The master PIN of every fixture vault.
pub const PIN: &str = "000000";

pub fn fixture(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("tests/fixtures/v1_6_1")
    .join(name)
}

pub fn copy(name: &str, dir: &Path) -> PathBuf {
  let path = dir.join(name);
  std::fs::copy(fixture(name), &path).unwrap();
  path
}

/// The key of a vault file, from its own salt. Argon2: slow in a debug build, so derive once per file.
pub fn key_of(path: &Path) -> VaultKey {
  let bytes = std::fs::read(path).unwrap();
  format::derive_key(PIN, &format::salt_of(&bytes).unwrap())
}

/// A vault file's plaintext as JSON.
pub fn plaintext(path: &Path, key: &VaultKey) -> Value {
  let bytes = std::fs::read(path).unwrap();
  serde_json::from_slice(&format::open(key, &bytes).unwrap()).unwrap()
}

pub fn json_file(path: &Path) -> Value {
  serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}
