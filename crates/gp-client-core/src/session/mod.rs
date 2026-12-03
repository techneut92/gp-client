//! The GUI session (design 1.7): connect, challenges, the backend and the sign-in helper.

pub mod snapshot;

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::identity::Identity;
use crate::protocol::Failure;
use crate::runtime::CoreState;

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
}

/// A notice the UI shows besides the desktop notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {}

#[allow(dead_code, reason = "read by the session actor")]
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
  /// A `globalprotectcallback:` URL forwarded by another instance. `reply` is `false` when no sign-in
  /// waits for it or its data is invalid (2.8 step 5, R14); the sender then gets 1.
  Callback {
    url: String,
    reply: oneshot::Sender<bool>,
  },
  Quit {
    reply: oneshot::Sender<()>,
  },
}

/// The session actor; runs for the life of the process.
pub(crate) async fn handle(core: Arc<CoreState>, commands: mpsc::UnboundedReceiver<SessionCommand>) {
  let _ = (core, commands);
  todo!("session actor (design 1.7)")
}
