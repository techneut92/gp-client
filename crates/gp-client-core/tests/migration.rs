//! Design 7.3: every 1.6.1 fixture loads, a save and a reload keep every field, and the 2.0 fields default.

#[path = "compat/fixtures.rs"]
mod fixtures;

use fixtures::{copy, json_file, key_of, plaintext};
use gp_client_core::config::{ConfigStore, InterfaceSize, SsoGraphics};
use gp_client_core::identity::{AuthMethod, GatewayModeSetting, Identity, NumericField};
use gp_client_core::protocol::IpPreference;
use gp_client_core::vault::Vault;

#[test]
fn every_config_fixture_loads_and_round_trips() {
  for name in ["config-default.json", "config-migrated.json", "config-legacy.json"] {
    let dir = tempfile::tempdir().unwrap();
    let path = copy(name, dir.path());
    let original = json_file(&path);
    let mut store = ConfigStore::load(path.clone());
    assert!(!store.unreadable(), "{name}");
    let config = store.config().clone();
    assert_eq!((config.locale, config.selected_identity), (None, None), "{name}");
    assert_eq!(config.sso_graphics, SsoGraphics::Default, "{name}");
    assert_eq!(config.interface_size, InterfaceSize::default(), "{name}");

    store.update(|c| c.start_minimized = !c.start_minimized).unwrap();
    store.update(|c| c.start_minimized = !c.start_minimized).unwrap();
    assert_eq!(json_file(&path), original, "{name}");
    assert_eq!(ConfigStore::load(path).config(), store.config(), "{name}");
  }
  let migrated = ConfigStore::load(fixtures::fixture("config-migrated.json"));
  let config = migrated.config();
  assert!(config.remember_unlock && config.conn_migrated_to_identity && config.start_minimized);
  assert!(!config.run_at_startup);
  assert_eq!(config.rest["url"], "vpn.example.com");
}

/// Loads a 1.6.1 vault fixture through `Vault`, checks that every 2.0 field defaults, saves the identity
/// `save` unchanged and checks that the plaintext and a reload keep every field.
fn load_save_reload(name: &str, save: &str) -> Vec<Identity> {
  let dir = tempfile::tempdir().unwrap();
  let path = copy(name, dir.path());
  let before = std::fs::read(&path).unwrap();
  let key = key_of(&path);
  let original = plaintext(&path, &key);

  let mut vault = Vault::load(path.clone());
  assert!(vault.status().exists && !vault.status().unlocked);
  vault.unlock_with_key(key.clone()).unwrap();
  let identities = vault.identities().unwrap().to_vec();
  for identity in &identities {
    assert_eq!(identity.gateway_mode(), GatewayModeSetting::Ask, "{}", identity.name);
    assert_eq!(identity.gateway_ip(), IpPreference::Auto, "{}", identity.name);
    let tunnel = identity.tunnel_options();
    assert_eq!((tunnel.engine, tunnel.rekey), (None, None), "{}", identity.name);
    assert!(!identity.hip && !identity.auto_extend_session);
    assert!(identity.last_cert.is_none() && identity.gateway_fixed.is_none());
    assert!(identity.sso_origins.is_empty() && !identity.sso_forget_pending && identity.rest.is_empty());
  }

  let unchanged = vault.identity(save).unwrap();
  vault.save_identity(Some(save), unchanged).unwrap();
  assert_ne!(std::fs::read(&path).unwrap(), before);
  assert_eq!(plaintext(&path, &key), original);
  let mut again = Vault::load(path);
  again.unlock_with_key(key).unwrap();
  assert_eq!(again.identities().unwrap(), identities.as_slice());
  identities
}

#[test]
fn the_1_6_1_vault_loads_and_a_save_keeps_every_field() {
  let identities = load_save_reload("identities.enc", "Password");
  let methods: Vec<_> = identities.iter().map(|i| (i.name.as_str(), i.auth_method())).collect();
  assert_eq!(
    methods,
    [
      ("Auto detect", AuthMethod::Auto),
      ("Card stored", AuthMethod::SmartCard),
      ("Card ask PIN", AuthMethod::SmartCard),
      ("Card ask cert", AuthMethod::SmartCard),
      ("Card ask both", AuthMethod::SmartCard),
      ("Cert file", AuthMethod::CertFile),
      ("SAML browser", AuthMethod::Saml),
      ("Password", AuthMethod::Password),
    ]
  );
  let asks: Vec<_> = identities[1..5].iter().map(|i| (i.ask_cert, i.ask_pin)).collect();
  assert_eq!(asks, [(false, false), (false, true), (true, false), (true, true)]);
  assert_eq!(identities[1].pin.expose(), "S3cr3t-PIN-4711");
  assert_eq!(identities[5].key_password.expose(), "hunter2-pw");
  assert!(identities[6].browser_sign_in());
  assert_eq!(identities[6].dns_domains, ["corp.example.com", "example.internal"]);

  let password = &identities[7];
  assert_eq!(
    password.numeric_errors(),
    [NumericField::Mtu, NumericField::ReconnectTimeout]
  );
  assert_eq!(password.tunnel_options().mtu, 9216);
  assert_eq!(password.tunnel_options().reconnect_timeout_secs, 100_000);
}

#[test]
fn the_vault_1_6_1_seeded_from_a_pre_1_5_install_loads_and_a_save_keeps_every_field() {
  let identities = load_save_reload("identities-pre-1.5-seeded-by-1.6.1.enc", "Legacy card");
  assert_eq!(identities.len(), 2);
  for identity in &identities {
    assert_eq!(identity.user_agent, "PAN GlobalProtect/6.1", "{}", identity.name);
  }
}

#[test]
fn a_pre_1_5_vault_loads_with_defaults_and_keeps_its_values() {
  let dir = tempfile::tempdir().unwrap();
  let path = copy("identities-pre-1.5.enc", dir.path());
  let key = key_of(&path);
  let original = plaintext(&path, &key);
  assert!(
    original[0].get("auth_view").is_none(),
    "the fixture has no connection fields"
  );

  let mut vault = Vault::load(path.clone());
  vault.unlock_with_key(key.clone()).unwrap();
  let card = vault.identity("Legacy card").unwrap();
  assert_eq!(card.auth_method(), AuthMethod::SmartCard);
  assert_eq!((card.cert_id.as_str(), card.pin.expose()), ("01", "S3cr3t-PIN-4711"));
  assert_eq!((card.os.as_str(), card.mtu, card.ask_pin), ("", 0, false));

  vault.save_identity(Some("Legacy card"), card).unwrap();
  let written = plaintext(&path, &key);
  for (old, new) in original.as_array().unwrap().iter().zip(written.as_array().unwrap()) {
    for (field, value) in old.as_object().unwrap() {
      assert_eq!(&new[field], value, "{field}");
    }
  }
}
