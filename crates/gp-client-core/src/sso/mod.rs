//! Sign-in for portals and gateways (design 2): the helper request, the browser flow, render recovery and
//! [`finish`], the one mapping of a sign-in result to the attempt's next step.

pub(crate) mod browser;
pub(crate) mod helper;

use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

pub use gp_sso::contract::SsoStrings;
use gp_sso::contract::{CONTRACT_VERSION, RetryReason, SsoData, SsoRequest, SsoResult, UserAgent};

use crate::config::SsoGraphics;
use crate::identity::Identity;
use crate::protocol::{AuthCredential, ClientOs, DisconnectReason, Failure, FailureKind, SamlMethod};

#[derive(Clone)]
pub(crate) struct Texts {
  pub lang: String,
  pub strings: SsoStrings,
}

static TEXTS: RwLock<Option<Texts>> = RwLock::new(None);

/// The helper's language (`en`, `nl` or `fy`) and visible texts, filled by the app from its catalog at
/// start and again on every language change. A sign-in that starts before this fails with `internal`.
pub fn set_strings(lang: impl Into<String>, strings: SsoStrings) {
  *TEXTS.write().unwrap_or_else(PoisonError::into_inner) = Some(Texts {
    lang: lang.into(),
    strings,
  });
}

/// The language `set_strings` last set, `None` before the app set the texts.
pub fn strings_language() -> Option<String> {
  texts().map(|texts| texts.lang)
}

pub(crate) fn texts() -> Option<Texts> {
  TEXTS.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// A SAML prompt from `Probe` or `PromptDetails`.
#[derive(Clone)]
pub(crate) struct Prompt {
  pub saml_request: String,
  pub saml_method: SamlMethod,
  pub supports_browser: bool,
}

/// One sign-in across its launches (design 2.5).
#[derive(Debug, Clone, Default)]
pub(crate) struct Tries {
  /// The next launch is a relaunch (`attempt = 2`).
  pub relaunched: bool,
  /// The one automatic retry is used.
  pub auto_retried: bool,
  /// The render recovery in effect, at most once per sign-in.
  pub recovery: Option<SsoGraphics>,
  /// Origins the next launch forgets, from a user-requested retry.
  pub forget: Vec<String>,
  /// `sso_browser_unsupported` was shown.
  pub browser_unsupported_shown: bool,
}

impl Tries {
  pub(crate) fn attempt(&self) -> u8 {
    if self.relaunched { 2 } else { 1 }
  }
}

/// What a sign-in result means for the attempt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
  Continue {
    credential: AuthCredential,
    origins: Vec<String>,
  },
  /// A fresh SAML request and a relaunch.
  Relaunch { reason: RetryReason, origins: Vec<String> },
  /// The attempt ends; the origins are recorded first.
  End {
    reason: DisconnectReason,
    origins: Vec<String>,
  },
}

/// The only place a sign-in result becomes the attempt's next step (design 2.8 step 7).
pub(crate) fn finish(result: SsoResult) -> Next {
  match result {
    SsoResult::Success { data, origins } => Next::Continue {
      credential: credential(data),
      origins,
    },
    SsoResult::Cancelled => Next::End {
      reason: DisconnectReason::User,
      origins: Vec::new(),
    },
    SsoResult::Retry { reason, origins } => Next::Relaunch { reason, origins },
    SsoResult::Failed { failure } => Next::End {
      reason: DisconnectReason::Failed { failure },
      origins: Vec::new(),
    },
    SsoResult::Rejected { status, origins } => Next::End {
      reason: failed(
        FailureKind::SamlRejected { status },
        "the identity provider rejected the sign-in",
      ),
      origins,
    },
  }
}

fn credential(data: SsoData) -> AuthCredential {
  AuthCredential::Saml {
    username: data.username,
    prelogin_cookie: data.prelogin_cookie,
    portal_userauthcookie: data.portal_userauthcookie,
    token: data.token,
  }
}

pub(crate) fn failure(kind: FailureKind, detail: &str) -> Failure {
  Failure {
    kind,
    detail: detail.to_owned(),
    server: None,
  }
}

pub(crate) fn failed(kind: FailureKind, detail: &str) -> DisconnectReason {
  DisconnectReason::Failed {
    failure: failure(kind, detail),
  }
}

const WAYLAND_ERROR: &str = "Error 71 (Protocol error) dispatching to Wayland display";
const GBM_FAILURE: &str = "Failed to create GBM buffer";

/// A helper stderr line that says the window cannot render: WebKit's web process failed to create a GBM
/// buffer, which leaves the window blank while the helper runs on (design 2.5).
pub(crate) fn render_failed(line: &str) -> bool {
  line.contains(GBM_FAILURE)
}

/// The compatibility graphics a launch asks for (design 2.5): it ended without a result (`None`), as
/// `cancelled` or as `failed{signInCrashed}`, and its stderr holds a render failure. The Wayland error
/// wins over a GBM failure.
pub(crate) fn recovery(result: Option<&SsoResult>, stderr: &[String]) -> Option<SsoGraphics> {
  let broken = match result {
    None | Some(SsoResult::Cancelled) => true,
    Some(SsoResult::Failed { failure }) => matches!(failure.kind, FailureKind::SignInCrashed),
    Some(_) => false,
  };
  if !broken {
    None
  } else if stderr.iter().any(|line| line.contains(WAYLAND_ERROR)) {
    Some(SsoGraphics::DmabufOff)
  } else if stderr.iter().any(|line| render_failed(line)) {
    Some(SsoGraphics::ForceShm)
  } else {
    None
  }
}

const GP_USER_AGENT: &str = "PAN GlobalProtect";
const WINDOWS_DEFAULT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                               Chrome/144.0.0.0 Safari/537.36 Edg/144.0.0.0";
const MAC_DEFAULT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

/// `prefix` and `projectedDefault` of upstream-auth 3.10; the helper composes the final value.
pub(crate) fn user_agent(identity: &Identity) -> UserAgent {
  let profile = identity.client_profile();
  let prefix = profile.user_agent.clone().unwrap_or_else(|| {
    let version = profile.client_version.clone().unwrap_or_else(|| {
      match profile.os {
        ClientOs::Linux => "6.3.3-619",
        ClientOs::Windows => "6.3.3-650",
        ClientOs::Mac => "6.3.3-915",
      }
      .to_owned()
    });
    let os_version = profile.os_version.clone().unwrap_or_else(|| {
      match profile.os {
        ClientOs::Linux => "Linux",
        ClientOs::Windows => "Microsoft Windows 11 Pro, 64-bit",
        ClientOs::Mac => "Apple Mac OS X 14.0.0",
      }
      .to_owned()
    });
    format!("{GP_USER_AGENT}/{version} ({os_version})")
  });
  let projected_default = match profile.os {
    ClientOs::Linux => None,
    ClientOs::Windows => Some(WINDOWS_DEFAULT.to_owned()),
    ClientOs::Mac => Some(MAC_DEFAULT.to_owned()),
  };
  UserAgent {
    prefix,
    projected_default,
  }
}

/// The host CA bundles the Flatpak helper re-verifies against (`G:src-tauri/src/webview_tls.rs:43-50`).
const CA_BUNDLES: &[&str] = &[
  "/run/host/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
  "/run/host/etc/ssl/certs/ca-certificates.crt",
  "/etc/ssl/certs/ca-certificates.crt",
  "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
];

fn ca_files(flatpak: bool) -> Vec<PathBuf> {
  if !flatpak {
    return Vec::new();
  }
  CA_BUNDLES
    .iter()
    .map(PathBuf::from)
    .filter(|path| path.exists())
    .collect()
}

/// `https://host[:port]` of a portal or gateway address.
pub(crate) fn origin(server: &str) -> String {
  let server = server.trim().trim_end_matches('/');
  if server.starts_with("https://") || server.starts_with("http://") {
    server.to_owned()
  } else {
    format!("https://{server}")
  }
}

pub(crate) struct Launch<'a> {
  pub identity: &'a Identity,
  pub server: &'a str,
  pub gateway: bool,
  pub prompt: &'a Prompt,
  pub attempt: u8,
  pub forget_origins: Vec<String>,
  pub data_dir: &'a Path,
  pub flatpak: bool,
  pub texts: Texts,
}

pub(crate) fn request(launch: Launch<'_>) -> SsoRequest {
  SsoRequest {
    v: CONTRACT_VERSION,
    server: origin(launch.server),
    gateway: launch.gateway,
    saml_method: launch.prompt.saml_method,
    saml_request: launch.prompt.saml_request.clone(),
    user_agent: user_agent(launch.identity),
    ignore_tls_errors: launch.identity.ignore_tls_errors,
    forget_origins: launch.forget_origins,
    attempt: launch.attempt,
    data_dir: launch.data_dir.to_path_buf(),
    cache_dir: launch.data_dir.to_path_buf(),
    ca_files: ca_files(launch.flatpak),
    lang: launch.texts.lang,
    strings: launch.texts.strings,
  }
}

#[cfg(test)]
mod tests {
  use gp_sso::contract::CompletionSource;

  use super::*;
  use crate::protocol::Secret;

  #[test]
  fn one_mapping() {
    let data = SsoData {
      username: "alice".into(),
      prelogin_cookie: Some(Secret::new("cookie-ABCDEF")),
      portal_userauthcookie: None,
      token: None,
      source: CompletionSource::Callback,
    };
    let origins = vec!["https://idp.example.com".to_owned()];
    assert_eq!(
      finish(SsoResult::Success {
        data,
        origins: origins.clone()
      }),
      Next::Continue {
        credential: AuthCredential::Saml {
          username: "alice".into(),
          prelogin_cookie: Some(Secret::new("cookie-ABCDEF")),
          portal_userauthcookie: None,
          token: None,
        },
        origins: origins.clone(),
      }
    );
    assert_eq!(
      finish(SsoResult::Cancelled),
      Next::End {
        reason: DisconnectReason::User,
        origins: Vec::new()
      }
    );
    let Next::End { reason, origins: kept } = finish(SsoResult::Rejected {
      status: "-1".into(),
      origins: origins.clone(),
    }) else {
      panic!("rejected must end");
    };
    assert_eq!(kept, origins);
    assert!(matches!(
      reason,
      DisconnectReason::Failed { failure: Failure { kind: FailureKind::SamlRejected { status }, .. } } if status == "-1"
    ));
    assert_eq!(
      finish(SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins: origins.clone()
      }),
      Next::Relaunch {
        reason: RetryReason::UserRequested,
        origins
      }
    );
  }

  #[test]
  fn recovery_signatures() {
    let wayland = ["Gdk-Message: 10:00:00.000: Error 71 (Protocol error) dispatching to Wayland display.".to_owned()];
    assert_eq!(recovery(None, &wayland), Some(SsoGraphics::DmabufOff));
    let gbm = ["(WebKitWebProcess:42): Failed to create GBM buffer of size 280x404: Invalid argument".to_owned()];
    assert!(render_failed(&gbm[0]));
    assert_eq!(recovery(None, &gbm), Some(SsoGraphics::ForceShm));
    let both = [gbm[0].clone(), wayland[0].clone()];
    assert_eq!(recovery(None, &both), Some(SsoGraphics::DmabufOff));
    assert_eq!(recovery(None, &["segfault".to_owned()]), None);
    assert!(!render_failed(&wayland[0]));
  }

  /// A blank window the user closed, or a web process that died, recovers as a crash does; any other
  /// result is the helper's answer.
  #[test]
  fn recovery_follows_the_result() {
    let gbm = ["Failed to create GBM buffer of size 280x404: Invalid argument".to_owned()];
    let crashed = SsoResult::Failed {
      failure: failure(FailureKind::SignInCrashed, "web process terminated"),
    };
    assert_eq!(recovery(Some(&SsoResult::Cancelled), &gbm), Some(SsoGraphics::ForceShm));
    assert_eq!(recovery(Some(&crashed), &gbm), Some(SsoGraphics::ForceShm));
    assert_eq!(recovery(Some(&SsoResult::Cancelled), &[]), None);
    let load_failed = SsoResult::Failed {
      failure: failure(FailureKind::SignInLoadFailed, "load failed"),
    };
    let retry = SsoResult::Retry {
      reason: RetryReason::LoadFailed,
      origins: Vec::new(),
    };
    let rejected = SsoResult::Rejected {
      status: "-1".into(),
      origins: Vec::new(),
    };
    for result in [load_failed, retry, rejected] {
      assert_eq!(recovery(Some(&result), &gbm), None, "{result:?}");
    }
  }

  #[test]
  fn user_agents() {
    let linux = user_agent(&Identity::default());
    assert_eq!(linux.prefix, "PAN GlobalProtect/6.3.3-619 (Linux)");
    assert_eq!(linux.projected_default, None);
    let windows = user_agent(&Identity {
      os: "Windows".into(),
      user_agent: "PAN GlobalProtect".into(),
      ..Identity::default()
    });
    assert_eq!(windows.prefix, "PAN GlobalProtect");
    assert_eq!(windows.projected_default.as_deref(), Some(WINDOWS_DEFAULT));
    let mac = user_agent(&Identity {
      os: "Mac".into(),
      client_version: "6.2.0-1".into(),
      ..Identity::default()
    });
    assert_eq!(mac.prefix, "PAN GlobalProtect/6.2.0-1 (Apple Mac OS X 14.0.0)");
  }

  #[test]
  fn origins() {
    assert_eq!(origin("vpn.example.com"), "https://vpn.example.com");
    assert_eq!(origin("gw1.example.com:8443"), "https://gw1.example.com:8443");
    assert_eq!(origin("https://vpn.example.com/"), "https://vpn.example.com");
  }
}
