//! A smart card on Windows up to the request to the backend: which certificate, the question for the PIN and what is
//! remembered. The certificates are those of the test, never those of the user.
#![cfg(windows)]

#[path = "session_harness.rs"]
mod harness;

use std::time::Duration;

use gp_client_core::Zeroizing;
use gp_client_core::identity::{AuthMethod, Identity, LastCert};
use gp_client_core::protocol::{DisconnectReason, FailureKind, Secret};
use gp_client_core::session::ChallengeAnswer;
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot};
use harness::{NAME, Session, cards, identity, isolated, log};
use rcgen::{CertificateParams, DnType, KeyPair, date_time_ymd};

const NOTHING: &str = "// no steps";
const PIN: &str = "S3cr3t-PIN-4711";

/// A certificate that signed itself, valid from the start of `year`.
fn certificate(name: &str, year: i32) -> Vec<u8> {
  let mut params = CertificateParams::default();
  params.distinguished_name = rcgen::DistinguishedName::new();
  params.distinguished_name.push(DnType::CommonName, name);
  params.not_before = date_time_ymd(year, 1, 1);
  params.not_after = date_time_ymd(2090, 1, 1);
  params
    .self_signed(&KeyPair::generate().unwrap())
    .unwrap()
    .der()
    .to_vec()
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

/// As far as an attempt goes until the protocol has a kind for these certificates.
async fn ended_at_the_request(s: &mut Session) {
  s.ended("a request that cannot be made", |reason| {
    matches!(reason, DisconnectReason::Failed { failure }
      if failure.kind == FailureKind::Internal && failure.detail.contains("smart card on Windows yet"))
  })
  .await;
}

#[test]
fn a_remembered_certificate_and_pin_are_used_without_a_question() {
  isolated(
    "a_remembered_certificate_and_pin_are_used_without_a_question",
    None,
    || async {
      cards().insert(&certificate("Alice", 2024), "one");
      let mut s = Session::start_text(NOTHING).await;
      s.save(card("one")).await;
      s.core.connect(NAME);
      ended_at_the_request(&mut s).await;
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
      cards().insert(&certificate("Alice", 2024), "one");
      cards().insert(&certificate("Alice", 2025), "two");
      let mut s = Session::start_text(NOTHING).await;
      let mut asks = card("");
      asks.pin = Secret::default();
      (asks.ask_cert, asks.ask_pin) = (true, true);
      s.save(asks).await;

      s.core.connect(NAME);
      let first = asked(&mut s, &["two", "one"]).await;
      assert_eq!(first, (Some("two".into()), false), "the newest");
      answer(&s, "one");
      ended_at_the_request(&mut s).await;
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
      assert!(!log().contains(PIN), "the PIN is in the log");
      s.finish().await;
    },
  );
}

#[test]
fn a_certificate_that_is_gone_is_asked_for_again() {
  isolated("a_certificate_that_is_gone_is_asked_for_again", None, || async {
    cards().insert(&certificate("Bob", 2024), "other");
    let mut s = Session::start_text(NOTHING).await;
    s.save(card("one")).await;
    s.core.connect(NAME);
    assert_eq!(asked(&mut s, &["other"]).await, (Some("other".into()), true));

    answer(&s, "one");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(question(&s.core.conn().borrow()).is_some(), "still not in the list");

    // The card goes in while the question is open.
    cards().insert(&certificate("Alice", 2025), "one");
    assert_eq!(asked(&mut s, &["one", "other"]).await, (Some("one".into()), false));
    answer(&s, "one");
    ended_at_the_request(&mut s).await;
    let stored = s.stored().await;
    assert_eq!((stored.cert_id.as_str(), stored.last_cert), ("one", None));
    s.finish().await;
  });
}

#[test]
fn an_identity_of_linux_is_asked_and_stays_as_it_is() {
  isolated("an_identity_of_linux_is_asked_and_stays_as_it_is", None, || async {
    let mut s = Session::start_text(NOTHING).await;
    let mut linux = card("01");
    linux.cert_manufacturer = "piv_II".into();
    linux.module_path = "/usr/lib64/opensc-pkcs11.so".into();
    s.save(linux.clone()).await;
    s.core.connect(NAME);
    assert_eq!(asked(&mut s, &[]).await, (None, true), "an empty list");
    cards().insert(&certificate("Alice", 2024), "one");
    assert_eq!(asked(&mut s, &["one"]).await, (Some("one".into()), true));
    answer(&s, "one");
    ended_at_the_request(&mut s).await;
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
