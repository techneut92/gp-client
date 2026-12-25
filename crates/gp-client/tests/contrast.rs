//! The contrast test of design 7.6: every (text, surface) pair of `theme::usage::ALL` meets its WCAG
//! 2.x minimum, or `contrast-exceptions.toml` lists it with the ratio 1.6.1 has. An exception may not
//! get lower, a new pair below its minimum fails, and an exception the pair no longer needs fails.

#![allow(
  dead_code,
  reason = "the theme modules are compiled here for their colour pairs only"
)]

#[path = "../src/theme/tokens.rs"]
mod tokens;
#[path = "../src/theme/usage.rs"]
mod usage;

use std::collections::BTreeMap;

use serde::Deserialize;

const EXCEPTIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/contrast-exceptions.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
  usage: String,
  ratio: f32,
  reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exceptions {
  #[serde(default)]
  exception: Vec<Exception>,
}

/// Ratios are recorded and compared at two decimals, as WCAG tools show them.
fn hundredths(ratio: f32) -> i32 {
  (ratio * 100.0).round() as i32
}

/// No text is taken as large: the largest title is 16.75 px on Windows, which is not large for WCAG.
fn minimum(size: usage::Size) -> f32 {
  match size {
    usage::Size::Large => usage::minimum(usage::Size::Normal),
    size => usage::minimum(size),
  }
}

#[test]
fn every_colour_pair_meets_its_minimum_or_keeps_its_1_6_1_ratio() {
  let text = std::fs::read_to_string(EXCEPTIONS).expect("the exceptions file exists");
  let exceptions: Exceptions = toml::from_str(&text).expect("the exceptions file parses");
  let mut problems = Vec::new();
  let mut missing = String::new();
  let mut listed = BTreeMap::new();
  for e in &exceptions.exception {
    assert!(!e.reason.trim().is_empty(), "{}: an exception needs a reason", e.usage);
    assert!(
      listed.insert(e.usage.as_str(), e).is_none(),
      "{} is listed twice",
      e.usage
    );
  }
  let mut names = BTreeMap::new();
  for pair in usage::ALL {
    let name = pair.name;
    assert!(names.insert(name, ()).is_none(), "{name} is in ALL twice");
    let ratio = usage::contrast(pair.text, pair.surface);
    let minimum = minimum(pair.size);
    match (ratio >= minimum, listed.remove(name)) {
      (true, None) => {}
      (true, Some(_)) => problems.push(format!("{name}: {ratio:.2}:1 meets {minimum}:1, remove its exception")),
      (false, Some(e)) if hundredths(ratio) < hundredths(e.ratio) => {
        problems.push(format!("{name}: {ratio:.2}:1 is below its recorded {:.2}:1", e.ratio));
      }
      (false, Some(_)) => {}
      (false, None) => {
        problems.push(format!("{name}: {ratio:.2}:1 is below {minimum}:1"));
        missing.push_str(&format!(
          "[[exception]]\nusage = \"{name}\"\nratio = {ratio:.2}\nreason = \"1.6.1 look, owner rule\"\n\n"
        ));
      }
    }
  }
  for name in listed.keys() {
    problems.push(format!("{name}: an exception for a pair that is not in ALL"));
  }
  assert!(
    problems.is_empty(),
    "{}\n\nA pair below its minimum that keeps the 1.6.1 look needs the owner's approval and an entry:\n\n{missing}",
    problems.join("\n")
  );
}

/// The greys were lightened for the small texts, so none of them may need an exception.
#[test]
fn every_text_grey_meets_its_minimum() {
  let greys: Vec<_> = usage::ALL
    .iter()
    .filter(|pair| tokens::TEXT_GREYS.contains(&pair.text))
    .collect();
  assert!(greys.len() > 30, "{} pairs use a grey", greys.len());
  for pair in greys {
    let ratio = usage::contrast(pair.text, pair.surface);
    assert!(ratio >= minimum(pair.size), "{}: {ratio:.2}:1", pair.name);
  }
}

#[test]
fn the_ratio_follows_wcag() {
  let black = tokens::hex(0x000000);
  let white = tokens::hex(0xffffff);
  assert_eq!(hundredths(usage::contrast(black, white)), 2100);
  assert_eq!(hundredths(usage::contrast(white, black)), 2100);
  assert_eq!(hundredths(usage::contrast(tokens::hex(0x767676), white)), 454);
  assert_eq!(usage::minimum(usage::Size::Normal), 4.5);
  assert_eq!(usage::minimum(usage::Size::Large), 3.0);
  assert_eq!(usage::minimum(usage::Size::Boundary), 3.0);
}
