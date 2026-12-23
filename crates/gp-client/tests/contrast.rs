//! The contrast test of design 7.6: every (text, surface) pair of `theme::usage::ALL` meets its WCAG
//! 2.x minimum, or `contrast-exceptions.toml` lists it with the ratio 1.6.1 has. An exception may not
//! get lower, a new pair below its minimum fails, and an exception the pair no longer needs fails.
//!
//! Both designs are checked on each system, whichever one it draws. An exception holds in the full
//! design, and in the compact one only where it says so, so that a grey of the compact design cannot
//! hide behind what 1.6.1 was allowed.

#![allow(
  dead_code,
  reason = "the theme modules are compiled here for their colour pairs only"
)]

#[path = "../src/theme/tokens.rs"]
mod tokens;
#[path = "../src/theme/usage.rs"]
mod usage;

use std::collections::BTreeMap;

use gpui_kit::Rgba;
use serde::Deserialize;

const EXCEPTIONS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/contrast-exceptions.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
  usage: String,
  ratio: f32,
  reason: String,
  /// The compact design needs it too.
  #[serde(default)]
  compact: bool,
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

/// The text colour of a pair in the design asked for: a grey changes, every other colour is the same.
fn in_design(text: Rgba, compact: bool) -> Rgba {
  let drawn = |(full, light): (Rgba, Rgba)| if tokens::COMPACT { light } else { full };
  let grey = tokens::TEXT_GREYS.into_iter().find(|grey| drawn(*grey) == text);
  grey.map_or(text, |(full, light)| if compact { light } else { full })
}

/// No text of the compact design is large for WCAG: its titles are 16.75 px.
fn minimum(size: usage::Size, compact: bool) -> f32 {
  match size {
    usage::Size::Large if compact => usage::minimum(usage::Size::Normal),
    size => usage::minimum(size),
  }
}

#[test]
fn every_colour_pair_meets_its_minimum_or_keeps_its_1_6_1_ratio() {
  let text = std::fs::read_to_string(EXCEPTIONS).expect("the exceptions file exists");
  let exceptions: Exceptions = toml::from_str(&text).expect("the exceptions file parses");
  let mut problems = Vec::new();
  let mut missing = String::new();
  for compact in [false, true] {
    let design = if compact { "compact" } else { "full" };
    let mut listed = BTreeMap::new();
    for e in exceptions.exception.iter().filter(|e| e.compact || !compact) {
      assert!(!e.reason.trim().is_empty(), "{}: an exception needs a reason", e.usage);
      assert!(
        listed.insert(e.usage.as_str(), e).is_none(),
        "{} is listed twice",
        e.usage
      );
    }
    let mut names = BTreeMap::new();
    for pair in usage::ALL {
      assert!(names.insert(pair.name, ()).is_none(), "{} is in ALL twice", pair.name);
      let ratio = usage::contrast(in_design(pair.text, compact), pair.surface);
      let minimum = minimum(pair.size, compact);
      let name = format!("{design}: {}", pair.name);
      match (ratio >= minimum, listed.remove(pair.name)) {
        (true, None) => {}
        (true, Some(_)) => problems.push(format!("{name}: {ratio:.2}:1 meets {minimum}:1, remove its exception")),
        (false, Some(e)) if hundredths(ratio) < hundredths(e.ratio) => {
          problems.push(format!("{name}: {ratio:.2}:1 is below its recorded {:.2}:1", e.ratio));
        }
        (false, Some(_)) => {}
        (false, None) => {
          problems.push(format!("{name}: {ratio:.2}:1 is below {minimum}:1"));
          missing.push_str(&format!(
            "[[exception]]\nusage = \"{}\"\nratio = {ratio:.2}\nreason = \"1.6.1 look, owner rule\"\n{}\n",
            pair.name,
            if compact { "compact = true\n" } else { "" }
          ));
        }
      }
    }
    for name in listed.keys() {
      problems.push(format!("{name}: an exception for a pair that is not in ALL"));
    }
  }
  assert!(
    problems.is_empty(),
    "{}\n\nA pair below its minimum that keeps the 1.6.1 look needs the owner's approval and an entry:\n\n{missing}",
    problems.join("\n")
  );
}

/// The greys were lightened for the small texts, so none of them may need an exception.
#[test]
fn every_text_grey_meets_its_minimum_in_the_compact_design() {
  let pairs = usage::ALL.iter().map(|pair| (pair, in_design(pair.text, true)));
  let greys: Vec<_> = pairs
    .filter(|(_, text)| tokens::TEXT_GREYS.iter().any(|(_, light)| light == text))
    .collect();
  assert!(greys.len() > 30, "{} pairs use a grey", greys.len());
  for (pair, text) in greys {
    let ratio = usage::contrast(text, pair.surface);
    assert!(ratio >= minimum(pair.size, true), "{}: {ratio:.2}:1", pair.name);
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
