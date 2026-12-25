//! Design 6.4 and 7.3 (G9): a downgraded 1.6.1 decodes the vault and the config 2.0 writes, with every
//! 2.0 field set, and sees every 1.6.1 field unchanged. A downgraded 2.1.0 finds the engines it stored.

#[path = "compat/fixtures.rs"]
mod fixtures;
#[path = "compat/v161.rs"]
mod v161;

use fixtures::{copy, key_of, plaintext};
use gp_client_core::config::{ConfigStore, SsoGraphics};
use gp_client_core::identity::{LastCert, StoredGateway, StoredSignIn};
use gp_client_core::protocol::Secret;
use gp_client_core::vault::{Vault, format};
use serde::Serialize;
use serde_json::{Value, json};

/// Every field of the frozen 1.6.1 value equals the same key of what 2.0 wrote.
fn assert_1_6_1_fields_equal(old: &impl Serialize, written: &Value, expected_fields: usize) {
  let old = serde_json::to_value(old).unwrap();
  let fields = old.as_object().unwrap();
  assert_eq!(fields.len(), expected_fields);
  for (field, value) in fields {
    assert_eq!(&written[field], value, "{field}");
  }
}

#[test]
fn a_downgraded_1_6_1_reads_the_vault_2_0_writes() {
  let dir = tempfile::tempdir().unwrap();
  let path = copy("identities.enc", dir.path());
  let key = key_of(&path);
  let mut vault = Vault::load(path.clone());
  vault.unlock_with_key(key.clone()).unwrap();
  let names: Vec<String> = vault.identities().unwrap().iter().map(|i| i.name.clone()).collect();
  for name in &names {
    let changed = vault.modify(name, |i| {
      i.hip = true;
      i.auto_extend_session = true;
      i.gateway_mode = "fixed".into();
      i.gateway_fixed = Some(StoredGateway {
        name: "EU".into(),
        address: "gw1.example.com".into(),
      });
      i.gateway_ip = "ipv6".into();
      i.rekey_policy = "minutes".into();
      i.rekey_minutes = 90;
      i.proxy = Secret::new("http://proxy.example.com:3128");
      i.proxy_username = Secret::new("alice");
      i.proxy_password = Secret::new("hunter2-pw");
      i.remember_sign_in = true;
      i.saved_sign_in = Some(StoredSignIn {
        server: "vpn.example.com".into(),
        username: "alice".into(),
        host_id: "host-1".into(),
        last_gateway: StoredGateway {
          name: "EU".into(),
          address: "gw1.example.com".into(),
        },
        user_auth_cookie: Secret::new("cookie-ABCDEF"),
        prelogon_user_auth_cookie: Some(Secret::new("cookie-ABCDEF")),
        saved_at: 1_790_000_000,
      });
      i.last_cert = Some(LastCert {
        id: "03".into(),
        manufacturer: "piv_II".into(),
      });
      i.sso_origins = vec!["https://idp.example.com".into()];
      i.sso_forget_pending = true;
      i.rest.insert("from_a_later_2x".into(), json!({ "mode": "new" }));
      true
    });
    assert_eq!(changed, Ok(true));
  }

  let plaintext = format::open(&key, &std::fs::read(&path).unwrap()).unwrap();
  let written: Value = serde_json::from_slice(&plaintext).unwrap();
  assert_eq!(written[0]["saved_sign_in"]["user_auth_cookie"], "cookie-ABCDEF");
  let old: Vec<v161::Identity> = serde_json::from_slice(&plaintext).expect("1.6.1 decodes the vault 2.0 wrote");
  assert_eq!(old.len(), names.len());
  for (old, written) in old.iter().zip(written.as_array().unwrap()) {
    assert_1_6_1_fields_equal(old, written, 30);
  }
}

/// 2.1.0 let an identity choose the engine. Only native is still asked for, with a proxy or without one.
#[test]
fn of_the_engines_2_1_0_stored_only_native_is_asked_for_and_all_survive_a_save() {
  const PROXY: &str = "http://proxy.example.com:3128";
  let engines = [
    ("openconnect", Value::Null),
    ("native", json!("native")),
    ("later", Value::Null),
  ];
  let engine = |index: usize| &engines[index % engines.len()];
  let has_proxy = |index: usize| index % 2 == 1;
  let dir = tempfile::tempdir().unwrap();
  let path = copy("identities.enc", dir.path());
  let key = key_of(&path);
  let mut stored = plaintext(&path, &key);
  for (index, identity) in stored.as_array_mut().unwrap().iter_mut().enumerate() {
    identity["tunnel_engine"] = json!(engine(index).0);
    if has_proxy(index) {
      identity["proxy"] = json!(PROXY);
    }
  }
  let salt = format::salt_of(&std::fs::read(&path).unwrap()).unwrap();
  let text = serde_json::to_vec(&stored).unwrap();
  std::fs::write(&path, format::seal(&key, &salt, &text)).unwrap();

  let mut vault = Vault::load(path.clone());
  vault.unlock_with_key(key.clone()).unwrap();
  let identities = vault.identities().unwrap().to_vec();
  assert!(identities.len() >= 2 * engines.len());
  for (index, identity) in identities.iter().enumerate() {
    let proxy = identity.proxy_options().unwrap().map(|proxy| proxy.url);
    assert_eq!(proxy.as_deref(), has_proxy(index).then_some(PROXY));
    let tunnel = serde_json::to_value(identity.tunnel_options()).unwrap();
    assert_eq!(tunnel["engine"], engine(index).1, "{}", identity.name);

    let mut changed = identity.clone();
    changed.mtu = 1300;
    vault.save_identity(Some(&identity.name), changed).unwrap();
    stored[index]["mtu"] = json!(1300);
  }
  assert_eq!(plaintext(&path, &key), stored);
}

#[test]
fn a_downgraded_1_6_1_reads_the_config_2_0_writes() {
  let dir = tempfile::tempdir().unwrap();
  let path = copy("config-legacy.json", dir.path());
  let mut store = ConfigStore::load(path.clone());
  store
    .update(|c| {
      c.locale = Some("fy".into());
      c.selected_identity = Some("Work".into());
      c.sso_graphics = SsoGraphics::ForceShm;
      c.tray_icon = "ring".into();
      c.conn_migrated_to_identity = true;
      c.rest.insert("from_a_later_2x".into(), json!([1, 2]));
    })
    .unwrap();

  let text = std::fs::read_to_string(&path).unwrap();
  let written: Value = serde_json::from_str(&text).unwrap();
  assert_eq!(written["sso_graphics"], "forceShm");
  let old: v161::Config = serde_json::from_str(&text).expect("1.6.1 decodes the config 2.0 wrote");
  assert_eq!(
    (old.tray_icon.as_str(), old.mtu, old.os.as_str()),
    ("ring", 1300, "Linux")
  );
  assert_1_6_1_fields_equal(&old, &written, 27);
}
