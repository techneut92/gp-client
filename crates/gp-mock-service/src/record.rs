use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One line of the mock's record: what happened, in milliseconds since the mock started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
  pub at_ms: u64,
  #[serde(flatten)]
  pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
  /// The service owns the bus name under this unique name, or serves the pipe of this name.
  Ready { unique_name: String },
  /// A method call or property read; `args` holds the decoded arguments by name.
  Call {
    member: String,
    sender: Option<String>,
    args: Value,
  },
  /// A signal as sent; `body` is its one string argument.
  Signal { member: String, body: String },
  /// The caller that started the current attempt left the bus.
  ControllerLost { name: String },
  /// The service left the bus for a `restart` line.
  Stopped,
  /// The client did something the scenario does not allow.
  Violation { message: String },
  /// The scenario has no steps left.
  Finished,
}

impl Event {
  pub fn is_violation(&self) -> bool {
    matches!(self, Self::Violation { .. })
  }
}
