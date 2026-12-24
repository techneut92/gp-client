//! The mock on a named pipe, driven with the bytes of the protocol.
#![cfg(windows)]

mod pipe;

use std::hash::{BuildHasher, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures::FutureExt;
use gp_mock_service::{Bus, Event, Mock, Record, Scenario};
use pipe::{Lines, WAIT};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

/// A name of one test alone.
fn name() -> String {
  let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
  format!("gp-mock-test.{}.{random:x}", std::process::id())
}

async fn mock(name: &str, scenario: &str) -> Mock {
  let scenario = Scenario::parse(scenario, &[]).unwrap();
  Mock::start(scenario, Bus::Pipe(name.to_owned()), None).await.unwrap()
}

fn scenario_file(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios").join(name)
}

struct Client {
  pipe: NamedPipeClient,
  next: u64,
  /// The states that came before the reply of a call.
  states: Vec<Value>,
}

impl Client {
  /// Before the `Hello`.
  async fn open(name: &str) -> Self {
    let path = format!(r"\\.\pipe\{name}");
    let deadline = tokio::time::Instant::now() + WAIT;
    let pipe = loop {
      match ClientOptions::new().open(&path) {
        Ok(pipe) => break pipe,
        Err(err) => assert!(tokio::time::Instant::now() < deadline, "{err}"),
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    };
    Self {
      pipe,
      next: 0,
      states: Vec::new(),
    }
  }

  async fn connect(name: &str) -> Self {
    let mut client = Self::open(name).await;
    let hello = client.call("Hello", json!({"range": [6, 6]})).await.unwrap();
    assert_eq!(hello["range"], json!([6, 6]));
    client
  }

  async fn send(&mut self, message: &Value) {
    let message = message.to_string();
    let length = u32::try_from(message.len()).unwrap();
    self.pipe.write_all(&length.to_le_bytes()).await.unwrap();
    self.pipe.write_all(message.as_bytes()).await.unwrap();
  }

  async fn ask(&mut self, method: &str, params: Value) -> u64 {
    self.next += 1;
    let id = self.next;
    self.send(&json!({"id": id, "method": method, "params": params})).await;
    id
  }

  /// The next message; `None` at the end of the pipe.
  async fn receive(&mut self) -> Option<Value> {
    tokio::time::timeout(WAIT, async {
      let length = self.pipe.read_u32_le().await.ok()?;
      let mut message = vec![0; length as usize];
      self.pipe.read_exact(&mut message).await.ok()?;
      Some(serde_json::from_slice(&message).unwrap())
    })
    .await
    .expect("the mock sent nothing in time")
  }

  /// The result, or the error object.
  async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
    let id = self.ask(method, params).await;
    loop {
      let message = self.receive().await.expect("the pipe ended before the reply");
      if message["event"] == "StateChanged" {
        self.states.push(message["data"].clone());
        continue;
      }
      assert_eq!(message["id"], id, "{message}");
      return match message.get("error") {
        Some(error) => Err(error.clone()),
        None => Ok(message["result"].clone()),
      };
    }
  }

  async fn until_kind(&mut self, kind: &str) -> Value {
    loop {
      while !self.states.is_empty() {
        let state = self.states.remove(0);
        if state["state"]["kind"] == kind {
          return state;
        }
      }
      let message = self.receive().await.expect("the pipe ended before the state");
      assert_eq!(message["event"], "StateChanged", "{message}");
      self.states.push(message["data"].clone());
    }
  }
}

fn target() -> Value {
  json!({
    "server": "vpn.example.com", "asGateway": false, "clientCertificate": null, "ignoreTlsErrors": false,
    "profile": {"os": "windows", "osVersion": null, "userAgent": null, "clientVersion": null}, "sso": "embedded",
  })
}

fn password_request() -> Value {
  json!({
    "target": target(),
    "credential": {"kind": "password", "username": "alice", "password": "hunter2-pw"},
    "gateway": {"mode": "auto"},
    "rememberSignIn": false,
    "tunnel": {
      "mtu": 0, "reconnectTimeoutSecs": 0, "forceDpdSecs": 0, "disableIpv6": false, "noDtls": false,
      "noXmlpost": false, "localHostname": null, "vpncScript": null, "dnsDomains": [], "hip": false,
      "gatewayIp": "auto", "autoExtendSession": false
    }
  })
}

async fn finished(mock: &Mock) {
  let found = mock.wait_for(WAIT, |record| record.event == Event::Finished).await;
  assert!(found.is_some(), "{:#?}", mock.records());
}

fn violations(records: &[Record]) -> Vec<String> {
  records
    .iter()
    .filter_map(|record| match &record.event {
      Event::Violation { message } => Some(message.clone()),
      _ => None,
    })
    .collect()
}

fn members(records: &[Record]) -> Vec<(String, Option<String>)> {
  records
    .iter()
    .filter_map(|record| match &record.event {
      Event::Call { member, sender, .. } => Some((member.clone(), sender.clone())),
      _ => None,
    })
    .collect()
}

struct Binary {
  child: std::process::Child,
  stdout: Lines,
}

impl Binary {
  fn start(args: &[&str]) -> Self {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gp-mock-service"))
      .args(args)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .spawn()
      .unwrap();
    let stdout = Lines::new("the stdout of gp-mock-service", child.stdout.take().unwrap());
    Self { child, stdout }
  }

  fn record(&self) -> Event {
    serde_json::from_str::<Record>(&self.stdout.line()).unwrap().event
  }
}

impl Drop for Binary {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_serves_a_password_connect_and_disconnect() {
  let name = name();
  let file = scenario_file("03-password-portal.jsonl");
  let binary = Binary::start(&["--pipe", &name, file.to_str().unwrap()]);
  assert_eq!(
    binary.record(),
    Event::Ready {
      unique_name: name.clone()
    }
  );
  let mut gui = Client::connect(&name).await;
  let probe = gui.call("Probe", json!({"target": target()})).await.unwrap();
  assert_eq!(probe["prompt"]["kind"], "password");
  assert_eq!(gui.call("ConnectAuth", password_request()).await.unwrap(), 1);
  let connected = gui.until_kind("connected").await;
  assert_eq!(connected["state"]["info"]["gateway"]["address"], "gw1.example.com");
  assert_eq!(gui.call("State", Value::Null).await.unwrap()["attempt"], 1);
  assert_eq!(gui.call("Statistics", Value::Null).await.unwrap()["rxBytes"], 0);
  assert_eq!(gui.call("VpncScripts", Value::Null).await.unwrap(), json!([]));
  assert_eq!(gui.call("Disconnect", Value::Null).await.unwrap(), Value::Null);
  assert_eq!(gui.until_kind("disconnected").await["state"]["reason"]["kind"], "user");

  let mut calls = Vec::new();
  loop {
    match binary.record() {
      Event::Finished => break,
      Event::Call { member, sender, args } => {
        assert_eq!(sender.as_deref(), Some("client:1.1"));
        if member == "GPService2.ConnectAuth" {
          assert_eq!(args["request"]["credential"]["password"], "hunter2-pw");
        }
        calls.push(member);
      }
      Event::Violation { message } => panic!("{message}"),
      _ => {}
    }
  }
  assert_eq!(
    calls,
    [
      "Hello",
      "Probe",
      "ConnectAuth",
      "State",
      "Statistics",
      "VpncScripts",
      "Disconnect"
    ]
    .map(|member| format!("GPService2.{member}"))
  );
}

#[test]
fn the_binary_needs_the_name_of_a_pipe() {
  let file = scenario_file("connected.jsonl");
  let mut binary = Binary::start(&[file.to_str().unwrap()]);
  assert_eq!(binary.child.wait().unwrap().code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_comes_first_and_names_the_versions_and_features() {
  let name = name();
  let mock = mock(
    &name,
    r#"
{"property":"ProtocolRange","value":[7,8]}
{"property":"Version","value":"9.9.9"}
{"property":"Features","value":["proxy"]}
{"expect":"GPService2.Disconnect"}
"#,
  )
  .await;
  let mut newer = Client::open(&name).await;
  let hello = newer.call("Hello", json!({"range": [6, 7]})).await.unwrap();
  assert_eq!(
    hello,
    json!({"range": [7, 8], "version": "9.9.9", "features": ["proxy"]})
  );
  let mut older = Client::open(&name).await;
  let hello = older.call("Hello", json!({"range": [6, 6]})).await.unwrap();
  assert_eq!(hello["range"], json!([7, 8]));
  assert_eq!(older.receive().await, None, "a caller without a common version stayed");
  assert_eq!(violations(&mock.records()), Vec::<String>::new());

  let mut rude = Client::open(&name).await;
  rude.ask("State", Value::Null).await;
  assert_eq!(rude.receive().await, None);
  assert_eq!(violations(&mock.records()), ["a connection does not begin with Hello"]);
  newer.call("Disconnect", Value::Null).await.unwrap();
  finished(&mock).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_have_the_codes_of_the_pipe() {
  let name = name();
  let mock = mock(
    &name,
    r#"
{"expect":"GPService2.Answer"}
{"reply":{"error":"StalePrompt","message":"prompt 1 is not current"}}
{"expect":"GPService2.ExtendSession"}
"#,
  )
  .await;
  let mut gui = Client::connect(&name).await;
  let answer = json!({"promptId": 1, "answer": {"kind": "mfa", "response": "123456"}});
  assert_eq!(
    gui.call("Answer", answer).await.unwrap_err(),
    json!({"code": "StalePrompt", "message": "prompt 1 is not current"})
  );
  let broken = gui.call("Probe", json!({"target": 1})).await.unwrap_err();
  assert_eq!(broken["code"], "InvalidRequest");
  let unexpected = gui.call("Disconnect", Value::Null).await.unwrap_err();
  assert_eq!(unexpected["code"], "Internal");
  let unknown = gui.call("OfALaterVersion", Value::Null).await.unwrap_err();
  assert_eq!(unknown["code"], "InvalidRequest");
  assert_eq!(violations(&mock.records()).len(), 3, "{:?}", mock.records());

  // Above the limit there is no content to skip: the mock ends the connection.
  let limit = u32::try_from(gp_protocol::pipe::MAX_FRAME_LEN).unwrap();
  gui.pipe.write_all(&(limit + 1).to_le_bytes()).await.unwrap();
  assert_eq!(gui.receive().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_controller_leaving_and_a_restart_are_seen() {
  let name = name();
  let mock = mock(
    &name,
    r#"
{"expect":"GPService2.ConnectAuth"}
{"reply":{"ok":1}}
{"expect":"ControllerLost","timeoutMs":5000}
{"emit":{"attempt":1,"state":{"kind":"disconnected","reason":{"kind":"controllerLost"}}}}
{"restart":200}
{"expect":"GPService2.Disconnect"}
"#,
  )
  .await;
  let mut listener = Client::connect(&name).await;
  let mut controller = Client::connect(&name).await;
  controller.call("ConnectAuth", password_request()).await.unwrap();
  drop(controller);
  let ended = listener.until_kind("disconnected").await;
  assert_eq!(ended["state"]["reason"]["kind"], "controllerLost");
  assert_eq!(listener.receive().await, None, "the restart kept a connection");
  let lost = mock
    .wait_for(WAIT, |record| matches!(record.event, Event::ControllerLost { .. }))
    .await
    .unwrap();
  let named = "client:1.2".to_owned();
  assert_eq!(lost.event, Event::ControllerLost { name: named });

  let mut next = Client::connect(&name).await;
  assert_eq!(
    next.call("State", Value::Null).await.unwrap(),
    json!({"attempt": 0, "state": {"kind": "disconnected", "reason": {"kind": "idle"}}})
  );
  next.call("Disconnect", Value::Null).await.unwrap();
  finished(&mock).await;
  assert!(mock.closed().now_or_never().is_none(), "a restart counts as the end");
  let records = mock.records();
  assert_eq!(violations(&records), Vec::<String>::new());
  assert!(records.iter().any(|record| record.event == Event::Stopped));
  let last = members(&records).pop().unwrap();
  assert_eq!(last, ("GPService2.Disconnect".into(), Some("client:2.1".into())));
}

/// A caller that leaves while its `ConnectAuth` waits for a delayed reply becomes the controller when that
/// reply is due, and is lost then, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_that_left_before_its_reply_is_lost() {
  let name = name();
  let mock = mock(
    &name,
    r#"
{"expect":"GPService2.ConnectAuth"}
{"reply":{"ok":1},"afterMs":500}
{"expect":"ControllerLost","timeoutMs":5000}
"#,
  )
  .await;
  let mut gui = Client::connect(&name).await;
  gui.ask("ConnectAuth", password_request()).await;
  let called = |record: &Record| matches!(&record.event, Event::Call { member, .. } if member.ends_with("ConnectAuth"));
  mock.wait_for(WAIT, called).await.expect("ConnectAuth did not arrive");
  drop(gui);
  finished(&mock).await;
  let records = mock.records();
  assert_eq!(violations(&records), Vec::<String>::new());
  let lost = |record: &&Record| matches!(record.event, Event::ControllerLost { .. });
  assert_eq!(records.iter().filter(lost).count(), 1);
}

/// As a backend that dies: no answer comes before the end of the pipe.
#[tokio::test(flavor = "multi_thread")]
async fn a_mock_that_stops_leaves_a_waiting_call_without_an_answer() {
  for _ in 0..20 {
    let name = name();
    let mock = mock(
      &name,
      "{\"expect\":\"GPService2.Disconnect\"}\n{\"reply\":{\"ok\":null},\"afterMs\":60000}",
    )
    .await;
    let mut gui = Client::connect(&name).await;
    gui.ask("Disconnect", Value::Null).await;
    let called =
      |record: &Record| matches!(&record.event, Event::Call { member, .. } if member == "GPService2.Disconnect");
    mock.wait_for(WAIT, called).await.expect("Disconnect did not arrive");
    mock.stop().await;
    assert_eq!(gui.receive().await, None);
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_served_stays_with_its_mock_and_stop_frees_it() {
  let name = name();
  let first = mock(&name, "{\"expect\":\"GPService2.Disconnect\"}").await;
  let client = Client::connect(&name).await;
  let second = Mock::start(Scenario::parse("", &[]).unwrap(), Bus::Pipe(name.clone()), None).await;
  assert_eq!(second.err().map(|err| err.kind()), Some(ErrorKind::PermissionDenied));
  first.stop().await;
  // The client has not let go of its end yet.
  let next = mock(&name, "").await;
  drop(client);
  finished(&next).await;
  next.stop().await;
}
