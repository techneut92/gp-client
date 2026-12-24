use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gp_mock_service::fake_sso::Script;
use gp_mock_service::{Blackhole, Scenario};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};

fn files(dir: &str) -> Vec<PathBuf> {
  let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
  let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
    .unwrap()
    .map(|entry| entry.unwrap().path())
    .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
    .collect();
  files.sort();
  files
}

fn stem(path: &Path) -> String {
  path.file_stem().unwrap().to_string_lossy().into_owned()
}

/// The JSON lines of a scenario with their 1-based numbers, without blank and `//` lines.
fn lines(path: &Path) -> Vec<(usize, Value)> {
  std::fs::read_to_string(path)
    .unwrap()
    .lines()
    .enumerate()
    .map(|(index, line)| (index + 1, line.trim()))
    .filter(|(_, line)| !line.is_empty() && !line.starts_with("//"))
    .map(|(number, line)| (number, serde_json::from_str(line).unwrap()))
    .collect()
}

#[test]
fn every_scenario_loads() {
  let scenarios = files("scenarios");
  assert!(scenarios.len() > 23, "{scenarios:?}");
  for path in &scenarios {
    if let Err(err) = Scenario::load(path, &[]) {
      panic!("{}: {err}", path.display());
    }
  }
}

#[test]
fn every_fake_helper_script_loads() {
  let scripts = files("scenarios/sso");
  assert!(!scripts.is_empty());
  for path in &scripts {
    if let Err(err) = Script::load(path) {
      panic!("{}: {err}", path.display());
    }
  }
}

#[test]
fn every_scenario_of_the_design_has_a_file() {
  let stems: Vec<String> = files("scenarios").iter().map(|path| stem(path)).collect();
  // 10 was a sign-in kept for later connections, which the app no longer has.
  for number in (1..=23).filter(|&number| number != 10) {
    let prefix = format!("{number:02}");
    assert!(
      stems.iter().any(|stem| stem.starts_with(&prefix)),
      "no scenario file for scenario {number}"
    );
  }
}

#[test]
fn the_readme_names_every_file() {
  let readme = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
  let named = files("scenarios")
    .into_iter()
    .map(|path| format!("{}.jsonl", stem(&path)))
    .chain(
      files("scenarios/sso")
        .into_iter()
        .map(|path| format!("sso/{}.jsonl", stem(&path))),
    );
  for name in named {
    assert!(
      readme.contains(&format!("`{name}`")),
      "README.md does not name `{name}`"
    );
  }
}

/// Every value of `key` anywhere in `value`.
fn values_of<'a>(value: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
  match value {
    Value::Object(map) => {
      for (name, item) in map {
        if name == key {
          out.push(item);
        }
        values_of(item, key, out);
      }
    }
    Value::Array(items) => items.iter().for_each(|item| values_of(item, key, out)),
    _ => {}
  }
}

/// The backend computes these once, so every emit of one attempt carries the same value: a scenario
/// takes it from a clock variable, bound at its first use, and not from `${now..}` again in each emit.
#[test]
fn timestamps_keep_their_value_within_an_attempt() {
  for path in files("scenarios") {
    // (attempt, field) -> (line, raw value) of the first emit that carries it.
    let mut seen: BTreeMap<(String, &str), (usize, String)> = BTreeMap::new();
    for (number, object) in lines(&path) {
      if object.get("restart").is_some() {
        seen.clear();
      }
      let Some(emit) = object.get("emit") else { continue };
      let attempt = emit["attempt"].to_string();
      for field in ["establishedAt", "expiresAt", "givesUpAt"] {
        let mut found = Vec::new();
        values_of(emit, field, &mut found);
        for raw in found.into_iter().filter_map(Value::as_str) {
          let at = format!("{}:{number}", path.display());
          match seen.get(&(attempt.clone(), field)) {
            None => {
              seen.insert((attempt.clone(), field), (number, raw.to_owned()));
            }
            Some((first, _)) if raw.starts_with("${now") => panic!(
              "{at}: `{field}` of attempt {attempt} resolves `{raw}` again (first on line {first}); use a clock variable"
            ),
            Some((first, earlier)) if field == "establishedAt" && earlier != raw => {
              panic!("{at}: `establishedAt` of attempt {attempt} is `{raw}`, on line {first} `{earlier}`")
            }
            Some(_) => {}
          }
        }
      }
    }
  }
}

/// Design 7.4 item 7: the gateways of scenario 7 are local, so whether one answers never depends on the
/// network. The defaults are loopback addresses, and with the test's two listeners and a `Blackhole`
/// the listeners answer at once while the blackhole is still silent after the 3 s ping timeout, or on
/// Windows for more than a second, until its refusal.
#[tokio::test]
async fn scenario_7_gateways_are_local_and_the_blackhole_never_answers() {
  const PING_TIMEOUT: Duration = Duration::from_secs(3);
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios/07-gateway-select.jsonl");
  let defaults = lines(&path)
    .into_iter()
    .find_map(|(_, object)| object.get("vars").cloned())
    .unwrap();
  for (name, value) in defaults.as_object().unwrap() {
    let address: SocketAddr = value.as_str().unwrap().parse().unwrap();
    assert!(
      address.ip().is_loopback(),
      "{name} = {address} answers or not depending on the network"
    );
  }
  let listeners = [
    TcpListener::bind("127.0.0.1:0").await.unwrap(),
    TcpListener::bind("127.0.0.1:0").await.unwrap(),
  ];
  let blackhole = Blackhole::bind().await.unwrap();
  let vars: Vec<(String, String)> = [
    ("GW1", listeners[0].local_addr().unwrap()),
    ("GW2", listeners[1].local_addr().unwrap()),
    ("GW3", blackhole.address()),
  ]
  .into_iter()
  .map(|(name, address)| (name.to_owned(), address.to_string()))
  .collect();
  Scenario::load(&path, &vars).unwrap();
  for listener in &listeners {
    tokio::time::timeout(PING_TIMEOUT, TcpStream::connect(listener.local_addr().unwrap()))
      .await
      .expect("a listener did not answer")
      .unwrap();
  }
  let limit = if cfg!(windows) {
    Duration::from_secs(1)
  } else {
    PING_TIMEOUT + Duration::from_millis(500)
  };
  let mut connect = std::pin::pin!(TcpStream::connect(blackhole.address()));
  let silent = tokio::time::timeout(limit, &mut connect).await;
  assert!(silent.is_err(), "the blackhole answered: {silent:?}");
  if cfg!(windows) {
    let end = tokio::time::timeout(PING_TIMEOUT, connect).await;
    assert!(!matches!(end, Ok(Ok(_))), "the blackhole took the connection");
  }
}

/// Whether a string in `value` uses the variable `name`.
fn uses(value: &Value, name: &str) -> bool {
  match value {
    Value::String(text) => ["}", "+", "-"]
      .iter()
      .any(|end| text.contains(&format!("${{{name}{end}"))),
    Value::Array(items) => items.iter().any(|item| uses(item, name)),
    Value::Object(map) => map.values().any(|item| uses(item, name)),
    _ => false,
  }
}

/// Design 3.7: after a connect with `autoExtendSession`, the backend starts the extension itself when the
/// warning falls due, `priorSecs` before `expiresAt`. `expiresAt` counts whole seconds from the step that
/// first uses it, so an `inProgress` that comes `expiresAt - now - priorSecs` after that step arrives at
/// the warning time or less than a second after it, never before: the core sees the warning time pass
/// with `extension: none`.
#[test]
fn automatic_extensions_start_when_the_warning_falls_due() {
  let mut checked = 0;
  for path in files("scenarios") {
    let lines = lines(&path);
    let vars = lines
      .iter()
      .find_map(|(_, object)| object.get("vars").cloned())
      .unwrap_or_default();
    // attempt -> whether its ConnectAuth asked for automatic extension
    let mut auto: BTreeMap<u64, bool> = BTreeMap::new();
    let mut connect: Option<bool> = None;
    let mut asked = false;
    for (index, (number, object)) in lines.iter().enumerate() {
      let at = format!("{}:{number}", path.display());
      match object.get("expect").and_then(Value::as_str) {
        Some("GPService2.ConnectAuth") => {
          connect = Some(object["args"]["request"]["tunnel"]["autoExtendSession"] == true);
        }
        Some("GPService2.ExtendSession") => asked = true,
        _ => {}
      }
      if let Some(reply) = object.get("reply")
        && let Some(flag) = connect.take()
        && let Some(attempt) = reply["ok"].as_u64()
      {
        auto.insert(attempt, flag);
      }
      let Some(emit) = object.get("emit") else { continue };
      let requested = std::mem::take(&mut asked);
      let session = &emit["state"]["info"]["session"];
      if requested || session["extension"]["kind"] != "inProgress" {
        continue;
      }
      let attempt = emit["attempt"].as_u64().unwrap();
      assert_eq!(
        auto.get(&attempt),
        Some(&true),
        "{at}: attempt {attempt} extends by itself, but its ConnectAuth did not ask for autoExtendSession"
      );
      let expires = session["expiresAt"].as_str().unwrap_or_default();
      let name = expires
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or_else(|| panic!("{at}: `expiresAt` is not a clock variable: {expires}"));
      let offset: u64 = vars[name]
        .as_str()
        .and_then(|value| value.strip_prefix("${now+")?.strip_suffix('}')?.parse().ok())
        .unwrap_or_else(|| panic!("{at}: `{name}` is not `${{now+N}}`"));
      let lead = offset
        - session["lifetimeWarning"]["priorSecs"]
          .as_u64()
          .unwrap_or_else(|| panic!("{at}: no `lifetimeWarning.priorSecs`"));
      let bound = lines.iter().position(|(_, object)| uses(object, name)).unwrap();
      let mut elapsed = 0;
      for (between, object) in &lines[bound + 1..=index] {
        assert!(
          object.get("expect").is_none() && object.get("restart").is_none(),
          "{at}: line {between} makes the time to the extension depend on the client"
        );
        elapsed += object.get("afterMs").and_then(Value::as_u64).unwrap_or(0);
      }
      assert_eq!(
        elapsed,
        lead * 1000,
        "{at}: `inProgress` comes {elapsed} ms after line {}, which binds `{name}`; the warning falls due {lead} s after it",
        lines[bound].0
      );
      checked += 1;
    }
  }
  assert!(checked > 0, "no scenario extends a session by itself");
}

/// Design 2.5: a SAML request is never used for two launches. Every SAML request a scenario serves is
/// new and carries the canary, so a test can tell from `request.samlRequest` in the record of each helper
/// launch which one it used.
#[test]
fn no_scenario_serves_a_saml_request_twice() {
  for path in files("scenarios") {
    let mut served: BTreeMap<String, usize> = BTreeMap::new();
    for (number, object) in lines(&path) {
      let mut found = Vec::new();
      values_of(&object, "samlRequest", &mut found);
      for request in found.into_iter().map(|value| value.as_str().unwrap().to_owned()) {
        let at = format!("{}:{number}", path.display());
        assert!(
          request.contains("saml-request-SENTINEL"),
          "{at}: no canary in {request}"
        );
        if let Some(first) = served.insert(request.clone(), number) {
          panic!("{at}: the SAML request of line {first} again: {request}");
        }
      }
    }
  }
}

/// Where a cancel lands: the footer step of design 1.5 for a backend state, else the state's kind.
fn cancelled_in(emit: &Value, answer_in_flight: bool) -> String {
  let state = &emit["state"];
  let trying = !state.get("trying").is_none_or(Value::is_null);
  let step = match (state["kind"].as_str().unwrap(), state["step"].as_str()) {
    ("authenticating", Some("prelogin")) => "CheckingPortal",
    ("authenticating", Some("portalConfig")) => "GettingGateways",
    ("authenticating" | "connecting", _) if trying => "TryingGateway",
    ("authenticating", Some("gatewayLogin")) => "SigningInToGateway",
    ("connecting", _) => "BringingUpTunnel",
    ("authRequired", _) if state["promptKind"] == "password" && answer_in_flight => {
      "SigningInToGateway with the stored password in flight"
    }
    (kind, _) => kind,
  };
  step.to_owned()
}

/// Design 7.4 item 11: a cancel in each backend phase and step.
#[test]
fn scenario_11_cancels_in_every_backend_step_and_phase() {
  let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios/11c-cancel-backend-phases.jsonl");
  let (mut state, mut previous) = (Value::Null, String::new());
  let mut cancelled = BTreeSet::new();
  for (_, object) in lines(&path) {
    if let Some(emit) = object.get("emit") {
      state = emit.clone();
    }
    if let Some(member) = object.get("expect").and_then(Value::as_str) {
      if member == "GPService2.Disconnect" {
        cancelled.insert(cancelled_in(&state, previous == "GPService2.Answer"));
      }
      member.clone_into(&mut previous);
    }
  }
  for wanted in [
    "CheckingPortal",
    "GettingGateways",
    "SigningInToGateway",
    "SigningInToGateway with the stored password in flight",
    "TryingGateway",
    "BringingUpTunnel",
    "mfaChallenge",
    "gatewaySelect",
    "authRequired",
    "reconnecting",
  ] {
    assert!(
      cancelled.contains(wanted),
      "11c never cancels in {wanted}: {cancelled:?}"
    );
  }
}
