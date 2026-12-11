//! Frozen copies of the 1.6.1 `Identity` and `Config`, verbatim from `src-tauri/src/vault.rs` lines 22-67
//! and `src-tauri/src/config.rs` lines 9 and 42-122 at `v1.6.1`. Used only by `downgrade.rs`: a downgraded
//! 1.6.1 decodes 2.0's files with exactly these.

use serde::{Deserialize, Serialize};

pub const DEFAULT_MODULE: &str = "/usr/lib64/opensc-pkcs11.so";

/// A saved identity (connection profile). Held in plaintext only while unlocked.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
  pub name: String,
  pub portal: String,
  /// 0 smart card, 1 cert file, 2 SAML, 3 username/password.
  pub auth_method: i32,
  pub as_gateway: bool,
  pub module_path: String,
  pub username: String,
  pub password: String,
  pub pin: String,
  pub cert_id: String,
  pub cert_manufacturer: String,
  /// Smart-card only. When true the certificate is **not** stored on the identity
  /// — the user picks it at connect time from the token. Default false (stored).
  pub ask_cert: bool,
  /// Smart-card only, meaningful only when the cert is stored. When true the PIN is
  /// **not** stored — the user enters it at connect time. Default false (stored).
  pub ask_pin: bool,
  pub cert_file: String,
  pub key_file: String,
  pub key_password: String,
  /// Scoped-DNS opt-in: when non-empty, only these domains resolve through the
  /// VPN's DNS servers (needs a backend that understands protocol v4).
  pub dns_domains: Vec<String>,

  // ---- SSO + per-connection tuning (moved from the global settings window) ----
  /// SSO method: "webview" (embedded) or "browser" (system browser).
  pub auth_view: String,
  pub os: String,
  pub os_version: String,
  pub user_agent: String,
  pub client_version: String,
  pub mtu: u32,
  pub reconnect_timeout: u32,
  pub force_dpd: u32,
  /// Empty string = unset.
  pub vpnc_script: String,
  pub local_hostname: String,
  pub disable_ipv6: bool,
  pub no_dtls: bool,
  pub no_xmlpost: bool,
  pub ignore_tls_errors: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
  pub url: String,
  pub as_gateway: bool,
  pub os: String,
  pub user_agent: String,
  pub module_path: String,
  /// Remembered selection (id is the PKCS#11 hex id, e.g. "03").
  pub last_cert_id: String,
  pub last_cert_manufacturer: String,
  /// 0 = PKCS#11 smart card, 1 = certificate file.
  pub auth_method: i32,
  /// SSO method: "webview" (embedded) or "browser" (system browser).
  pub auth_view: String,
  /// Remembered cert-file paths (key password is never persisted).
  pub cert_file: String,
  pub key_file: String,
  // ---- advanced connection options (settings window) ----
  pub mtu: u32,
  pub reconnect_timeout: u32,
  pub force_dpd: u32,
  pub disable_ipv6: bool,
  pub no_dtls: bool,
  pub no_xmlpost: bool,
  pub ignore_tls_errors: bool,
  pub vpnc_script: String,
  pub local_hostname: String,
  pub os_version: String,
  pub client_version: String,
  // ---- general (startup & tray) ----
  /// Tray icon concept: "shield" or "ring".
  pub tray_icon: String,
  /// Launch the GUI at login (XDG autostart). Defaults on; the entry is created
  /// on first run.
  pub run_at_startup: bool,
  /// Start with the window hidden to the tray (any launch, not just autostart).
  pub start_minimized: bool,
  /// Remember the vault master PIN in the desktop secret store (Secret Service)
  /// and auto-unlock on launch. Off by default.
  pub remember_unlock: bool,
  /// One-time migration marker: once true, the connection/SSO settings above
  /// have been copied onto each stored identity (they are now edited per
  /// identity). The `os`/`user_agent`/`auth_view`/mtu/... fields on `Config`
  /// remain only as the migration source and are no longer read at connect.
  pub conn_migrated_to_identity: bool,
}

impl Default for Config {
  fn default() -> Self {
    Self {
      url: String::new(),
      as_gateway: true,
      os: "Windows".into(),
      user_agent: "PAN GlobalProtect".into(),
      module_path: DEFAULT_MODULE.into(),
      last_cert_id: String::new(),
      last_cert_manufacturer: String::new(),
      auth_method: 0,
      auth_view: "webview".into(),
      cert_file: String::new(),
      key_file: String::new(),
      mtu: 0,
      reconnect_timeout: 0,
      force_dpd: 0,
      disable_ipv6: false,
      no_dtls: false,
      no_xmlpost: false,
      ignore_tls_errors: false,
      vpnc_script: String::new(),
      local_hostname: String::new(),
      os_version: String::new(),
      client_version: String::new(),
      tray_icon: "shield".into(),
      run_at_startup: true,
      start_minimized: false,
      remember_unlock: false,
      conn_migrated_to_identity: false,
    }
  }
}
