//! Notification edges (design 1.14), each sent once per `(backend owner, attempt)`: a re-emitted state
//! never notifies twice (D10).

use std::collections::HashSet;

use super::Notice;
use crate::protocol::{DisconnectReason, Extension, VpnState};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Edge {
  Connected,
  Ended,
  /// The warning for this `expires_at`.
  Expiring(u64),
  /// The extension result at this time; `failed` tells two results of one second apart.
  Extension {
    at: u64,
    failed: bool,
  },
}

/// The attempt an edge belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
  /// An attempt that ended before the backend gave it an id: the GUI's connect sequence.
  Local(u64),
  /// The unique name of the backend that runs the attempt, and its id there.
  Backend(String, u64),
}

#[derive(Default)]
pub(super) struct Edges {
  seen: HashSet<(Key, Edge)>,
}

impl Edges {
  /// True the first time for this key and edge.
  pub(super) fn once(&mut self, key: &Key, edge: Edge) -> bool {
    self.seen.insert((key.clone(), edge))
  }

  pub(super) fn seen(&self, key: &Key, edge: &Edge) -> bool {
    self.seen.contains(&(key.clone(), edge.clone()))
  }
}

/// The notice for an end; `User` and `Idle` never notify.
pub(super) fn ended(reason: &DisconnectReason) -> Option<Notice> {
  match reason {
    DisconnectReason::Idle | DisconnectReason::User => None,
    other => Some(Notice::Ended(other.clone())),
  }
}

/// The extension result of a state, with the edge that keys it.
pub(super) fn extension(state: &VpnState) -> Option<(Edge, Notice)> {
  let VpnState::Connected { info } = state else {
    return None;
  };
  match &info.session.as_ref()?.extension {
    Extension::Extended { at } => Some((Edge::Extension { at: *at, failed: false }, Notice::SessionExtended)),
    Extension::Failed { at, failure } => Some((
      Edge::Extension { at: *at, failed: true },
      Notice::SessionExtendFailed(failure.clone()),
    )),
    Extension::None | Extension::InProgress => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn each_edge_once_per_attempt() {
    let mut edges = Edges::default();
    let first = Key::Backend(":1.5".into(), 1);
    let restarted = Key::Backend(":1.9".into(), 1);
    assert!(edges.once(&first, Edge::Connected));
    assert!(!edges.once(&first, Edge::Connected));
    assert!(
      edges.once(&restarted, Edge::Connected),
      "a new backend owner is a new attempt"
    );
    let extended = Edge::Extension { at: 10, failed: false };
    assert!(edges.once(&first, extended.clone()));
    assert!(
      edges.once(&first, Edge::Extension { at: 10, failed: true }),
      "a failure in the same second"
    );
    assert!(!edges.once(&first, extended.clone()));
    assert!(edges.seen(&first, &extended));
    assert!(
      edges.once(&Key::Local(1), Edge::Ended),
      "a local end is not the backend's attempt 1"
    );
  }

  #[test]
  fn user_ends_are_silent() {
    assert_eq!(ended(&DisconnectReason::User), None);
    assert_eq!(ended(&DisconnectReason::Idle), None);
    assert_eq!(
      ended(&DisconnectReason::ExternalRequest),
      Some(Notice::Ended(DisconnectReason::ExternalRequest))
    );
  }
}
