//! A PIN that the smart card refused. A card locks after a few wrong ones, and each look at the portal here is one try:
//! one that the scenario does not expect fails the test.

#[path = "session_harness.rs"]
mod harness;

use gp_client_core::Zeroizing;
use gp_client_core::identity::{AuthMethod, Identity};
use gp_client_core::protocol::{DisconnectReason, FailureKind, Secret};
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot, Phase};
use gp_client_core::session::{ChallengeAnswer, ProbeForm, ProbeOutcome};
use harness::{NAME, Session, identity, isolated, use_card};
use serde_json::json;

/// The kinds that say that the card refused the PIN, with their name on the wire.
const REFUSALS: [(&str, FailureKind); 3] = [
  ("pinIncorrect", FailureKind::PinIncorrect),
  ("pinRejected", FailureKind::PinRejected),
  ("pinLocked", FailureKind::PinLocked),
];

/// A look at the portal with `pin`, which the backend answers with the failure `code`.
fn look(pin: &str, code: &str, after_ms: u64) -> String {
  let args = json!({ "request": { "target": { "clientCertificate": { "pin": pin } } } });
  let failure = json!({ "kind": { "code": code }, "detail": "" });
  let reply = json!({ "reply": { "ok": { "kind": "error", "failure": failure } }, "afterMs": after_ms });
  format!("{}\n{reply}\n", json!({ "expect": "GPService2.Probe", "args": args }))
}

/// An identity that remembers its certificate and `pin`.
fn remembers(pin: &str) -> Identity {
  let mut card = identity(AuthMethod::SmartCard);
  use_card(&mut card);
  card.pin = Secret::new(pin);
  card
}

/// Starts an attempt of `name` and returns its number.
fn connect(s: &Session, name: &str) -> u64 {
  let attempt = s.core.conn().borrow().seq + 1;
  s.core.connect(name);
  attempt
}

fn asks(conn: &ConnSnapshot) -> bool {
  matches!(conn.challenge, Some(Challenge::Pin { .. }))
}

/// How the attempt failed, or `None` when it asks for a PIN.
async fn outcome(s: &mut Session, attempt: u64) -> Option<FailureKind> {
  let over = |c: &ConnSnapshot| c.phase == Phase::Idle && c.ended.is_some();
  let conn = s
    .until("a question or an end", |c| c.seq == attempt && (over(c) || asks(c)))
    .await;
  conn.ended.map(|reason| match reason {
    DisconnectReason::Failed { failure } => failure.kind,
    other => panic!("{other:?}"),
  })
}

/// Types `pin` at the question, and gives how the attempt failed.
async fn answer(s: &mut Session, pin: &str) -> FailureKind {
  let attempt = s.conn.borrow().seq;
  s.answer(ChallengeAnswer::Pin {
    pin: Zeroizing::new(pin.into()),
    cert_uri: String::new(),
  });
  s.until("the end", |c| c.seq == attempt && !asks(c)).await;
  outcome(s, attempt).await.expect("an end")
}

async fn cancel(s: &mut Session) {
  s.answer(ChallengeAnswer::Cancel);
  s.ended_by_user().await;
}

async fn detect(s: &Session, draft: &Identity) -> FailureKind {
  let form = ProbeForm { draft: draft.clone() };
  match s.core.probe(form).await.unwrap() {
    ProbeOutcome::Failed(failure) => failure.kind,
    other => panic!("{other:?}"),
  }
}

/// What `name` remembers: the PIN, and whether it asks for one.
async fn remembered(s: &Session, name: &str) -> (String, bool) {
  let stored = s.core.identity(name).await.unwrap().unwrap();
  (stored.pin.expose().to_owned(), stored.ask_pin)
}

/// Waits until `name` has no PIN any more.
async fn forgotten(s: &Session, name: &str) {
  let deadline = std::time::Instant::now() + harness::WAIT;
  while remembered(s, name).await != (String::new(), true) {
    assert!(std::time::Instant::now() < deadline, "the PIN stays");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
  }
}

#[test]
fn a_remembered_pin_that_the_card_refused_goes_to_it_once() {
  isolated(
    "a_remembered_pin_that_the_card_refused_goes_to_it_once",
    None,
    || async {
      let scenario: String = REFUSALS.iter().map(|(code, _)| look(code, code, 0)).collect();
      let mut s = Session::start_text(&scenario).await;
      for (pin, kind) in REFUSALS {
        s.save(remembers(pin)).await;
        let attempt = connect(&s, NAME);
        assert_eq!(outcome(&mut s, attempt).await, Some(kind));
        let attempt = connect(&s, NAME);
        assert_eq!(outcome(&mut s, attempt).await, None, "{pin}: it asks");
        cancel(&mut s).await;
        forgotten(&s, NAME).await;
      }
      s.finish().await;
    },
  );
}

#[test]
fn a_remembered_pin_that_detect_tried_goes_to_the_card_once() {
  isolated(
    "a_remembered_pin_that_detect_tried_goes_to_the_card_once",
    None,
    || async {
      let scenario: String = REFUSALS.iter().map(|(code, _)| look(code, code, 0)).collect();
      let mut s = Session::start_text(&scenario).await;
      for (pin, kind) in REFUSALS {
        let draft = remembers(pin);
        s.save(draft.clone()).await;
        assert_eq!(detect(&s, &draft).await, kind);
        assert_eq!(remembered(&s, NAME).await, (String::new(), true), "{pin}");
        assert_eq!(detect(&s, &draft).await, kind, "a form that still has it");
        let attempt = connect(&s, NAME);
        assert_eq!(outcome(&mut s, attempt).await, None, "{pin}: it asks");
        cancel(&mut s).await;
      }
      s.finish().await;
    },
  );
}

/// A locked card did not look at the PIN, and one that rejected it may never have got it. One that called it incorrect
/// does not get it again.
#[test]
fn a_refused_pin_that_is_typed_again_goes_to_the_card_unless_it_was_incorrect() {
  isolated(
    "a_refused_pin_that_is_typed_again_goes_to_the_card_unless_it_was_incorrect",
    None,
    || async {
      let looks = REFUSALS.iter().map(|(code, kind)| {
        let again = match kind {
          FailureKind::PinIncorrect => String::new(),
          _ => look(code, code, 0) + &look(code, "noGateways", 0).repeat(3),
        };
        look(code, code, 0) + &again
      });
      let mut s = Session::start_text(&looks.collect::<String>()).await;
      for (pin, kind) in REFUSALS {
        let incorrect = kind == FailureKind::PinIncorrect;
        let form = remembers(pin);
        s.save(form.clone()).await;
        let attempt = connect(&s, NAME);
        assert_eq!(outcome(&mut s, attempt).await, Some(kind.clone()));

        // A form that was open all the time still has the PIN, and nobody typed it again.
        s.save(form.clone()).await;
        assert_eq!(remembered(&s, NAME).await, (String::new(), true), "{pin}");
        assert_eq!(detect(&s, &form).await, kind);

        let attempt = connect(&s, NAME);
        assert_eq!(outcome(&mut s, attempt).await, None, "{pin}: it asks");
        assert_eq!(answer(&mut s, pin).await, kind, "{pin}: typed at the question");
        s.core.pin_typed(form.pin.clone());
        let typed = if incorrect { kind } else { FailureKind::NoGateways };
        assert_eq!(detect(&s, &form).await, typed, "{pin}: typed in the editor");

        s.core.pin_typed(form.pin.clone());
        s.save(form.clone()).await;
        let attempt = connect(&s, NAME);
        if incorrect {
          assert_eq!(outcome(&mut s, attempt).await, None, "{pin}: it asks");
          cancel(&mut s).await;
        } else {
          assert_eq!(outcome(&mut s, attempt).await, Some(typed), "{pin}: remembered again");
          assert_eq!(detect(&s, &form).await, FailureKind::NoGateways);
        }
      }
      s.finish().await;
    },
  );
}

/// The backend says so of a PIN that is not the one in use, which the card never got.
#[test]
fn another_failure_of_the_card_leaves_the_pin() {
  isolated("another_failure_of_the_card_leaves_the_pin", None, || async {
    let scenario = look("1234", "tokenError", 0).repeat(4);
    let mut s = Session::start_text(&scenario).await;
    let draft = remembers("1234");
    s.save(draft.clone()).await;
    for _ in 0..2 {
      let attempt = connect(&s, NAME);
      assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::TokenError));
      assert_eq!(detect(&s, &draft).await, FailureKind::TokenError);
    }
    assert_eq!(remembered(&s, NAME).await, ("1234".into(), false));
    s.finish().await;
  });
}

/// The identity changes while the card looks at its PIN: another PIN stays, and the refused one goes also from an
/// identity with a new name.
#[test]
fn only_the_pin_that_was_refused_is_forgotten() {
  isolated("only_the_pin_that_was_refused_is_forgotten", None, || async {
    const SLOW: u64 = 1_000;
    let scenario = [
      look("1111", "pinIncorrect", SLOW),
      look("2222", "pinIncorrect", SLOW),
      look("3333", "noGateways", 0),
      look("4444", "pinIncorrect", SLOW),
    ];
    let mut s = Session::start_text(&scenario.concat()).await;
    s.save(remembers("1111")).await;
    let attempt = connect(&s, NAME);
    s.called("Probe", 1).await;
    s.save(remembers("2222")).await;
    assert_eq!(s.conn.borrow().phase, Phase::Preparing, "the card still looks");
    assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::PinIncorrect));

    let draft = remembers("2222");
    let (detected, ()) = tokio::join!(detect(&s, &draft), async {
      s.called("Probe", 2).await;
      s.save(remembers("3333")).await;
    });
    assert_eq!(detected, FailureKind::PinIncorrect);
    let attempt = connect(&s, NAME);
    assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::NoGateways));
    assert_eq!(remembered(&s, NAME).await, ("3333".into(), false));

    s.save(remembers("4444")).await;
    let attempt = connect(&s, NAME);
    s.called("Probe", 4).await;
    let renamed = Identity {
      name: "Renamed".into(),
      portal: "other.example.com".into(),
      ..remembers("4444")
    };
    s.core.save_identity(Some(NAME.into()), renamed).await.unwrap().unwrap();
    assert_eq!(s.conn.borrow().phase, Phase::Preparing, "the card still looks");
    assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::PinIncorrect));
    forgotten(&s, "Renamed").await;
    s.finish().await;
  });
}

/// The card counts a wrong PIN also when the user no longer waits for its answer.
#[test]
fn a_pin_that_the_card_refuses_after_a_cancel_goes_to_it_once() {
  isolated(
    "a_pin_that_the_card_refuses_after_a_cancel_goes_to_it_once",
    None,
    || async {
      const SLOW: u64 = 1_500;
      let refusals = REFUSALS.iter().map(|(code, _)| look(code, code, SLOW));
      let mut s = Session::start_text(&refusals.collect::<String>()).await;
      for (looks, (pin, kind)) in REFUSALS.into_iter().enumerate() {
        let draft = remembers(pin);
        s.save(draft.clone()).await;
        connect(&s, NAME);
        s.called("Probe", looks + 1).await;
        cancel(&mut s).await;

        // One that waits for the answer can be cancelled too.
        let waits = connect(&s, NAME);
        s.until("the second attempt", |c| c.seq == waits).await;
        cancel(&mut s).await;
        let attempt = connect(&s, NAME);
        let (detected, asked) = tokio::join!(detect(&s, &draft), async {
          let mut conn = s.core.conn();
          let end = conn.wait_for(|c| c.seq == attempt && (asks(c) || c.phase == Phase::Idle));
          asks(&*tokio::time::timeout(harness::WAIT, end).await.unwrap().unwrap())
        });
        assert_eq!(detected, kind, "Detect gives the PIN to no card");
        assert!(asked, "{pin}: the next connection asks");
        cancel(&mut s).await;
        forgotten(&s, NAME).await;
      }
      s.finish().await;
    },
  );
}

#[test]
fn a_pin_that_the_card_takes_after_a_cancel_stays() {
  isolated("a_pin_that_the_card_takes_after_a_cancel_stays", None, || async {
    let scenario = look("1234", "noGateways", 1_000) + &look("1234", "noGateways", 0);
    let mut s = Session::start_text(&scenario).await;
    s.save(remembers("1234")).await;
    connect(&s, NAME);
    s.called("Probe", 1).await;
    cancel(&mut s).await;
    let attempt = connect(&s, NAME);
    assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::NoGateways));
    assert_eq!(remembered(&s, NAME).await, ("1234".into(), false));
    s.finish().await;
  });
}

/// It can be right for another card. Until a restart it goes to none by itself.
#[test]
fn a_pin_that_a_card_refused_stays_with_an_identity_of_another_card() {
  isolated(
    "a_pin_that_a_card_refused_stays_with_an_identity_of_another_card",
    None,
    || async {
      let mut s = Session::start_text(&look("1234", "pinIncorrect", 0)).await;
      let other = Identity {
        name: "other card".into(),
        cert_id: "02".into(),
        ..remembers("1234")
      };
      s.save(remembers("1234")).await;
      s.save(other.clone()).await;
      let attempt = connect(&s, NAME);
      assert_eq!(outcome(&mut s, attempt).await, Some(FailureKind::PinIncorrect));
      forgotten(&s, NAME).await;

      s.save(Identity { mtu: 1300, ..other }).await;
      assert_eq!(remembered(&s, "other card").await, ("1234".into(), false));
      let attempt = connect(&s, "other card");
      assert_eq!(outcome(&mut s, attempt).await, None, "it asks");
      cancel(&mut s).await;
      assert_eq!(remembered(&s, "other card").await, ("1234".into(), false));
      s.finish().await;
    },
  );
}

#[test]
fn a_typed_pin_that_the_card_refused_goes_to_it_once() {
  isolated("a_typed_pin_that_the_card_refused_goes_to_it_once", None, || async {
    let mut s = Session::start_text(&look("1234", "pinIncorrect", 0)).await;
    let mut card = remembers("");
    card.ask_pin = true;
    s.save(card).await;
    for _ in 0..2 {
      let attempt = connect(&s, NAME);
      assert_eq!(outcome(&mut s, attempt).await, None);
      assert_eq!(answer(&mut s, "1234").await, FailureKind::PinIncorrect);
    }
    s.finish().await;
  });
}
