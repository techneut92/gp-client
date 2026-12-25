use rcgen::{
  BasicConstraints, CertificateParams, CertifiedIssuer, DnType, DnValue, ExtendedKeyUsagePurpose, IsCa, KeyPair,
  KeyUsagePurpose, SerialNumber, date_time_ymd,
};

use super::test_cards::TestCards;
use super::*;

const CARD: &str = "Microsoft Smart Card Key Storage Provider";

fn params(name: &str) -> CertificateParams {
  let mut params = CertificateParams::default();
  params.distinguished_name = rcgen::DistinguishedName::new();
  params
    .distinguished_name
    .push(DnType::CommonName, DnValue::Utf8String(name.to_owned()));
  params.not_before = date_time_ymd(2020, 1, 1);
  params.not_after = date_time_ymd(2090, 6, 1);
  params
}

fn authority(name: &str) -> CertificateParams {
  let mut params = params(name);
  params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
  params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
  params
}

fn root(name: &str) -> CertifiedIssuer<'static, KeyPair> {
  CertifiedIssuer::self_signed(authority(name), KeyPair::generate().unwrap()).unwrap()
}

fn der(params: &CertificateParams, issuer: &CertifiedIssuer<'_, KeyPair>) -> Vec<u8> {
  params
    .signed_by(&KeyPair::generate().unwrap(), issuer)
    .unwrap()
    .der()
    .to_vec()
}

fn listed(cards: &TestCards) -> Vec<CertInfo> {
  Cards::Test(cards.clone()).list().unwrap()
}

fn found(cards: &TestCards, container: &str) -> Option<CardCertificate> {
  match Cards::Test(cards.clone()).find(container).unwrap() {
    Found::Card(card) => Some(card),
    Found::NoCard => panic!("the card is there"),
    Found::Unlisted => None,
  }
}

#[test]
fn only_what_can_sign_in_from_a_card_is_listed() {
  let ca = root("Example CA");
  let current = params("Alice");
  let used_for = |use_: ExtendedKeyUsagePurpose| {
    let mut params = params("Alice");
    params.extended_key_usages = vec![use_];
    params
  };
  let expired = {
    let mut params = params("Alice");
    params.not_after = date_time_ymd(2021, 1, 1);
    params
  };
  let early = {
    let mut params = params("Alice");
    params.not_before = date_time_ymd(2089, 1, 1);
    params
  };
  for (what, params, key, shown) in [
    ("the provider for cards", &current, Some((CARD, "one")), true),
    (
      "the old provider for cards",
      &current,
      Some(("Microsoft Base Smart Card Crypto Provider", "one")),
      true,
    ),
    (
      "for clients",
      &used_for(ExtendedKeyUsagePurpose::ClientAuth),
      Some((CARD, "one")),
      true,
    ),
    (
      "for any use",
      &used_for(ExtendedKeyUsagePurpose::Any),
      Some((CARD, "one")),
      true,
    ),
    (
      "for servers",
      &used_for(ExtendedKeyUsagePurpose::ServerAuth),
      Some((CARD, "one")),
      false,
    ),
    ("without a key", &current, None, false),
    (
      "with its key in software",
      &current,
      Some(("Microsoft Software Key Storage Provider", "one")),
      false,
    ),
    ("expired", &expired, Some((CARD, "one")), false),
    ("not valid yet", &early, Some((CARD, "one")), false),
  ] {
    let cards = TestCards::default();
    cards.place(&der(params, &ca), key);
    let uris: Vec<String> = listed(&cards).into_iter().map(|cert| cert.uri()).collect();
    assert_eq!(uris, if shown { vec!["one"] } else { vec![] }, "{what}");
    assert_eq!(found(&cards, "one").is_some(), shown, "{what}");
  }
}

#[test]
fn a_certificate_is_listed_while_its_card_is_there() {
  let ca = root("Example CA");
  let cards = TestCards::default();
  for container in ["one", "two"] {
    let mut params = params("Alice");
    params.serial_number = Some(SerialNumber::from(1_u64));
    cards.insert(&der(&params, &ca), container);
  }
  cards.take_out("one");
  let left = listed(&cards);
  assert_eq!(left.iter().map(|cert| cert.id.as_str()).collect::<Vec<_>>(), ["two"]);
  assert_eq!(left[0].serial, "", "there is no other to tell it from");
  let find = |container| Cards::Test(cards.clone()).find(container).unwrap();
  assert!(matches!(find("one"), Found::NoCard));
  assert!(matches!(find("two"), Found::Card(_)));
  cards.put_in("one");
  assert_eq!(listed(&cards).len(), 2);
  assert!(matches!(find("one"), Found::Card(_)));
}

#[test]
fn names_and_dates_are_as_people_write_them() {
  let ca = root("Example \"Staff\" CA, North");
  let cards = TestCards::default();
  cards.insert(&der(&params("Jansen, A. (Alice) \"Ali\", CN=x"), &ca), "one");
  let nameless = {
    let mut params = params("");
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
      .distinguished_name
      .push(DnType::OrganizationName, DnValue::Utf8String("Example".to_owned()));
    params.not_before = date_time_ymd(2019, 1, 1);
    params
  };
  cards.insert(&der(&nameless, &ca), "two");
  let found = listed(&cards);
  assert_eq!(found[0].cn(), "Jansen, A. (Alice) \"Ali\", CN=x");
  assert_eq!(found[0].issuer, "Example \"Staff\" CA, North");
  assert_eq!(found[0].expiry, "2090-06-01");
  assert_eq!((found[0].id.as_str(), found[0].manufacturer.as_str()), ("one", ""));
  assert_eq!(found[0].serial, "", "the two are not alike");
  assert_eq!(found[1].cn(), "Example");
}

#[test]
fn a_renewed_certificate_takes_the_place_of_the_old_one() {
  let ca = root("Example CA");
  let cards = TestCards::default();
  let renewed = {
    let mut params = params("renewed");
    params.not_before = date_time_ymd(2024, 1, 1);
    params
  };
  let gone = {
    let mut params = params("newest, but expired");
    params.not_before = date_time_ymd(2025, 1, 1);
    params.not_after = date_time_ymd(2025, 2, 1);
    params
  };
  let renewed = der(&renewed, &ca);
  cards.insert(&der(&params("old"), &ca), "one");
  cards.insert(&der(&params("other"), &ca), "two");
  cards.insert(&renewed, "one");
  cards.insert(&der(&gone, &ca), "one");
  let names: Vec<_> = listed(&cards).into_iter().map(|cert| (cert.id, cert.name)).collect();
  assert_eq!(
    names,
    [("one".into(), "renewed".into()), ("two".into(), "other".into())],
    "the newest first"
  );
  assert_eq!(found(&cards, "one").unwrap().chain[0], renewed);
}

#[test]
fn certificates_that_look_the_same_get_their_number() {
  let ca = root("Example CA");
  let cards = TestCards::default();
  for (container, serial) in [("one", 0x5f02_u64), ("two", 0x5f03)] {
    let mut params = params("Alice");
    params.serial_number = Some(SerialNumber::from(serial));
    cards.insert(&der(&params, &ca), container);
  }
  cards.insert(&der(&params("Bob"), &ca), "three");
  let numbers: Vec<_> = listed(&cards).into_iter().map(|cert| (cert.id, cert.serial)).collect();
  let number = |id: &str, serial: &str| (id.to_owned(), serial.to_owned());
  assert_eq!(
    numbers,
    [number("one", "5f02"), number("three", ""), number("two", "5f03")]
  );
}

#[test]
fn the_chain_goes_up_to_the_root_without_it() {
  let top = root("Example Root");
  let between = CertifiedIssuer::signed_by(authority("Example CA"), KeyPair::generate().unwrap(), &top).unwrap();
  // The same name and another key, so it did not sign the certificate.
  let namesake = CertifiedIssuer::signed_by(authority("Example CA"), KeyPair::generate().unwrap(), &top).unwrap();
  let leaf = der(&params("Alice"), &between);
  let chain = |authorities: &[&[u8]]| {
    let cards = TestCards::default();
    cards.insert(&leaf, "one");
    for authority in authorities {
      cards.place(authority, None);
    }
    found(&cards, "one").unwrap().chain
  };
  let full = [leaf.clone(), between.der().to_vec()];
  assert_eq!(chain(&[namesake.der(), top.der(), between.der()]), full);
  assert_eq!(chain(&[between.der()]), full);
  assert_eq!(chain(&[namesake.der(), top.der()]), std::slice::from_ref(&leaf));
  assert_eq!(chain(&[]), std::slice::from_ref(&leaf));
}
