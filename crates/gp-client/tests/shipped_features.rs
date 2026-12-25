//! What only tests and developers may have, such as another program than the service at the other end of the
//! pipe, is in no release build. A release is built with `cargo build --release` and names no features.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// Lets core talk to any program of the same user, among others.
const TEST_FEATURE: &str = "test-support";

/// The packages of the workspace as their manifests describe them. Without the dependencies, cargo leaves the
/// lock file as it is.
fn packages() -> Vec<Value> {
  let output = Command::new(env!("CARGO"))
    .args(["metadata", "--no-deps", "--offline", "--format-version", "1"])
    .current_dir(env!("CARGO_MANIFEST_DIR"))
    .output()
    .unwrap();
  assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
  let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
  metadata["packages"].as_array().unwrap().clone()
}

/// Whether the features that `package` asks of a dependency hold that of the tests, by the kind of dependency.
fn asks_for_it(package: &Value, tests: bool) -> bool {
  package["dependencies"].as_array().unwrap().iter().any(|dependency| {
    let features = dependency["features"].as_array().unwrap();
    (dependency["kind"] == "dev") == tests && features.iter().any(|feature| feature == TEST_FEATURE)
  })
}

#[test]
fn a_build_without_features_has_none_of_the_tests() {
  let packages = packages();
  for package in &packages {
    let name = &package["name"];
    assert!(
      package["features"].get("default").is_none(),
      "{name} has default features"
    );
    assert!(!asks_for_it(package, false), "{name} ships {TEST_FEATURE}");
  }
  // The names above are the ones cargo prints: the tests ask for the feature, and core has it.
  assert!(packages.iter().any(|package| asks_for_it(package, true)));
  let core = packages
    .iter()
    .find(|package| package["name"] == "gp-client-core")
    .unwrap();
  assert!(core["features"].get(TEST_FEATURE).is_some());
}

/// `--pipe` and what it trusts are there with `debug_assertions` only.
#[test]
fn a_release_build_has_no_debug_assertions() {
  let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
  let manifest: toml::Table = std::fs::read_to_string(manifest).unwrap().parse().unwrap();
  let release = manifest["profile"]["release"].as_table().unwrap();
  assert!(!release.contains_key("debug-assertions") && !release.contains_key("package"));
}
