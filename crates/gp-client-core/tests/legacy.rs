//! Design 6.2 and 7.3: with `conn_migrated_to_identity: false`, the legacy connection settings seed the
//! identities exactly as 1.6.1 does. The expected vault was seeded by the 1.6.1 code from the same file.

#[path = "compat/fixtures.rs"]
mod fixtures;

use fixtures::{copy, fixture, key_of, plaintext};
use gp_client_core::config::ConfigStore;
use gp_client_core::config::legacy::LegacyConnection;
use gp_client_core::vault::Vault;

#[test]
fn legacy_settings_seed_the_identities_as_1_6_1_does() {
  let dir = tempfile::tempdir().unwrap();
  let config = ConfigStore::load(copy("config-legacy.json", dir.path()));
  assert!(!config.unreadable() && !config.config().conn_migrated_to_identity);
  let path = copy("identities-pre-1.5.enc", dir.path());
  let key = key_of(&path);

  let mut vault = Vault::load(path.clone());
  vault.unlock_with_key(key.clone()).unwrap();
  vault
    .seed_legacy(&LegacyConnection::from_config(config.config()))
    .unwrap();

  let expected = plaintext(&fixture("identities-pre-1.5-seeded-by-1.6.1.enc"), &key);
  assert_eq!(plaintext(&path, &key), expected);
  assert_eq!(expected[1]["user_agent"], "PAN GlobalProtect/6.1");
}
