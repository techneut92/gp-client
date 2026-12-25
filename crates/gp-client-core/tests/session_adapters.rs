//! The question before a tunnel can remove or stop the network adapter of another program. The adapters are made up, so
//! this runs on every system.

#[path = "session_harness.rs"]
mod harness;

use gp_client_core::identity::AuthMethod;
use gp_client_core::protocol::{DisconnectReason, FailureKind};
use gp_client_core::session::ChallengeAnswer;
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot};
use harness::{NAME, Session, identity, isolated, other_adapters};
use serde_json::json;

const OLD: (&str, &str) = (r"ROOT\NET\0000", "Example VPN");
const OTHER: (&str, &str) = (r"SWD\Wintun\{0F3C}", "Another VPN");

/// A backend that expects `count` attempts and has no gateway for them.
fn attempts(count: usize) -> String {
  let failure = json!({ "kind": { "code": "noGateways" }, "detail": "" });
  let reply = json!({ "reply": { "ok": { "kind": "error", "failure": failure } } });
  format!("{}\n{reply}\n", json!({ "expect": "GPService2.Probe", "args": {} })).repeat(count)
}

fn question(conn: &ConnSnapshot) -> Option<Vec<String>> {
  match &conn.challenge {
    Some(Challenge::OtherAdapters { adapters }) => Some(adapters.iter().map(|a| a.name.clone()).collect()),
    _ => None,
  }
}

/// Connects, and gives the adapters that it asks about.
async fn asked(s: &mut Session) -> Vec<String> {
  s.core.connect(NAME);
  let conn = s.until("the question", |c| question(c).is_some()).await;
  question(&conn).unwrap()
}

/// The end of an attempt that came to the backend.
async fn tried(s: &mut Session, attempts: usize) {
  s.called("Probe", attempts).await;
  s.ended(
    "the answer of the backend",
    |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == FailureKind::NoGateways),
  )
  .await;
}

#[test]
fn it_asks_once_for_each_adapter() {
  isolated("it_asks_once_for_each_adapter", None, || async {
    other_adapters().set(&[OLD]);
    let mut s = Session::start_text(&attempts(3)).await;
    s.save(identity(AuthMethod::Password)).await;

    assert_eq!(asked(&mut s).await, ["Example VPN"]);
    s.answer(ChallengeAnswer::AllowAdapters);
    tried(&mut s, 1).await;

    let before = s.seen().len();
    s.core.connect(NAME);
    tried(&mut s, 2).await;
    assert!(
      s.seen()[before..].iter().all(|c| c.challenge.is_none()),
      "it may be hit now"
    );

    other_adapters().set(&[OLD, OTHER]);
    assert_eq!(asked(&mut s).await, ["Another VPN"]);
    s.answer(ChallengeAnswer::AllowAdapters);
    tried(&mut s, 3).await;
    assert_eq!(s.core.app().borrow().config.allowed_adapters, [OLD.0, OTHER.0]);
    s.finish().await;
  });
}

#[test]
fn cancel_starts_no_attempt_and_is_asked_again() {
  isolated("cancel_starts_no_attempt_and_is_asked_again", None, || async {
    other_adapters().set(&[OLD]);
    let mut s = Session::start_text(&attempts(1)).await;
    s.save(identity(AuthMethod::Password)).await;
    asked(&mut s).await;
    s.answer(ChallengeAnswer::Cancel);
    let ended = s.ended_by_user().await;
    assert_eq!(ended.kind(), 0, "no error");
    assert!(s.calls("Probe").is_empty() && s.calls("ConnectAuth").is_empty());
    assert!(s.notices().is_empty());

    asked(&mut s).await;
    s.answer(ChallengeAnswer::AllowAdapters);
    tried(&mut s, 1).await;
    s.finish().await;
  });
}

#[test]
fn without_adapters_or_without_a_look_nothing_is_asked() {
  isolated("without_adapters_or_without_a_look_nothing_is_asked", None, || async {
    other_adapters().set(&[]);
    let mut s = Session::start_text(&attempts(2)).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    tried(&mut s, 1).await;
    other_adapters().fail();
    s.core.connect(NAME);
    tried(&mut s, 2).await;
    assert!(s.seen().iter().all(|c| c.challenge.is_none()));
    assert!(harness::log().contains("no look at the network adapters"));
    s.finish().await;
  });
}
