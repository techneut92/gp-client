//! The one-time 1.5 migration that 1.6.1 runs after an unlock while `conn_migrated_to_identity` is
//! false: the connection settings that were global in `config.json` go onto every identity
//! (`seed_all_connection_from_config` in 1.6.1). In 2.0 those fields live in `Config::rest`.

use serde::Deserialize;

use super::Config;
use crate::identity::Identity;

/// The 1.6.1 `Config` fields the migration copies, with the 1.6.1 defaults for absent keys.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LegacyConnection {
  pub auth_view: String,
  pub os: String,
  pub os_version: String,
  pub user_agent: String,
  pub client_version: String,
  pub mtu: u32,
  pub reconnect_timeout: u32,
  pub force_dpd: u32,
  pub vpnc_script: String,
  pub local_hostname: String,
  pub disable_ipv6: bool,
  pub no_dtls: bool,
  pub no_xmlpost: bool,
  pub ignore_tls_errors: bool,
}

impl Default for LegacyConnection {
  fn default() -> Self {
    Self {
      auth_view: "webview".into(),
      os: "Windows".into(),
      os_version: String::new(),
      user_agent: "PAN GlobalProtect".into(),
      client_version: String::new(),
      mtu: 0,
      reconnect_timeout: 0,
      force_dpd: 0,
      vpnc_script: String::new(),
      local_hostname: String::new(),
      disable_ipv6: false,
      no_dtls: false,
      no_xmlpost: false,
      ignore_tls_errors: false,
    }
  }
}

impl LegacyConnection {
  /// A value 1.6.1 could not have parsed made it load the whole config as defaults; so do we.
  pub fn from_config(config: &Config) -> Self {
    serde_json::from_value(serde_json::Value::Object(config.rest.clone())).unwrap_or_default()
  }

  pub fn seed(&self, identity: &mut Identity) {
    identity.auth_view = self.auth_view.clone();
    identity.os = self.os.clone();
    identity.os_version = self.os_version.clone();
    identity.user_agent = self.user_agent.clone();
    identity.client_version = self.client_version.clone();
    identity.mtu = self.mtu;
    identity.reconnect_timeout = self.reconnect_timeout;
    identity.force_dpd = self.force_dpd;
    identity.vpnc_script = self.vpnc_script.clone();
    identity.local_hostname = self.local_hostname.clone();
    identity.disable_ipv6 = self.disable_ipv6;
    identity.no_dtls = self.no_dtls;
    identity.no_xmlpost = self.no_xmlpost;
    identity.ignore_tls_errors = self.ignore_tls_errors;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn absent_keys_take_the_1_6_1_defaults_and_a_bad_value_means_all_defaults() {
    let config: Config = serde_json::from_str(r#"{"os":"Linux","mtu":1300}"#).unwrap();
    let legacy = LegacyConnection::from_config(&config);
    assert_eq!(legacy.os, "Linux");
    assert_eq!(legacy.mtu, 1300);
    assert_eq!(legacy.user_agent, "PAN GlobalProtect");
    assert_eq!(legacy.auth_view, "webview");

    let broken: Config = serde_json::from_str(r#"{"os":"Linux","mtu":"big"}"#).unwrap();
    assert_eq!(LegacyConnection::from_config(&broken), LegacyConnection::default());
  }
}
