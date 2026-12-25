//! The backend's protocol 6 surface (design 3.1, 3.3): what a call and an event bring, the gate and the
//! encoding, which is JSON. Requests and replies can carry secrets and SAML requests, so nothing here logs
//! them, and a request is encoded into a buffer of its exact size. The way to the backend is `dbus.rs`, and
//! `pipe.rs` on Windows.

use std::future::Future;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use zeroize::Zeroizing;

use crate::protocol::{self, Compat, Failure, FailureKind, ServiceState, features};
use crate::session::ProxyRefusal;
use crate::system::{BackendGate, BackendInfo};

#[cfg(unix)]
mod dbus;
#[cfg(windows)]
mod pipe;

#[cfg(unix)]
pub(crate) use dbus::{Backend, Events, Position};
#[cfg(windows)]
pub(crate) use pipe::{Backend, Events, Position};

/// The prefix of the errors the backend answers with.
const ERRORS: &str = "io.github.techneut92.GPService2.Error.";
/// How long an ungated call (3.3) may take, as long as the bus gives an activation. A gated call waits
/// for polkit, which can show an authentication dialog, so nothing bounds it: quit is capped on its own
/// and a cancel waits for the reply anyway (R2).
const READ_LIMIT: Duration = Duration::from_secs(25);

/// A failed call. `Stale` is the `StalePrompt` answer, which ends nothing (R4, scenario 9). `NoProxy`: the
/// request has a proxy and was not sent, since the backend would drop it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallError {
  Stale,
  NoProxy,
  Failed(Failure),
}

impl CallError {
  pub(crate) fn into_failure(self) -> Failure {
    match self {
      Self::Stale => internal(format!("{ERRORS}StalePrompt")),
      Self::NoProxy => internal(ProxyRefusal::Backend.to_string()),
      Self::Failed(failure) => failure,
    }
  }
}

pub(crate) fn internal(detail: impl Into<String>) -> Failure {
  failure(FailureKind::Internal, detail)
}

fn failure(kind: FailureKind, detail: impl Into<String>) -> Failure {
  Failure {
    kind,
    detail: detail.into(),
    server: None,
    unsupported: None,
  }
}

/// The failure of a call the backend answered with its error `code` (design 1.7): `NotAuthorized` is
/// `notAuthorized`, `Rejected` carries the backend's failure in its message, `StalePrompt` is
/// [`CallError::Stale`], anything else is `internal` with the error name.
fn answered_error(code: &str, message: Option<&str>) -> CallError {
  let name = format!("{ERRORS}{code}");
  match code {
    "StalePrompt" => CallError::Stale,
    "NotAuthorized" => CallError::Failed(failure(FailureKind::NotAuthorized, name)),
    "Rejected" => CallError::Failed(
      message
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| internal(name)),
    ),
    _ => CallError::Failed(internal(name)),
  }
}

/// A decode error without the input: serde's messages can quote the value they refused.
fn undecodable(member: &str, error: &serde_json::Error) -> CallError {
  CallError::Failed(internal(format!(
    "{member}: undecodable reply ({:?} at line {} column {})",
    error.classify(),
    error.line(),
    error.column()
  )))
}

/// An ungated call within [`READ_LIMIT`].
async fn read<T>(member: &str, call: impl Future<Output = Result<T, CallError>>) -> Result<T, CallError> {
  tokio::time::timeout(READ_LIMIT, call).await.unwrap_or_else(|_| {
    Err(CallError::Failed(internal(format!(
      "{member}: no reply within {} s",
      READ_LIMIT.as_secs()
    ))))
  })
}

fn parse<T: DeserializeOwned>(member: &str, text: String) -> Result<T, CallError> {
  let text = Zeroizing::new(text);
  serde_json::from_str(&text).map_err(|e| undecodable(member, &e))
}

/// Two passes, so no buffer that grew leaves a copy of a secret behind.
fn encode(value: &impl Serialize) -> Result<Zeroizing<String>, CallError> {
  let encoding = |e: serde_json::Error| CallError::Failed(internal(format!("request not encoded: {e}")));
  let mut size = ByteCount(0);
  serde_json::to_writer(&mut size, value).map_err(encoding)?;
  let mut bytes = Zeroizing::new(Vec::with_capacity(size.0));
  serde_json::to_writer(&mut *bytes, value).map_err(encoding)?;
  String::from_utf8(std::mem::take(&mut *bytes))
    .map(Zeroizing::new)
    .map_err(|e| {
      drop(Zeroizing::new(e.into_bytes()));
      CallError::Failed(internal("request not encoded as UTF-8"))
    })
}

struct ByteCount(usize);

impl std::io::Write for ByteCount {
  fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
    self.0 += buf.len();
    Ok(buf.len())
  }

  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }
}

/// What the backend tells without a call.
pub(crate) enum BackendEvent {
  /// The backend `old` left and `new` came; an empty name means none.
  Owner { old: String, new: String },
  /// A state from `owner`, the backend then, received at `at`.
  State {
    owner: String,
    at: Position,
    state: ServiceState,
  },
  /// What the gate says now that no backend came: none has been there for a while, or one that speaks
  /// other versions of the protocol.
  #[cfg(windows)]
  Gate(GateRead),
}

/// Whether a call may start the service through D-Bus activation, or on Windows, where nothing starts it, look
/// for it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
  Allowed,
  /// Only a running service answers.
  Never,
}

/// The gate (design 3.1) and what the backend answered with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GateRead {
  pub gate: BackendGate,
  pub info: Option<BackendInfo>,
}

impl GateRead {
  fn without_info(gate: BackendGate) -> Self {
    Self { gate, info: None }
  }

  /// From what a backend tells about itself. One without a range is older than 1.7.0.
  fn answered(protocol: Option<(u32, u32)>, version: Option<String>, features: Vec<String>) -> Self {
    let gate = match protocol.map(|(min, max)| protocol::negotiate(min, max)) {
      Some(Compat::Ok(_)) => BackendGate::Ok,
      Some(Compat::PeerTooNew) => BackendGate::TooNew,
      Some(Compat::PeerTooOld) | None => BackendGate::TooOld,
    };
    let info = protocol.zip(version).map(|(protocol, version)| BackendInfo {
      version,
      protocol,
      features,
    });
    Self { gate, info }
  }

  /// The unique name `owner` of the backend that answered, when it lists the feature `proxy`.
  fn takes_proxy(self, owner: Option<String>) -> Result<String, CallError> {
    let takes_it = self.gate == BackendGate::Ok && self.info.is_some_and(|info| info.has(features::PROXY));
    owner.filter(|_| takes_it).ok_or(CallError::NoProxy)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn requests_fill_a_buffer_of_their_size() {
    let request = vec!["secret".repeat(16); 6];
    let json = encode(&request).unwrap();
    assert_eq!(*json, serde_json::to_string(&request).unwrap());
    assert_eq!(json.capacity(), json.len());
  }

  #[test]
  fn a_release_candidate_of_the_backend_counts_by_its_range() {
    let read = GateRead::answered(Some((5, 6)), Some("1.9.0-rc.1 (abcdef123)".into()), Vec::new());
    assert_eq!(read.gate, BackendGate::Ok);
    let release = read.info.and_then(|info| info.release()).unwrap();
    assert_eq!(release.to_string(), "1.9.0-rc.1");
  }

  #[test]
  fn decode_errors_never_quote_the_input() {
    let error = serde_json::from_str::<u64>("\"cookie-ABCDEF\"").unwrap_err();
    let CallError::Failed(failure) = undecodable("TakeIssuedSignIn", &error) else {
      panic!("not a failure");
    };
    assert!(!failure.detail.contains("cookie-ABCDEF"), "{}", failure.detail);
  }
}
