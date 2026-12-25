//! A smart card on Windows up to the request to the backend: which certificate, the question for the PIN and what is
//! remembered. The certificates are those of the test, never those of the user.
#![cfg(windows)]

#[path = "session_harness.rs"]
mod harness;

use std::time::Duration;

use gp_client_core::Zeroizing;
use gp_client_core::identity::{AuthMethod, Identity, LastCert};
use gp_client_core::protocol::{DisconnectReason, FailureKind, Secret, SecretBytes};
use gp_client_core::session::ChallengeAnswer;
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot};
use harness::{NAME, Session, cards, certificate, identity, isolated, log};
use serde_json::json;

const PIN: &str = "S3cr3t-PIN-4711";

/// A backend that expects a look at the gateway with `der` from the card, for each of them, and has no gateway.
fn looks_with(certificates: &[(&str, &[u8])]) -> String {
  let step = |(container, der): &(&str, &[u8])| {
    let chain = [SecretBytes::new(der.to_vec()).unwrap()];
    let card = json!({ "kind": "smartCard", "container": container, "chain": chain, "pin": PIN });
    let expect = json!({
      "expect": "GPService2.Probe",
      "args": { "request": { "target": { "clientCertificate": card } } },
    });
    let failure = json!({ "kind": { "code": "noGateways" }, "detail": "" });
    let reply = json!({ "reply": { "ok": { "kind": "error", "failure": failure } } });
    format!("{expect}\n{reply}\n")
  };
  certificates.iter().map(step).collect()
}

fn card(container: &str) -> Identity {
  let mut card = identity(AuthMethod::SmartCard);
  card.cert_id = container.to_owned();
  card.pin = Secret::new(PIN);
  card
}

/// What the question shows: the containers, the one chosen before, and whether that of the identity is missing.
fn question(conn: &ConnSnapshot) -> Option<(Vec<String>, Option<String>, bool)> {
  match &conn.challenge {
    Some(Challenge::Pin {
      card,
      module,
      certs,
      preselect,
      missing,
    }) => {
      assert_eq!((card.as_str(), module.as_str()), ("", ""), "Windows has neither");
      let certs = certs.iter().map(|cert| cert.id.clone()).collect();
      Some((certs, preselect.clone(), *missing))
    }
    _ => None,
  }
}

async fn asked(s: &mut Session, certs: &[&str]) -> (Option<String>, bool) {
  let conn = s
    .until("the question for the PIN", |c| {
      question(c).is_some_and(|(shown, ..)| shown == certs)
    })
    .await;
  let (_, preselect, missing) = question(&conn).unwrap();
  (preselect, missing)
}

fn answer(s: &Session, container: &str) {
  s.answer(ChallengeAnswer::Pin {
    pin: Zeroizing::new(PIN.into()),
    cert_uri: container.to_owned(),
  });
}

/// The end of an attempt whose request was as [`looks_with`] expects it.
async fn looked(s: &mut Session) {
  s.ended(
    "the answer of the backend",
    |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == FailureKind::NoGateways),
  )
  .await;
}

#[test]
fn a_remembered_certificate_and_pin_are_used_without_a_question() {
  isolated(
    "a_remembered_certificate_and_pin_are_used_without_a_question",
    None,
    || async {
      let alice = certificate("Alice", 2024);
      cards().insert(&alice, "one");
      let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
      s.save(card("one")).await;
      s.core.connect(NAME);
      looked(&mut s).await;
      assert!(s.seen().iter().all(|c| c.challenge.is_none()), "nothing to ask");
      let stored = s.stored().await;
      assert_eq!((stored.cert_id.as_str(), stored.pin.expose()), ("one", PIN));
      assert!(!log().contains(PIN), "the PIN is in the log");
      s.finish().await;
    },
  );
}

#[test]
fn the_question_remembers_the_certificate_that_was_chosen() {
  isolated(
    "the_question_remembers_the_certificate_that_was_chosen",
    None,
    || async {
      let older = certificate("Alice", 2024);
      cards().insert(&older, "one");
      cards().insert(&certificate("Alice", 2025), "two");
      let mut s = Session::start_text(&looks_with(&[("one", &older)])).await;
      let mut asks = card("");
      asks.pin = Secret::default();
      (asks.ask_cert, asks.ask_pin) = (true, true);
      s.save(asks).await;

      s.core.connect(NAME);
      let first = asked(&mut s, &["two", "one"]).await;
      assert_eq!(first, (Some("two".into()), false), "the newest");
      answer(&s, "one");
      looked(&mut s).await;
      let last = LastCert {
        id: "one".into(),
        manufacturer: String::new(),
      };
      s.stored_until("the last certificate", |i| i.last_cert.as_ref() == Some(&last))
        .await;

      s.core.connect(NAME);
      assert_eq!(asked(&mut s, &["two", "one"]).await, (Some("one".into()), false));
      s.answer(ChallengeAnswer::Cancel);
      s.ended_by_user().await;

      cards().take_out("one");
      s.core.connect(NAME);
      let without = asked(&mut s, &["two"]).await;
      assert_eq!(
        without,
        (None, false),
        "the other card does not get the PIN of this one"
      );
      s.answer(ChallengeAnswer::Cancel);
      s.ended_by_user().await;
      assert!(!log().contains(PIN), "the PIN is in the log");
      s.finish().await;
    },
  );
}

#[test]
fn a_certificate_that_is_gone_is_asked_for_again() {
  isolated("a_certificate_that_is_gone_is_asked_for_again", None, || async {
    cards().insert(&certificate("Bob", 2024), "other");
    let alice = certificate("Alice", 2025);
    let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
    s.save(card("one")).await;
    s.core.connect(NAME);
    let first = asked(&mut s, &["other"]).await;
    assert_eq!(first, (None, true), "the other card does not get the PIN of this one");

    answer(&s, "one");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(question(&s.core.conn().borrow()).is_some(), "still not in the list");

    // The card goes in while the question is open.
    cards().insert(&alice, "one");
    assert_eq!(asked(&mut s, &["one", "other"]).await, (Some("one".into()), false));
    answer(&s, "one");
    looked(&mut s).await;
    let stored = s.stored().await;
    assert_eq!((stored.cert_id.as_str(), stored.last_cert), ("one", None));
    s.finish().await;
  });
}

#[test]
fn a_card_that_is_out_ends_the_attempt_as_on_linux() {
  isolated("a_card_that_is_out_ends_the_attempt_as_on_linux", None, || async {
    let alice = certificate("Alice", 2024);
    cards().insert(&alice, "one");
    cards().insert(&certificate("Bob", 2025), "other");
    let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
    s.save(card("one")).await;
    cards().take_out("one");
    s.core.connect(NAME);
    s.ended(
      "the smart card was removed",
      |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == FailureKind::TokenRemoved),
    )
    .await;
    assert!(s.seen().iter().all(|c| c.challenge.is_none()), "nothing to ask");
    let stored = s.stored().await;
    assert_eq!((stored.cert_id.as_str(), stored.pin.expose()), ("one", PIN));

    cards().put_in("one");
    s.core.connect(NAME);
    looked(&mut s).await;
    s.finish().await;
  });
}

#[test]
fn the_question_waits_for_the_card_of_the_identity() {
  isolated("the_question_waits_for_the_card_of_the_identity", None, || async {
    let alice = certificate("Alice", 2024);
    cards().insert(&alice, "one");
    cards().take_out("one");
    let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
    let mut asks = card("one");
    asks.pin = Secret::default();
    asks.ask_pin = true;
    s.save(asks).await;
    s.core.connect(NAME);
    assert_eq!(asked(&mut s, &[]).await, (None, true), "its card is out");
    cards().put_in("one");
    assert_eq!(asked(&mut s, &["one"]).await, (Some("one".into()), false));
    answer(&s, "one");
    looked(&mut s).await;
    assert_eq!(s.stored().await.cert_id, "one");
    s.finish().await;
  });
}

#[test]
fn a_card_that_goes_out_during_the_question_leaves_nothing_chosen() {
  isolated(
    "a_card_that_goes_out_during_the_question_leaves_nothing_chosen",
    None,
    || async {
      let alice = certificate("Alice", 2025);
      cards().insert(&alice, "one");
      cards().insert(&certificate("Bob", 2024), "other");
      let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
      let mut asks = card("one");
      asks.pin = Secret::default();
      asks.ask_pin = true;
      s.save(asks).await;
      s.core.connect(NAME);
      assert_eq!(asked(&mut s, &["one", "other"]).await, (Some("one".into()), false));
      cards().take_out("one");
      assert_eq!(asked(&mut s, &["other"]).await, (None, true));
      cards().put_in("one");
      assert_eq!(asked(&mut s, &["one", "other"]).await, (Some("one".into()), false));
      answer(&s, "one");
      looked(&mut s).await;
      s.finish().await;
    },
  );
}

#[test]
fn an_identity_of_linux_is_asked_and_stays_as_it_is() {
  isolated("an_identity_of_linux_is_asked_and_stays_as_it_is", None, || async {
    let alice = certificate("Alice", 2024);
    let mut s = Session::start_text(&looks_with(&[("one", &alice)])).await;
    let mut linux = card("01");
    linux.cert_manufacturer = "piv_II".into();
    linux.module_path = "/usr/lib64/opensc-pkcs11.so".into();
    s.save(linux.clone()).await;
    s.core.connect(NAME);
    assert_eq!(asked(&mut s, &[]).await, (None, true), "an empty list");
    cards().insert(&alice, "one");
    assert_eq!(asked(&mut s, &["one"]).await, (Some("one".into()), true));
    answer(&s, "one");
    looked(&mut s).await;
    let stored = s.stored_until("the last certificate", |i| i.last_cert.is_some()).await;
    assert_eq!(stored.last_cert.as_ref().unwrap().id, "one");
    assert_eq!(
      (
        &stored.cert_id,
        &stored.cert_manufacturer,
        &stored.module_path,
        &stored.pin
      ),
      (&linux.cert_id, &linux.cert_manufacturer, &linux.module_path, &linux.pin)
    );

    s.core.connect(NAME);
    assert_eq!(asked(&mut s, &["one"]).await, (Some("one".into()), true));
    s.answer(ChallengeAnswer::Cancel);
    s.ended_by_user().await;
    s.finish().await;
  });
}
