//! A saved identity as the vault stores it (design 6.3), and what the UI reads from it.
//!
//! Every 1.6.1 field keeps its name and JSON type; fields added in 2.0 default and are skipped while
//! default; unknown fields are carried in `rest`, so 1.6.1 and later 2.x versions read what 2.0 writes.

use gp_sso::proxy::{self, ProxyError, ProxyKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::pkcs11;
use crate::protocol::{
  self, ClientOs, ClientProfile, IpPreference, ProxyOptions, Secret, TunnelEngine, TunnelOptions, TunnelRekey,
};
use crate::session::snapshot::{IdentitySummary, SmartCardRef};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
  pub name: String,
  pub portal: String,
  /// -1 auto-detect, 0 smart card, 1 certificate file, 2 SAML, 3 username and password; see [`AuthMethod`].
  pub auth_method: i32,
  pub as_gateway: bool,
  pub module_path: String,
  pub username: String,
  pub password: Secret,
  pub pin: Secret,
  pub cert_id: String,
  pub cert_manufacturer: String,
  pub ask_cert: bool,
  pub ask_pin: bool,
  pub cert_file: String,
  pub key_file: String,
  pub key_password: Secret,
  pub dns_domains: Vec<String>,
  /// `"webview"` or `"browser"`.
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

  #[serde(skip_serializing_if = "is_false")]
  pub hip: bool,
  #[serde(skip_serializing_if = "is_false")]
  pub auto_extend_session: bool,
  /// `"ask"`, `"auto"` or `"fixed"`; see [`Identity::gateway_mode`].
  #[serde(skip_serializing_if = "is_default_gateway_mode")]
  pub gateway_mode: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub gateway_fixed: Option<StoredGateway>,
  /// `"auto"`, `"ipv4"` or `"ipv6"`; see [`Identity::gateway_ip`].
  #[serde(skip_serializing_if = "is_default_gateway_ip")]
  pub gateway_ip: String,
  /// `"default"`, `"native"` or `"openconnect"`; see [`Identity::tunnel_engine`].
  #[serde(skip_serializing_if = "is_default_choice")]
  pub tunnel_engine: String,
  /// `"default"`, `"gateway"`, `"lifetime"`, `"minutes"` or `"off"`; see [`Identity::rekey_policy`].
  #[serde(skip_serializing_if = "is_default_choice")]
  pub rekey_policy: String,
  /// Used by `"minutes"` only.
  #[serde(skip_serializing_if = "is_default_rekey_minutes")]
  pub rekey_minutes: u32,
  /// `http://host:port` or `socks5://host:port`; empty for none. See [`Identity::proxy_options`]. Kept as a
  /// secret with its login: an address edited by hand can have one in it.
  #[serde(skip_serializing_if = "is_unset")]
  pub proxy: Secret,
  #[serde(skip_serializing_if = "is_unset")]
  pub proxy_username: Secret,
  #[serde(skip_serializing_if = "is_unset")]
  pub proxy_password: Secret,
  #[serde(skip_serializing_if = "is_false")]
  pub remember_sign_in: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub saved_sign_in: Option<StoredSignIn>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub last_cert: Option<LastCert>,
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub sso_origins: Vec<String>,
  #[serde(skip_serializing_if = "is_false")]
  pub sso_forget_pending: bool,

  #[serde(flatten)]
  pub rest: Unknown,
}

/// Fields of a later version, written back unchanged. `Debug` shows only their names: one of them
/// could be a secret.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Unknown(pub Map<String, Value>);

impl std::fmt::Debug for Unknown {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_list().entries(self.0.keys()).finish()
  }
}

impl std::ops::Deref for Unknown {
  type Target = Map<String, Value>;

  fn deref(&self) -> &Self::Target {
    &self.0
  }
}

impl std::ops::DerefMut for Unknown {
  fn deref_mut(&mut self) -> &mut Self::Target {
    &mut self.0
  }
}

const GATEWAY_MODE_ASK: &str = "ask";
const GATEWAY_IP_AUTO: &str = "auto";
const DEFAULT_CHOICE: &str = "default";
const DEFAULT_REKEY_MINUTES: u32 = 60;
pub const AUTH_VIEW_BROWSER: &str = "browser";
pub const MAX_SSO_ORIGINS: usize = 32;

impl Default for Identity {
  fn default() -> Self {
    Self {
      name: String::new(),
      portal: String::new(),
      auth_method: 0,
      as_gateway: false,
      module_path: String::new(),
      username: String::new(),
      password: Secret::default(),
      pin: Secret::default(),
      cert_id: String::new(),
      cert_manufacturer: String::new(),
      ask_cert: false,
      ask_pin: false,
      cert_file: String::new(),
      key_file: String::new(),
      key_password: Secret::default(),
      dns_domains: Vec::new(),
      auth_view: String::new(),
      os: String::new(),
      os_version: String::new(),
      user_agent: String::new(),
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
      hip: false,
      auto_extend_session: false,
      gateway_mode: GATEWAY_MODE_ASK.to_owned(),
      gateway_fixed: None,
      gateway_ip: GATEWAY_IP_AUTO.to_owned(),
      tunnel_engine: DEFAULT_CHOICE.to_owned(),
      rekey_policy: DEFAULT_CHOICE.to_owned(),
      rekey_minutes: DEFAULT_REKEY_MINUTES,
      proxy: Secret::default(),
      proxy_username: Secret::default(),
      proxy_password: Secret::default(),
      remember_sign_in: false,
      saved_sign_in: None,
      last_cert: None,
      sso_origins: Vec::new(),
      sso_forget_pending: false,
      rest: Unknown::default(),
    }
  }
}

fn is_false(value: &bool) -> bool {
  !*value
}

fn is_unset(value: &Secret) -> bool {
  value.expose().is_empty()
}

fn is_default_gateway_mode(value: &str) -> bool {
  value == GATEWAY_MODE_ASK
}

fn is_default_gateway_ip(value: &str) -> bool {
  value == GATEWAY_IP_AUTO
}

fn is_default_choice(value: &str) -> bool {
  value == DEFAULT_CHOICE
}

fn is_default_rekey_minutes(value: &u32) -> bool {
  *value == DEFAULT_REKEY_MINUTES
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredGateway {
  pub name: String,
  pub address: String,
}

impl From<protocol::Gateway> for StoredGateway {
  fn from(g: protocol::Gateway) -> Self {
    Self {
      name: g.name,
      address: g.address,
    }
  }
}

impl From<StoredGateway> for protocol::Gateway {
  fn from(g: StoredGateway) -> Self {
    Self {
      name: g.name,
      address: g.address,
    }
  }
}

/// The portal cookies of a remembered sign-in (design 3.3, 6.3 rule 7).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredSignIn {
  pub server: String,
  pub username: String,
  pub host_id: String,
  pub last_gateway: StoredGateway,
  pub user_auth_cookie: Secret,
  pub prelogon_user_auth_cookie: Option<Secret>,
  /// Unix seconds.
  pub saved_at: u64,
}

impl StoredSignIn {
  pub fn from_wire(sign_in: protocol::SavedSignIn, saved_at: u64) -> Self {
    Self {
      server: sign_in.server,
      username: sign_in.username,
      host_id: sign_in.host_id,
      last_gateway: sign_in.last_gateway.into(),
      user_auth_cookie: sign_in.user_auth_cookie,
      prelogon_user_auth_cookie: sign_in.prelogon_user_auth_cookie,
      saved_at,
    }
  }

  pub fn to_wire(&self) -> protocol::SavedSignIn {
    protocol::SavedSignIn {
      server: self.server.clone(),
      username: self.username.clone(),
      host_id: self.host_id.clone(),
      last_gateway: self.last_gateway.clone().into(),
      user_auth_cookie: self.user_auth_cookie.clone(),
      prelogon_user_auth_cookie: self.prelogon_user_auth_cookie.clone(),
    }
  }
}

/// The certificate picked at the last PIN prompt of an `ask_cert` identity (G5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastCert {
  pub id: String,
  pub manufacturer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuthMethod {
  Auto,
  SmartCard,
  CertFile,
  Saml,
  Password,
}

impl AuthMethod {
  /// The stored integer; anything 1.6.1 never wrote reads as auto-detect.
  pub fn from_code(code: i32) -> Self {
    match code {
      0 => Self::SmartCard,
      1 => Self::CertFile,
      2 => Self::Saml,
      3 => Self::Password,
      _ => Self::Auto,
    }
  }

  pub fn code(self) -> i32 {
    match self {
      Self::Auto => -1,
      Self::SmartCard => 0,
      Self::CertFile => 1,
      Self::Saml => 2,
      Self::Password => 3,
    }
  }
}

/// The stored gateway mode; an unknown value from a later version reads as `Ask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GatewayModeSetting {
  Ask,
  Auto,
  Fixed,
}

impl GatewayModeSetting {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Ask => GATEWAY_MODE_ASK,
      Self::Auto => "auto",
      Self::Fixed => "fixed",
    }
  }
}

/// The stored tunnel engine; an unknown value from a later version reads as `Default`, which leaves the
/// choice to the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EngineSetting {
  Default,
  Native,
  Openconnect,
}

impl EngineSetting {
  pub const ALL: [Self; 3] = [Self::Default, Self::Native, Self::Openconnect];

  pub fn as_str(self) -> &'static str {
    match self {
      Self::Default => DEFAULT_CHOICE,
      Self::Native => "native",
      Self::Openconnect => "openconnect",
    }
  }
}

/// The stored rekey policy of the native engine; an unknown value from a later version reads as
/// `Default`, which leaves the choice to the backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RekeySetting {
  Default,
  /// At the interval the gateway gives.
  Gateway,
  Lifetime,
  /// Every [`Identity::rekey_minutes`].
  Minutes,
  Off,
}

impl RekeySetting {
  pub const ALL: [Self; 5] = [Self::Default, Self::Gateway, Self::Lifetime, Self::Minutes, Self::Off];

  pub fn as_str(self) -> &'static str {
    match self {
      Self::Default => DEFAULT_CHOICE,
      Self::Gateway => "gateway",
      Self::Lifetime => "lifetime",
      Self::Minutes => "minutes",
      Self::Off => "off",
    }
  }
}

/// The editor's numeric fields and their accepted values (G10). 0 means "default", except for the
/// rekey minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumericField {
  Mtu,
  ReconnectTimeout,
  ForceDpd,
  RekeyMinutes,
}

impl NumericField {
  pub const ALL: [Self; 4] = [Self::Mtu, Self::ReconnectTimeout, Self::ForceDpd, Self::RekeyMinutes];

  /// The accepted range; the MTU also accepts 0.
  pub fn range(self) -> (u32, u32) {
    match self {
      Self::Mtu => (576, 9000),
      Self::ReconnectTimeout => (0, 86_400),
      Self::ForceDpd => (0, 3600),
      Self::RekeyMinutes => (1, 1440),
    }
  }

  pub fn accepts(self, value: u32) -> bool {
    let (min, max) = self.range();
    (value == 0 && self == Self::Mtu) || (min..=max).contains(&value)
  }

  pub fn value(self, identity: &Identity) -> u32 {
    match self {
      Self::Mtu => identity.mtu,
      Self::ReconnectTimeout => identity.reconnect_timeout,
      Self::ForceDpd => identity.force_dpd,
      Self::RekeyMinutes => identity.rekey_minutes,
    }
  }
}

impl Identity {
  pub fn auth_method(&self) -> AuthMethod {
    AuthMethod::from_code(self.auth_method)
  }

  pub fn set_auth_method(&mut self, method: AuthMethod) {
    self.auth_method = method.code();
  }

  pub fn gateway_mode(&self) -> GatewayModeSetting {
    match self.gateway_mode.as_str() {
      "auto" => GatewayModeSetting::Auto,
      "fixed" if self.gateway_fixed.is_some() => GatewayModeSetting::Fixed,
      _ => GatewayModeSetting::Ask,
    }
  }

  pub fn set_gateway_mode(&mut self, mode: GatewayModeSetting) {
    self.gateway_mode = mode.as_str().to_owned();
  }

  pub fn gateway_ip(&self) -> IpPreference {
    match self.gateway_ip.as_str() {
      "ipv4" => IpPreference::Ipv4,
      "ipv6" => IpPreference::Ipv6,
      _ => IpPreference::Auto,
    }
  }

  pub fn set_gateway_ip(&mut self, preference: IpPreference) {
    self.gateway_ip = match preference {
      IpPreference::Auto => GATEWAY_IP_AUTO,
      IpPreference::Ipv4 => "ipv4",
      IpPreference::Ipv6 => "ipv6",
    }
    .to_owned();
  }

  /// The engine to ask for. Windows has no openconnect, so an identity that names it gets the default there.
  pub fn tunnel_engine(&self) -> EngineSetting {
    let known = EngineSetting::ALL
      .into_iter()
      .filter(|e| !cfg!(windows) || *e != EngineSetting::Openconnect)
      .find(|e| e.as_str() == self.tunnel_engine);
    known.unwrap_or(EngineSetting::Default)
  }

  pub fn rekey_policy(&self) -> RekeySetting {
    let known = RekeySetting::ALL.into_iter().find(|r| r.as_str() == self.rekey_policy);
    known.unwrap_or(RekeySetting::Default)
  }

  /// Whether [`Identity::rekey_minutes`] counts: openconnect ignores the policy.
  pub fn uses_rekey_minutes(&self) -> bool {
    self.rekey_policy() == RekeySetting::Minutes && self.tunnel_engine() != EngineSetting::Openconnect
  }

  pub fn browser_sign_in(&self) -> bool {
    self.auth_view == AUTH_VIEW_BROWSER
  }

  /// The script that sets up the network. Empty on Windows, where the service does that itself.
  pub fn script(&self) -> &str {
    if cfg!(windows) { "" } else { &self.vpnc_script }
  }

  /// The stored smart-card certificate as a PKCS#11 URI without PIN or module, on Windows its container.
  pub fn cert_uri(&self) -> Option<String> {
    (!self.cert_id.is_empty()).then(|| pkcs11::cert_uri(&self.cert_manufacturer, &self.cert_id))
  }

  /// Removes the remembered PIN when it is `refused`, so that the user is asked. Says whether it was.
  #[cfg(windows)]
  pub(crate) fn forget_pin(&mut self, refused: &Secret) -> bool {
    let ours = !refused.expose().is_empty() && self.pin == *refused;
    if ours {
      self.pin = Secret::default();
      self.ask_pin = true;
    }
    ours
  }

  /// The numeric fields in use whose stored value is outside its range (G10); they are still sent
  /// unchanged.
  pub fn numeric_errors(&self) -> Vec<NumericField> {
    NumericField::ALL
      .into_iter()
      .filter(|field| *field != NumericField::RekeyMinutes || self.uses_rekey_minutes())
      .filter(|field| !field.accepts(field.value(self)))
      .collect()
  }

  pub fn summary(&self, allowed_vpnc_scripts: Option<&[String]>) -> IdentitySummary {
    let method = self.auth_method();
    let tunnel = self.tunnel_options();
    let script = self.script();
    IdentitySummary {
      name: self.name.clone(),
      portal: self.portal.clone(),
      auth_method: method,
      as_gateway: self.as_gateway,
      username: self.username.clone(),
      cert_file_name: (!self.cert_file.is_empty()).then(|| {
        std::path::Path::new(&self.cert_file)
          .file_name()
          .map_or_else(|| self.cert_file.clone(), |n| n.to_string_lossy().into_owned())
      }),
      smart_card: (method == AuthMethod::SmartCard && !self.cert_id.is_empty()).then(|| SmartCardRef {
        module_path: self.module_path.clone(),
        cert_id: self.cert_id.clone(),
        cert_manufacturer: self.cert_manufacturer.clone(),
      }),
      vpnc_script_rejected: allowed_vpnc_scripts
        .is_some_and(|allowed| !script.is_empty() && !allowed.iter().any(|a| a == script)),
      tunnel_engine: tunnel.engine,
      tunnel_rekey: tunnel.rekey,
      proxy: self.proxy_kind(),
    }
  }

  pub fn has_proxy(&self) -> bool {
    !self.proxy.expose().trim().is_empty()
  }

  /// Whether the identity has a proxy and asks for openconnect, which cannot use one.
  pub fn engine_refuses_proxy(&self) -> bool {
    self.has_proxy() && self.tunnel_engine() == EngineSetting::Openconnect
  }

  /// Whether the proxy asks for a login that the sign-in window cannot give: WebView2 has none for SOCKS5.
  pub(crate) fn sign_in_window_refuses_proxy(&self) -> bool {
    let login = !self.proxy_username.expose().is_empty();
    cfg!(windows) && login && matches!(self.proxy_kind(), Ok(Some(ProxyKind::Socks5)))
  }

  /// The proxy for the probe, the connect and the sign-in window; `None` for an identity without one. An
  /// attempt whose proxy cannot be used must not go on without it.
  pub fn proxy_options(&self) -> Result<Option<ProxyOptions>, ProxyError> {
    if !self.has_proxy() {
      return Ok(None);
    }
    let (username, password) = (self.proxy_username.expose(), self.proxy_password.expose());
    proxy::options(self.proxy.expose().trim(), username, password).map(Some)
  }

  fn proxy_kind(&self) -> Result<Option<ProxyKind>, ProxyError> {
    match self.proxy_options()? {
      Some(options) => proxy::check(&options).map(|address| Some(address.kind)),
      None => Ok(None),
    }
  }

  /// The tunnel options as stored; out-of-range numbers are sent unchanged (G10).
  pub fn tunnel_options(&self) -> TunnelOptions {
    TunnelOptions {
      mtu: self.mtu,
      reconnect_timeout_secs: self.reconnect_timeout,
      force_dpd_secs: self.force_dpd,
      disable_ipv6: self.disable_ipv6,
      no_dtls: self.no_dtls,
      no_xmlpost: self.no_xmlpost,
      local_hostname: non_empty(&self.local_hostname),
      vpnc_script: non_empty(self.script()),
      dns_domains: self.dns_domains.clone(),
      hip: self.hip,
      gateway_ip: self.gateway_ip(),
      auto_extend_session: self.auto_extend_session,
      engine: match self.tunnel_engine() {
        EngineSetting::Default => None,
        EngineSetting::Native => Some(TunnelEngine::Native),
        EngineSetting::Openconnect => Some(TunnelEngine::Openconnect),
      },
      rekey: match self.rekey_policy() {
        RekeySetting::Default => None,
        RekeySetting::Gateway => Some(TunnelRekey::Gateway),
        RekeySetting::Lifetime => Some(TunnelRekey::Lifetime),
        RekeySetting::Minutes => Some(TunnelRekey::Seconds(self.rekey_minutes.saturating_mul(60))),
        RekeySetting::Off => Some(TunnelRekey::Off),
      },
    }
  }

  /// The reported client; an empty User-Agent means the default (M14). On Windows the system is always
  /// Windows, also for an identity that was made elsewhere, and a stored version, which can be that of
  /// another system, stays out: the service then reports its own.
  pub fn client_profile(&self) -> ClientProfile {
    ClientProfile {
      os: match self.os.as_str() {
        _ if cfg!(windows) => ClientOs::Windows,
        "Windows" => ClientOs::Windows,
        "Mac" => ClientOs::Mac,
        _ => ClientOs::Linux,
      },
      os_version: non_empty(&self.os_version).filter(|_| !cfg!(windows)),
      user_agent: non_empty(&self.user_agent),
      client_version: non_empty(&self.client_version),
    }
  }

  pub fn gateway_mode_wire(&self) -> protocol::GatewayMode {
    match (self.gateway_mode(), &self.gateway_fixed) {
      (GatewayModeSetting::Auto, _) => protocol::GatewayMode::Auto,
      (GatewayModeSetting::Fixed, Some(gateway)) => protocol::GatewayMode::Fixed {
        address: gateway.address.clone(),
      },
      _ => protocol::GatewayMode::Ask,
    }
  }

  /// Adds the origins of a successful sign-in, keeping the newest [`MAX_SSO_ORIGINS`].
  pub fn record_sso_origins(&mut self, origins: &[String]) {
    for origin in origins {
      self.sso_origins.retain(|o| o != origin);
      self.sso_origins.push(origin.clone());
    }
    let excess = self.sso_origins.len().saturating_sub(MAX_SSO_ORIGINS);
    self.sso_origins.drain(..excess);
  }

  /// Whether both sign in at the same portal as the same user, with the same method and certificate.
  pub(crate) fn signs_in_like(&self, other: &Self) -> bool {
    self.portal == other.portal
      && self.username == other.username
      && self.auth_method == other.auth_method
      && self.cert_id == other.cert_id
      && self.cert_manufacturer == other.cert_manufacturer
      && self.cert_file == other.cert_file
      && self.key_file == other.key_file
  }

  /// Prepares an edited identity for storing over `stored`: the fields core writes come from the
  /// stored copy, and the remembered sign-in and the fixed gateway go when what they belong to changed.
  /// A new identity starts without any of them.
  pub(crate) fn reconcile(&mut self, stored: Option<&Identity>) {
    let old = stored.cloned().unwrap_or_default();
    let same_sign_in = self.signs_in_like(&old);
    self.saved_sign_in = old.saved_sign_in;
    self.last_cert = old.last_cert;
    self.sso_origins = old.sso_origins;
    self.sso_forget_pending = old.sso_forget_pending;
    self.gateway_fixed = old.gateway_fixed;
    self.rest = old.rest;
    if !same_sign_in {
      self.saved_sign_in = None;
    }
    if self.portal != old.portal {
      self.gateway_fixed = None;
    }
    if !self.remember_sign_in {
      self.saved_sign_in = None;
    }
    if self.gateway_mode == GatewayModeSetting::Fixed.as_str() && self.gateway_fixed.is_none() {
      self.set_gateway_mode(GatewayModeSetting::Ask);
    }
  }
}

fn non_empty(value: &str) -> Option<String> {
  let trimmed = value.trim();
  (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
  use super::*;

  fn sample() -> Identity {
    Identity {
      name: "Work".into(),
      portal: "vpn.example.com".into(),
      auth_method: 3,
      username: "alice".into(),
      password: Secret::new("hunter2-pw"),
      pin: Secret::new("S3cr3t-PIN-4711"),
      key_password: Secret::new("hunter2-pw"),
      ..Identity::default()
    }
  }

  #[cfg(windows)]
  #[test]
  fn only_the_refused_pin_is_forgotten() {
    let mut identity = sample();
    assert!(
      !identity.forget_pin(&Secret::new("000000")),
      "the user stored another one since"
    );
    assert_eq!((identity.pin.expose(), identity.ask_pin), ("S3cr3t-PIN-4711", false));
    assert!(identity.forget_pin(&Secret::new("S3cr3t-PIN-4711")));
    assert_eq!((identity.pin.expose(), identity.ask_pin), ("", true));
    assert!(!identity.forget_pin(&Secret::default()), "nothing is stored");
  }

  fn proxied(proxy: &str, username: &str, password: &str) -> Identity {
    Identity {
      proxy: Secret::new(proxy),
      proxy_username: Secret::new(username),
      proxy_password: Secret::new(password),
      ..sample()
    }
  }

  #[test]
  fn a_1_6_1_identity_decodes_with_2_0_defaults_and_writes_no_2_0_field() {
    let json = r#"{"name":"Work","portal":"vpn.example.com","auth_method":2,"as_gateway":false,"module_path":"",
      "username":"","password":"","pin":"","cert_id":"","cert_manufacturer":"","ask_cert":false,"ask_pin":false,
      "cert_file":"","key_file":"","key_password":"","dns_domains":[],"auth_view":"webview","os":"Windows",
      "os_version":"","user_agent":"PAN GlobalProtect","client_version":"","mtu":0,"reconnect_timeout":30,
      "force_dpd":0,"vpnc_script":"","local_hostname":"","disable_ipv6":false,"no_dtls":false,"no_xmlpost":false,
      "ignore_tls_errors":false}"#;
    let identity: Identity = serde_json::from_str(json).unwrap();
    assert_eq!(identity.gateway_mode, "ask");
    assert_eq!(identity.gateway_ip, "auto");
    assert_eq!(identity.tunnel_engine(), EngineSetting::Default);
    assert_eq!(identity.rekey_policy(), RekeySetting::Default);
    assert_eq!(identity.proxy_options(), Ok(None));
    assert!(identity.rest.is_empty());
    let original: Value = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_value(&identity).unwrap(), original);
  }

  #[test]
  fn unknown_fields_and_unknown_mode_values_survive_a_save() {
    let json = r#"{"name":"Work","gateway_mode":"roundRobin","gateway_ip":"ipv9","tunnel_engine":"later",
      "rekey_policy":"onDemand","future":{"a":[1,2]}}"#;
    let mut identity: Identity = serde_json::from_str(json).unwrap();
    identity.mtu = 1300;
    assert_eq!(identity.gateway_mode(), GatewayModeSetting::Ask);
    assert_eq!(identity.gateway_ip(), IpPreference::Auto);
    assert_eq!(identity.tunnel_engine(), EngineSetting::Default);
    assert_eq!(identity.rekey_policy(), RekeySetting::Default);
    assert_eq!(
      (identity.tunnel_options().engine, identity.tunnel_options().rekey),
      (None, None)
    );
    let written = serde_json::to_value(&identity).unwrap();
    assert_eq!(written["gateway_mode"], "roundRobin");
    assert_eq!(written["gateway_ip"], "ipv9");
    assert_eq!(written["tunnel_engine"], "later");
    assert_eq!(written["rekey_policy"], "onDemand");
    assert_eq!(written["future"], serde_json::json!({"a": [1, 2]}));
  }

  #[test]
  fn debug_never_prints_a_secret() {
    let mut identity = proxied(
      "http://proxy-user:proxy-pw@proxy.example.com:3128",
      "proxy-user",
      "proxy-pw",
    );
    identity
      .rest
      .insert("later_secret".into(), Value::String("S3cr3t-PIN-4711".into()));
    identity.saved_sign_in = Some(StoredSignIn {
      user_auth_cookie: Secret::new("cookie-ABCDEF"),
      ..StoredSignIn::default()
    });
    let debug = format!("{identity:?} {:?}", identity.summary(None));
    for canary in [
      "S3cr3t-PIN-4711",
      "hunter2-pw",
      "cookie-ABCDEF",
      "proxy-user",
      "proxy-pw",
    ] {
      assert!(!debug.contains(canary), "{canary} in {debug}");
    }
  }

  #[test]
  fn numeric_ranges_at_their_edges() {
    let cases = [
      (NumericField::Mtu, 0, true),
      (NumericField::Mtu, 575, false),
      (NumericField::Mtu, 576, true),
      (NumericField::Mtu, 9000, true),
      (NumericField::Mtu, 9001, false),
      (NumericField::ReconnectTimeout, 0, true),
      (NumericField::ReconnectTimeout, 86_400, true),
      (NumericField::ReconnectTimeout, 86_401, false),
      (NumericField::ForceDpd, 0, true),
      (NumericField::ForceDpd, 3600, true),
      (NumericField::ForceDpd, 3601, false),
      (NumericField::RekeyMinutes, 0, false),
      (NumericField::RekeyMinutes, 1, true),
      (NumericField::RekeyMinutes, 1440, true),
      (NumericField::RekeyMinutes, 1441, false),
    ];
    for (field, value, ok) in cases {
      assert_eq!(field.accepts(value), ok, "{field:?} {value}");
    }
  }

  #[test]
  fn out_of_range_values_are_flagged_and_still_reach_the_tunnel_options() {
    let identity = Identity {
      mtu: 9216,
      reconnect_timeout: 100_000,
      force_dpd: 7200,
      rekey_policy: "minutes".into(),
      rekey_minutes: 1441,
      ..sample()
    };
    assert_eq!(identity.numeric_errors(), NumericField::ALL);
    let tunnel = identity.tunnel_options();
    assert_eq!(tunnel.rekey, Some(TunnelRekey::Seconds(86_460)));
    assert_eq!(
      (tunnel.mtu, tunnel.reconnect_timeout_secs, tunnel.force_dpd_secs),
      (9216, 100_000, 7200)
    );
  }

  #[test]
  fn the_rekey_minutes_count_only_where_the_policy_uses_them() {
    let mut identity = Identity {
      rekey_minutes: 0,
      ..sample()
    };
    for policy in RekeySetting::ALL {
      for engine in EngineSetting::ALL {
        identity.rekey_policy = policy.as_str().into();
        identity.tunnel_engine = engine.as_str().into();
        let counts = policy == RekeySetting::Minutes && (cfg!(windows) || engine != EngineSetting::Openconnect);
        assert_eq!(identity.uses_rekey_minutes(), counts, "{policy:?} {engine:?}");
        let errors: &[NumericField] = if counts { &[NumericField::RekeyMinutes] } else { &[] };
        assert_eq!(identity.numeric_errors(), errors, "{policy:?} {engine:?}");
      }
    }
  }

  #[test]
  fn the_engine_and_the_rekey_policy_round_trip_and_reach_the_wire() {
    let engines = [
      (EngineSetting::Default, None),
      (EngineSetting::Native, Some("native")),
      (EngineSetting::Openconnect, Some("openconnect")),
    ];
    for (setting, wire) in engines {
      let mut identity = sample();
      identity.tunnel_engine = setting.as_str().into();
      let written = serde_json::to_value(&identity).unwrap();
      assert_eq!(
        written.get("tunnel_engine").and_then(Value::as_str),
        wire,
        "{setting:?}"
      );
      let read: Identity = serde_json::from_value(written).unwrap();
      assert_eq!(read, identity);
      let (setting, wire) = match setting {
        EngineSetting::Openconnect if cfg!(windows) => (EngineSetting::Default, None),
        _ => (setting, wire),
      };
      assert_eq!(read.tunnel_engine(), setting);
      let tunnel = serde_json::to_value(read.tunnel_options()).unwrap();
      assert_eq!(tunnel["engine"], serde_json::json!(wire));
      assert_eq!(tunnel["rekey"], Value::Null);
    }
    let policies = [
      (RekeySetting::Default, None, Value::Null),
      (RekeySetting::Gateway, Some("gateway"), serde_json::json!("gateway")),
      (RekeySetting::Lifetime, Some("lifetime"), serde_json::json!("lifetime")),
      (
        RekeySetting::Minutes,
        Some("minutes"),
        serde_json::json!({"seconds": 5400}),
      ),
      (RekeySetting::Off, Some("off"), serde_json::json!("off")),
    ];
    for (setting, stored, wire) in policies {
      let mut identity = Identity {
        rekey_minutes: 90,
        ..sample()
      };
      identity.rekey_policy = setting.as_str().into();
      let written = serde_json::to_value(&identity).unwrap();
      assert_eq!(
        written.get("rekey_policy").and_then(Value::as_str),
        stored,
        "{setting:?}"
      );
      assert_eq!(written["rekey_minutes"], 90, "{setting:?}");
      let read: Identity = serde_json::from_value(written).unwrap();
      assert_eq!(read, identity);
      assert_eq!(read.rekey_policy(), setting);
      let tunnel = serde_json::to_value(read.tunnel_options()).unwrap();
      assert_eq!(tunnel["rekey"], wire);
      assert_eq!(tunnel["engine"], Value::Null);
    }
  }

  #[test]
  fn a_proxy_round_trips_and_reaches_the_wire() {
    let identity = proxied(" http://proxy.example.com:3128 ", "alice", "battery-staple");
    let written = serde_json::to_value(&identity).unwrap();
    assert_eq!(written["proxy_username"], "alice");
    assert_eq!(written["proxy_password"], "battery-staple");
    let read: Identity = serde_json::from_value(written).unwrap();
    assert_eq!(read, identity);
    let options = read.proxy_options().unwrap().unwrap();
    assert_eq!(options.url, "http://proxy.example.com:3128");
    assert_eq!(options.username.as_deref(), Some("alice"));
    assert_eq!(options.password, Some(Secret::new("battery-staple")));
    assert_eq!(read.summary(None).proxy, Ok(Some(ProxyKind::Http)));

    let open = proxied("socks5://[::1]:1080", "", "");
    let written = serde_json::to_value(&open).unwrap();
    assert!(written.get("proxy_username").is_none() && written.get("proxy_password").is_none());
    let options = open.proxy_options().unwrap().unwrap();
    assert_eq!((options.username, options.password), (None, None));
    assert_eq!(open.summary(None).proxy, Ok(Some(ProxyKind::Socks5)));
  }

  #[test]
  fn only_a_socks5_login_is_refused_for_the_window_of_windows() {
    for (address, username, refuses) in [
      ("socks5://proxy.example.com:1080", "jdoe", true),
      ("socks5://proxy.example.com:1080", "", false),
      ("http://proxy.example.com:3128", "jdoe", false),
      ("", "jdoe", false),
    ] {
      let identity = proxied(address, username, "");
      let refused = identity.sign_in_window_refuses_proxy();
      assert_eq!(refused, refuses && cfg!(windows), "{address:?} {username:?}");
    }
  }

  #[test]
  fn only_openconnect_refuses_a_proxy() {
    for engine in EngineSetting::ALL {
      for (address, has_proxy) in [("http://proxy.example.com:3128", true), ("  ", false)] {
        let mut identity = proxied(address, "", "");
        identity.tunnel_engine = engine.as_str().into();
        let refuses = has_proxy && engine == EngineSetting::Openconnect && !cfg!(windows);
        assert_eq!(identity.engine_refuses_proxy(), refuses, "{engine:?} {address:?}");
      }
    }
  }

  /// A stored proxy that cannot be used is an error, never an identity without a proxy.
  #[test]
  fn a_proxy_that_cannot_be_used_is_an_error() {
    for (identity, error) in [
      (proxied("proxy.example.com:3128", "", ""), ProxyError::Address),
      (
        proxied("http://alice:pw@proxy.example.com:3128", "", ""),
        ProxyError::LoginInAddress,
      ),
      (
        proxied("http://proxy.example.com:3128", "", "battery-staple"),
        ProxyError::NoUsername,
      ),
      (
        proxied("http://proxy.example.com:3128", "a:b", ""),
        ProxyError::Login(ProxyKind::Http),
      ),
    ] {
      assert!(identity.has_proxy());
      assert_eq!(identity.proxy_options(), Err(error));
      assert_eq!(identity.summary(None).proxy, Err(error));
    }
    for empty in ["", "  "] {
      let identity = proxied(empty, "alice", "battery-staple");
      assert!(!identity.has_proxy());
      assert_eq!(identity.proxy_options(), Ok(None));
    }
  }

  #[test]
  fn empty_text_fields_mean_default_on_the_wire() {
    let identity = Identity {
      os: "Windows".into(),
      user_agent: "  ".into(),
      ..sample()
    };
    let profile = identity.client_profile();
    assert_eq!(profile.os, ClientOs::Windows);
    assert_eq!(profile.user_agent, None);
    assert_eq!(identity.tunnel_options().vpnc_script, None);
  }

  #[cfg(windows)]
  #[test]
  fn an_identity_of_another_system_reports_windows_and_sends_no_part_of_that_system() {
    for os in ["Linux", "Mac", ""] {
      let identity = Identity {
        os: os.into(),
        os_version: "Fedora 44".into(),
        vpnc_script: "/etc/vpnc/vpnc-script".into(),
        tunnel_engine: "openconnect".into(),
        rekey_policy: "minutes".into(),
        ..proxied("http://proxy.example.com:3128", "", "")
      };
      let profile = identity.client_profile();
      assert_eq!((profile.os, profile.os_version), (ClientOs::Windows, None), "{os:?}");
      let tunnel = identity.tunnel_options();
      assert_eq!((tunnel.vpnc_script, tunnel.engine), (None, None));
      assert_eq!(tunnel.rekey, Some(TunnelRekey::Seconds(3600)));
      assert!(!identity.summary(Some(&[])).vpnc_script_rejected);
      assert!(!identity.engine_refuses_proxy());
    }
  }

  #[test]
  fn summary_reads_chips_and_the_script_flag() {
    let identity = Identity {
      auth_method: 0,
      cert_id: "03".into(),
      cert_manufacturer: "piv_II".into(),
      module_path: "/usr/lib64/opensc-pkcs11.so".into(),
      cert_file: "/home/u/certs/me.pem".into(),
      vpnc_script: "/opt/evil.sh".into(),
      ..sample()
    };
    let summary = identity.summary(Some(&["/etc/vpnc/vpnc-script".to_owned()]));
    assert_eq!(summary.auth_method, AuthMethod::SmartCard);
    assert_eq!(summary.cert_file_name.as_deref(), Some("me.pem"));
    assert_eq!(summary.smart_card.unwrap().cert_id, "03");
    assert_eq!(summary.vpnc_script_rejected, !cfg!(windows));
    assert!(!identity.summary(None).vpnc_script_rejected);
  }

  #[test]
  fn reconcile_keeps_core_fields_and_drops_what_no_longer_matches() {
    let stored = Identity {
      remember_sign_in: true,
      saved_sign_in: Some(StoredSignIn {
        server: "vpn.example.com".into(),
        ..StoredSignIn::default()
      }),
      gateway_mode: "fixed".into(),
      gateway_fixed: Some(StoredGateway {
        name: "EU".into(),
        address: "gw1.example.com".into(),
      }),
      sso_origins: vec!["https://idp.example.com".into()],
      last_cert: Some(LastCert {
        id: "03".into(),
        manufacturer: "piv_II".into(),
      }),
      tunnel_engine: "native".into(),
      rekey_policy: "minutes".into(),
      rekey_minutes: 90,
      ..sample()
    };

    let mut stale_copy = Identity {
      saved_sign_in: None,
      sso_origins: Vec::new(),
      mtu: 1300,
      ..stored.clone()
    };
    stale_copy.reconcile(Some(&stored));
    assert_eq!(stale_copy.saved_sign_in, stored.saved_sign_in);
    assert_eq!(stale_copy.sso_origins, stored.sso_origins);
    assert_eq!(stale_copy.mtu, 1300);

    let mut new_portal = Identity {
      portal: "other.example.com".into(),
      ..stored.clone()
    };
    new_portal.reconcile(Some(&stored));
    assert_eq!(new_portal.saved_sign_in, None);
    assert_eq!(new_portal.gateway_fixed, None);
    assert_eq!(new_portal.gateway_mode(), GatewayModeSetting::Ask);
    assert_eq!(new_portal.last_cert, stored.last_cert);

    let mut switched_off = Identity {
      remember_sign_in: false,
      ..stored.clone()
    };
    switched_off.reconcile(Some(&stored));
    assert_eq!(switched_off.saved_sign_in, None);
    assert_eq!(switched_off.gateway_fixed, stored.gateway_fixed);

    let mut copy = stored.clone();
    copy.name = "Copy".into();
    copy.reconcile(None);
    assert!(copy.saved_sign_in.is_none() && copy.gateway_fixed.is_none() && copy.last_cert.is_none());
    assert!(copy.sso_origins.is_empty());
    assert_eq!(copy.tunnel_options(), stored.tunnel_options());
    assert_eq!(copy.gateway_mode(), GatewayModeSetting::Ask);
  }

  #[test]
  fn sso_origins_are_a_capped_union() {
    let mut identity = sample();
    let first: Vec<String> = (0..30).map(|i| format!("https://idp{i}.example.com")).collect();
    identity.record_sso_origins(&first);
    identity.record_sso_origins(&[
      "https://idp0.example.com".into(),
      "https://new1".into(),
      "https://new2".into(),
    ]);
    identity.record_sso_origins(&["https://new3".into()]);
    assert_eq!(identity.sso_origins.len(), MAX_SSO_ORIGINS);
    assert!(identity.sso_origins.contains(&"https://idp0.example.com".to_owned()));
    assert_eq!(identity.sso_origins.last().unwrap(), "https://new3");
    assert!(!identity.sso_origins.contains(&"https://idp1.example.com".to_owned()));
  }
}
