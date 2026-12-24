//! The GUI session (design 1.7): connect, challenges, the backend and the sign-in helper.

mod actor;
mod jobs;
mod notices;
pub mod snapshot;
mod view;

use std::fmt;
use std::sync::Arc;

use gp_sso::proxy::ProxyError;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::identity::Identity;
use crate::protocol::{DisconnectReason, Failure};
use crate::runtime::CoreState;
use crate::system::BackendGate;

/// The user's answer to the current [`snapshot::Challenge`].
pub enum ChallengeAnswer {
  Pin {
    pin: Zeroizing<String>,
    cert_uri: String,
  },
  Mfa {
    prompt_id: u64,
    response: Zeroizing<String>,
  },
  Gateway {
    prompt_id: u64,
    address: String,
    always: bool,
  },
  GatewayAuto {
    prompt_id: u64,
  },
  GatewayPassword {
    prompt_id: u64,
    username: String,
    password: Zeroizing<String>,
  },
  PastedCallback(String),
  Cancel,
}

/// Why an identity with a proxy goes no further: it never connects past the proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyRefusal {
  /// The backend does not list the feature `proxy`: it would drop the proxy and connect without it.
  Backend,
  /// The identity asks for openconnect, which cannot use a proxy.
  Engine,
  /// The proxy is SOCKS5 with a login, which the sign-in window of Windows cannot give.
  SignInWindow,
  /// The same, at a portal that does not allow the browser either.
  SignInWindowOnly,
  /// The stored proxy cannot be used.
  Stored(ProxyError),
}

impl fmt::Display for ProxyRefusal {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Backend => f.write_str("the backend does not support a proxy"),
      Self::Engine => f.write_str("the openconnect engine cannot use a proxy"),
      Self::SignInWindow | Self::SignInWindowOnly => f.write_str("the sign-in window cannot log in to a SOCKS5 proxy"),
      Self::Stored(error) => error.fmt(f),
    }
  }
}

/// The editor's Detect: the identity as currently edited.
pub struct ProbeForm {
  pub draft: Identity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeOutcome {
  Saml {
    supports_browser: bool,
  },
  Password {
    username_label: String,
    password_label: String,
  },
  Failed(Failure),
  ProxyRefused(ProxyRefusal),
}

/// A notice the UI shows besides the desktop notification. Core sends each edge once per backend owner and
/// attempt (design 1.14) and runs the timer of the expiry warning, so the app shows what arrives and
/// derives no edges of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
  /// The first `Connected` of an attempt.
  Connected {
    portal: String,
  },
  /// How an attempt ended; never `User` or `Idle`.
  Ended(DisconnectReason),
  /// The attempt ended before it connected.
  ProxyRefused(ProxyRefusal),
  /// The lifetime warning fell due and no automatic extension runs; `message` is the gateway's warning,
  /// empty for none. Unix seconds in `expires_at`.
  SessionExpiring {
    expires_at: u64,
    message: String,
    can_extend: bool,
  },
  SessionExtended,
  SessionExtendFailed(Failure),
  /// The backend refused `Disconnect`; the attempt goes on and a new disconnect can be tried.
  DisconnectFailed(Failure),
  /// The identity asks for browser sign-in, which this portal or gateway does not allow; the built-in
  /// window is used (`sso_browser_unsupported`).
  BrowserSignInUnsupported,
  /// Sent by the system task, once per version.
  UpdateAvailable {
    version: String,
  },
}

pub(crate) enum SessionCommand {
  Connect {
    name: String,
  },
  Disconnect,
  Answer(ChallengeAnswer),
  ExtendSession,
  SetDetailsOpen(bool),
  Probe {
    form: Box<ProbeForm>,
    reply: oneshot::Sender<ProbeOutcome>,
  },
  VpncScripts {
    reply: oneshot::Sender<Result<Vec<String>, Failure>>,
  },
  /// Re-check on the gate screens, after an install (3.1, 6.5): reads the gate again, which may start the
  /// service, and answers it.
  CheckBackend {
    reply: oneshot::Sender<BackendGate>,
  },
  /// A `globalprotectcallback:` URL forwarded by another instance. `reply` is `false` when no sign-in
  /// waits for it or its data is invalid (2.8 step 5, R14); the sender then gets 1.
  #[cfg_attr(windows, allow(dead_code, reason = "nothing on Windows calls it yet"))]
  Callback {
    url: String,
    reply: oneshot::Sender<bool>,
  },
  Quit {
    reply: oneshot::Sender<()>,
  },
}

impl SessionCommand {
  /// Stops the current attempt, also one whose call fails while the command waits in the inbox.
  fn cancels(&self) -> bool {
    matches!(
      self,
      Self::Disconnect | Self::Answer(ChallengeAnswer::Cancel) | Self::Quit { .. }
    )
  }
}

/// The session actor; runs for the life of the process.
pub(crate) async fn handle(core: Arc<CoreState>, commands: mpsc::UnboundedReceiver<SessionCommand>) {
  actor::run(core, commands).await;
}
