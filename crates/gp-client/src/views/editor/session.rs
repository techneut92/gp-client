//! What the editor shows besides the draft, kept in the store with it so a re-created window shows the
//! same form (design 1.5): the tab, the hint and footer lines, the lists core read for this opening,
//! what is in flight and the DNS entry.

use std::sync::atomic::{AtomicU64, Ordering};

use gp_client_core::CertInfo;
use gp_client_core::protocol::FailureKind;
use gp_client_core::session::ProxyRefusal;
use gp_client_core::vault::VaultError;
use gpui_kit::{Pixels, Point, SharedString};

use crate::i18n;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Tab {
  #[default]
  Details,
  Auth,
  Connection,
}

impl Tab {
  pub(crate) const ALL: [Tab; 3] = [Tab::Details, Tab::Auth, Tab::Connection];

  /// The rail's value for the tab, also its selector `rail-<value>`.
  pub(crate) fn value(self) -> &'static str {
    match self {
      Tab::Details => "details",
      Tab::Auth => "auth",
      Tab::Connection => "conn",
    }
  }

  pub(crate) fn from_value(value: &str) -> Option<Tab> {
    Tab::ALL.into_iter().find(|tab| tab.value() == value)
  }
}

/// The line under the method row (ui-manager 11.4); never red.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Hint {
  #[default]
  None,
  Detect,
  Detecting,
  PortalEmpty,
  CertRequired,
  Password {
    username: String,
    password: String,
  },
  Saml {
    browser: bool,
  },
  Failed(FailureKind),
  ProxyRefused(ProxyRefusal),
}

impl Hint {
  pub(crate) fn text(&self) -> Option<SharedString> {
    let text: SharedString = match self {
      Hint::None => return None,
      Hint::Detect => i18n::manager_hint_detect().into(),
      Hint::Detecting => i18n::manager_detecting().into(),
      Hint::PortalEmpty => i18n::manager_portal_empty_hint().into(),
      Hint::CertRequired => i18n::manager_hint_cert_required().into(),
      Hint::Password { username, password } => {
        let label = |l: &str| if l.is_empty() { "?".to_owned() } else { l.to_owned() };
        i18n::manager_hint_standard(i18n::ManagerHintStandard {
          username: label(username),
          password: label(password),
        })
        .into()
      }
      Hint::Saml { browser: true } => i18n::manager_hint_saml_browser().into(),
      Hint::Saml { browser: false } => i18n::manager_hint_saml().into(),
      Hint::Failed(kind) => i18n::manager_probe_failed(i18n::failure(kind)).into(),
      Hint::ProxyRefused(refusal) => i18n::manager_probe_failed(i18n::proxy_refused(refusal)).into(),
    };
    Some(text)
  }
}

/// The footer line, red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Log {
  NeedName,
  Vault(VaultError),
}

impl Log {
  pub(crate) fn text(&self) -> SharedString {
    match self {
      Log::NeedName => i18n::manager_log_need_name().into(),
      Log::Vault(error) => i18n::vault_error(error).into(),
    }
  }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Session {
  /// Which opening of the editor this is; 0 until it loads. Replies for another opening are dropped.
  pub id: u64,
  pub tab: Tab,
  /// The content's scroll offset, restored when the window is re-created.
  pub scroll: Option<Point<Pixels>>,
  pub hint: Hint,
  pub log: Option<Log>,
  /// `manager_err_duplicate_name` under the name field (M2).
  pub duplicate_name: bool,
  /// The PKCS#11 modules found here, read once per opening.
  pub modules: Vec<String>,
  /// The last scan of [`Session::scanned`]'s certificates; `None` before it ends.
  pub certs: Option<Vec<CertInfo>>,
  pub scanned: String,
  pub scanning: bool,
  /// The scripts the backend allows (1.18), read once per opening; `None` while unknown.
  pub scripts: Option<Vec<String>>,
  /// The identity came with a proxy, so its field stays while the user removes it.
  pub had_proxy: bool,
  pub probing: bool,
  /// The user typed the PIN of the draft here, after the last Detect.
  pub pin_typed: bool,
  /// A save, delete or forget in flight.
  pub busy: bool,
  pub dns_entry: String,
  pub dns_rejected: Vec<String>,
}

static OPENINGS: AtomicU64 = AtomicU64::new(1);

impl Session {
  pub(crate) fn opening() -> u64 {
    OPENINGS.fetch_add(1, Ordering::Relaxed)
  }

  pub(crate) fn loaded(&self) -> bool {
    self.id != 0
  }
}
