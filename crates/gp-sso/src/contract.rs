//! What the GUI sends the sign-in helper on stdin and what the helper answers on stdout.

use std::fmt;
use std::path::PathBuf;

use gp_protocol::{Failure, ProxyOptions, SamlMethod, Secret};
use serde::{Deserialize, Serialize};

pub const CONTRACT_VERSION: u32 = 1;

/// The longest request line the helper accepts, without its newline.
pub const MAX_REQUEST_LEN: usize = 1024 * 1024;

/// The most helper stdout the GUI reads.
pub const MAX_RESULT_LEN: usize = 256 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SsoRequest {
  pub v: u32,
  /// The https origin of the portal or gateway.
  pub server: String,
  pub gateway: bool,
  pub saml_method: SamlMethod,
  /// `Redirect`: an https URL; `Post`: the HTML form page.
  pub saml_request: String,
  pub user_agent: UserAgent,
  pub ignore_tls_errors: bool,
  /// Website data removed before the first load.
  pub forget_origins: Vec<String>,
  /// 1, or 2 on a relaunch.
  pub attempt: u8,
  pub data_dir: PathBuf,
  pub cache_dir: PathBuf,
  /// Host CA bundles for the Flatpak re-verification; empty natively.
  pub ca_files: Vec<PathBuf>,
  pub lang: String,
  pub strings: SsoStrings,
  /// The session cookies an earlier sign-in returned.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub session_cookies: Vec<SessionCookie>,
  /// The proxy every load goes through. A helper that does not know the field refuses the request, as it does every
  /// unknown field, so it never loads past the proxy.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub proxy: Option<ProxyOptions>,
}

/// A cookie without an expiry date. The cookie file does not keep these, so the GUI holds them in memory for the next
/// sign-in: an identity provider then recognises the user for as long as the GUI runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionCookie {
  pub name: String,
  pub value: Secret,
  /// With a leading dot when the cookie is valid for subdomains too.
  pub domain: String,
  pub path: String,
  pub secure: bool,
  pub http_only: bool,
  pub same_site: SameSite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SameSite {
  None,
  Lax,
  Strict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UserAgent {
  pub prefix: String,
  pub projected_default: Option<String>,
}

/// One field per visible helper text, filled by the GUI from its catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SsoStrings {
  pub window_title: String,
  pub address_loading: String,
  pub status_loading: String,
  pub status_restarting: String,
  pub status_failed: String,
  pub status_rejected: String,
  pub status_tls_handshake: String,
  pub status_tls_identity: String,
  pub status_cert_bypassed: String,
  pub tls_reason_expired: String,
  pub tls_reason_not_yet_valid: String,
  pub tls_reason_untrusted: String,
  pub tls_reason_hostname: String,
  pub tls_reason_invalid: String,
  pub tls_reason_handshake: String,
  pub try_again: String,
  pub cancel: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SsoResult {
  Success {
    data: SsoData,
    origins: Vec<String>,
    /// Every session cookie the window holds, for the next sign-in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    session_cookies: Vec<SessionCookie>,
  },
  Cancelled,
  /// `saml-auth-status` was not 1 and the user chose Cancel.
  Rejected {
    status: String,
    origins: Vec<String>,
  },
  Failed {
    failure: Failure,
  },
  /// The next launch needs a fresh SAML request.
  Retry {
    reason: RetryReason,
    origins: Vec<String>,
  },
}

impl SsoResult {
  pub const fn exit_code(&self) -> i32 {
    match self {
      Self::Success { .. } => 0,
      Self::Cancelled => 1,
      Self::Rejected { .. } => 2,
      Self::Failed { .. } => 3,
      Self::Retry { .. } => 4,
    }
  }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SsoData {
  pub username: String,
  pub prelogin_cookie: Option<Secret>,
  pub portal_userauthcookie: Option<Secret>,
  /// The CAS form's credential.
  pub token: Option<Secret>,
  pub source: CompletionSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompletionSource {
  Callback,
  Headers,
  Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetryReason {
  TemporarilyUnavailable,
  LoadFailed,
  UserRequested,
}

impl fmt::Debug for SsoRequest {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("SsoRequest")
      .field("v", &self.v)
      .field("server", &self.server)
      .field("gateway", &self.gateway)
      .field("saml_method", &self.saml_method)
      .field("saml_request_len", &self.saml_request.len())
      .field("user_agent", &self.user_agent)
      .field("ignore_tls_errors", &self.ignore_tls_errors)
      .field("forget_origins", &self.forget_origins)
      .field("attempt", &self.attempt)
      .field("data_dir", &self.data_dir)
      .field("cache_dir", &self.cache_dir)
      .field("ca_files", &self.ca_files)
      .field("lang", &self.lang)
      .field("strings", &self.strings)
      .field("session_cookies", &self.session_cookies.len())
      .field("proxy", &self.proxy.is_some())
      .finish()
  }
}

impl fmt::Debug for SsoData {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("SsoData")
      .field("username_len", &self.username.len())
      .field("prelogin_cookie", &self.prelogin_cookie)
      .field("portal_userauthcookie", &self.portal_userauthcookie)
      .field("token", &self.token)
      .field("source", &self.source)
      .finish()
  }
}
