// They need a session bus.
#![cfg(unix)]

mod common;
mod pipe;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::{
  PrivateBus, V5, V6, WAIT, call, call_str, error_of, next_body, password_request, signals, target, until_kind,
};
use futures::FutureExt;
use gp_mock_service::{BUS_NAME, Bus, Event, Mock, OBJECT_PATH, Record, Scenario};
use gp_protocol::{Failure, FailureKind, ProbeReply, ServiceState, v5};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout};

async fn mock(bus: &PrivateBus, scenario: &str) -> Mock {
  mock_with(bus, scenario, &[]).await
}

async fn mock_with(bus: &PrivateBus, scenario: &str, vars: &[(String, String)]) -> Mock {
  let scenario = Scenario::parse(scenario, vars).unwrap();
  Mock::start(scenario, Bus::Address(bus.address.clone()), None)
    .await
    .unwrap()
}

async fn finished(mock: &Mock) {
  mock
    .wait_for(WAIT, |record| record.event == Event::Finished)
    .await
    .expect("the scenario did not finish");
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

/// The `gp-mock-service` binary on a private bus, its records read from stdout.
struct Binary {
  child: Child,
  lines: Lines<BufReader<ChildStdout>>,
}

impl Binary {
  fn start(bus: &PrivateBus, scenario: &Path) -> Self {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_gp-mock-service"))
      .arg(scenario)
      .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
      .stdout(Stdio::piped())
      .kill_on_drop(true)
      .spawn()
      .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    Self { child, lines }
  }

  async fn next_record(&mut self) -> Record {
    let line = tokio::time::timeout(WAIT, self.lines.next_line())
      .await
      .expect("no record in time")
      .unwrap()
      .expect("stdout ended");
    serde_json::from_str(&line).unwrap()
  }

  /// The records up to the end of stdout.
  async fn rest(&mut self) -> Vec<Record> {
    let mut records = Vec::new();
    while let Some(line) = tokio::time::timeout(WAIT, self.lines.next_line())
      .await
      .expect("no record in time")
      .unwrap()
    {
      records.push(serde_json::from_str(&line).unwrap());
    }
    records
  }

  async fn exit_code(mut self) -> Option<i32> {
    tokio::time::timeout(WAIT, self.child.wait())
      .await
      .expect("the binary outlived its bus")
      .unwrap()
      .code()
  }
}

fn scenario_file(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios").join(name)
}

fn signal_bodies(records: &[Record], member: &str) -> Vec<Value> {
  records
    .iter()
    .filter_map(|record| match &record.event {
      Event::Signal { member: m, body } if m == member => Some(serde_json::from_str(body).unwrap()),
      _ => None,
    })
    .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_serves_a_password_connect_and_disconnect() {
  let bus = PrivateBus::start();
  let mut binary = Binary::start(&bus, &scenario_file("03-password-portal.jsonl"));
  assert!(matches!(binary.next_record().await.event, Event::Ready { .. }));

  let gui = bus.client().await;
  let mut states = signals(&gui, V6, "StateChanged").await;
  let probe = call_str(&gui, V6, "Probe", &(json!({"target": target()}).to_string(),)).await;
  let probe: ProbeReply = serde_json::from_str(&probe).unwrap();
  assert!(matches!(probe, ProbeReply::Prompt { .. }), "{probe:?}");
  let attempt: u64 = call(&gui, V6, "ConnectAuth", &(password_request().to_string(),))
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
  assert_eq!(attempt, 1);
  let connected = until_kind(&mut states, "connected").await;
  assert_eq!(connected["state"]["info"]["gateway"]["address"], "gw1.example.com");
  let state: ServiceState = serde_json::from_str(&call_str(&gui, V6, "State", &()).await).unwrap();
  assert_eq!(state.attempt, 1);
  let statistics: Value = serde_json::from_str(&call_str(&gui, V6, "Statistics", &()).await).unwrap();
  assert_eq!(statistics["rxBytes"], 0);
  call(&gui, V6, "Disconnect", &()).await.unwrap();
  let ended = until_kind(&mut states, "disconnected").await;
  assert_eq!(ended["state"]["reason"]["kind"], "user");

  let mut records = Vec::new();
  loop {
    let record = binary.next_record().await;
    if record.event == Event::Finished {
      break;
    }
    records.push(record);
  }
  assert_eq!(violations(&records), Vec::<String>::new());
  let scripted: Vec<&str> = records
    .iter()
    .filter_map(|record| match &record.event {
      Event::Call { member, .. }
        if ["Probe", "ConnectAuth", "Disconnect"]
          .iter()
          .any(|m| member.ends_with(m)) =>
      {
        Some(member.as_str())
      }
      _ => None,
    })
    .collect();
  assert_eq!(
    scripted,
    ["GPService2.Probe", "GPService2.ConnectAuth", "GPService2.Disconnect"]
  );
  let connect_auth = records
    .iter()
    .find_map(|record| match &record.event {
      Event::Call { member, sender, args } if member == "GPService2.ConnectAuth" => {
        Some((sender.clone(), args.clone()))
      }
      _ => None,
    })
    .unwrap();
  assert_eq!(connect_auth.0.as_deref(), gui.unique_name().map(|name| name.as_str()));
  assert_eq!(connect_auth.1["request"]["credential"]["password"], "hunter2-pw");
  assert_eq!(signal_bodies(&records, "GPService2.StateChanged").len(), 7);
  let v5_kinds: Vec<String> = signal_bodies(&records, "GPService1.VpnStateChanged")
    .iter()
    .map(|body| match body {
      Value::Object(map) => map.keys().next().unwrap().clone(),
      other => other.as_str().unwrap().to_owned(),
    })
    .collect();
  assert_eq!(
    v5_kinds,
    ["connecting", "connecting", "connected", "disconnecting", "disconnected"]
  );
  drop(bus);
  assert_eq!(binary.exit_code().await, Some(0), "the scenario had finished");
}

#[tokio::test(flavor = "multi_thread")]
async fn protocol_5_signals_follow_the_projection_without_repeats() {
  let bus = PrivateBus::start();
  let mock = mock(
    &bus,
    r#"
{"expect":"GPService1.ResendMfa"}
{"emit":{"attempt":1,"state":{"kind":"authenticating","portal":"vpn","step":"prelogin"}}}
{"emit":{"attempt":1,"state":{"kind":"authenticating","portal":"vpn","step":"portalConfig"}}}
{"emit":{"attempt":1,"state":{"kind":"mfaChallenge","promptId":1,"portal":"vpn","message":"code?"}}}
{"emit":{"attempt":1,"state":{"kind":"disconnected","reason":{"kind":"smartCardRemoved"}}}}
"#,
  )
  .await;
  let gui = bus.client().await;
  let mut v5_states = signals(&gui, V5, "VpnStateChanged").await;
  let mut v6_states = signals(&gui, V6, "StateChanged").await;
  call(&gui, V5, "ResendMfa", &()).await.unwrap();

  let first: v5::VpnState = serde_json::from_value(next_body(&mut v5_states).await).unwrap();
  assert!(matches!(first, v5::VpnState::Connecting(_)), "{first:?}");
  let second: v5::VpnState = serde_json::from_value(next_body(&mut v5_states).await).unwrap();
  assert!(matches!(second, v5::VpnState::MfaChallenge(_)), "{second:?}");
  assert_eq!(
    next_body(&mut v5_states).await,
    json!({"disconnected": "smartCardUnavailable"})
  );
  for step in ["prelogin", "portalConfig"] {
    assert_eq!(next_body(&mut v6_states).await["state"]["step"], step);
  }
  finished(&mock).await;
  let records = mock.records();
  assert_eq!(signal_bodies(&records, "GPService2.StateChanged").len(), 4);
  assert_eq!(signal_bodies(&records, "GPService1.VpnStateChanged").len(), 3);
  let status: Value = serde_json::from_str(&call_str(&gui, V5, "Status", &()).await).unwrap();
  assert_eq!(status, json!({"disconnected": "smartCardUnavailable"}));
  let state: Value = serde_json::from_str(&call_str(&gui, V6, "State", &()).await).unwrap();
  assert_eq!(
    state,
    json!({"attempt": 1, "state": {"kind": "disconnected", "reason": {"kind": "smartCardRemoved"}}})
  );
  assert_eq!(violations(&mock.records()), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn scripted_errors_invalid_requests_and_violations() {
  let bus = PrivateBus::start();
  let mock = mock(
    &bus,
    r#"
{"expect":"GPService2.Answer","args":{"promptId":1}}
{"reply":{"error":"StalePrompt","message":"prompt 1 is not current"}}
{"expect":"GPService2.ConnectAuth"}
{"reply":{"error":"Rejected","failure":{"kind":{"code":"requestRejected","field":"vpncScript"},"detail":"not allowlisted"}}}
{"expect":"GPService1.Connect"}
{"reply":{"error":"AccessDenied","message":"not authorised to manage the VPN"}}
"#,
  )
  .await;
  let gui = bus.client().await;
  let mfa = json!({"kind": "mfa", "response": "1"}).to_string();

  let (name, message) = error_of(call(&gui, V6, "Disconnect", &()).await);
  assert_eq!(name, "org.freedesktop.DBus.Error.Failed");
  assert!(message.contains("expected GPService2.Answer"), "{message}");
  let (name, _) = error_of(call(&gui, V6, "Answer", &(2u64, mfa.as_str())).await);
  assert_eq!(name, "org.freedesktop.DBus.Error.Failed");
  let (name, message) = error_of(call(&gui, V6, "Answer", &(1u64, mfa.as_str())).await);
  assert_eq!(
    (name.as_str(), message.as_str()),
    (
      "io.github.techneut92.GPService2.Error.StalePrompt",
      "prompt 1 is not current"
    )
  );

  let (name, message) = error_of(call(&gui, V6, "ConnectAuth", &("{}",)).await);
  assert_eq!(name, "io.github.techneut92.GPService2.Error.InvalidRequest");
  assert!(message.starts_with("invalid ConnectAuthRequest: "), "{message}");
  let (name, message) = error_of(call(&gui, V6, "ConnectAuth", &(password_request().to_string(),)).await);
  assert_eq!(name, "io.github.techneut92.GPService2.Error.Rejected");
  let failure: Failure = serde_json::from_str(&message).unwrap();
  assert!(
    matches!(failure.kind, FailureKind::RequestRejected { .. }),
    "{failure:?}"
  );

  let (name, message) = error_of(call(&gui, V5, "Connect", &("{}",)).await);
  assert_eq!(name, "org.freedesktop.DBus.Error.InvalidArgs");
  assert!(message.starts_with("invalid ConnectRequest: "), "{message}");
  let gateway = v5::Gateway::new("EU-West".to_owned(), "gw1.example.com".to_owned());
  let request = v5::ConnectRequest::new(
    v5::ConnectInfo::new("vpn.example.com".to_owned(), gateway, Vec::new()),
    "authcookie=cookie-ABCDEF".to_owned(),
  );
  let (name, message) = error_of(call(&gui, V5, "Connect", &(serde_json::to_string(&request).unwrap(),)).await);
  assert_eq!(
    (name.as_str(), message.as_str()),
    (
      "org.freedesktop.DBus.Error.AccessDenied",
      "not authorised to manage the VPN"
    )
  );

  finished(&mock).await;
  let (name, message) = error_of(call(&gui, V6, "Disconnect", &()).await);
  assert_eq!(name, "org.freedesktop.DBus.Error.Failed");
  assert!(message.contains("after the end of the scenario"), "{message}");
  let violations = violations(&mock.records());
  assert_eq!(violations.len(), 5, "{violations:#?}");
  let recorded = mock
    .records()
    .into_iter()
    .find_map(|record| match record.event {
      Event::Call { member, args, .. } if member == "GPService1.Connect" && args["request"].is_object() => Some(args),
      _ => None,
    })
    .unwrap();
  assert_eq!(recorded["request"]["args"]["cookie"], "authcookie=cookie-ABCDEF");
}

#[tokio::test(flavor = "multi_thread")]
async fn error_replies_resolve_their_templates_when_sent() {
  let bus = PrivateBus::start();
  let mock = mock_with(
    &bus,
    r#"
{"vars":{"GW2":"gw2.example.com","SENT":"${now}"}}
{"expect":"GPService2.Answer"}
{"reply":{"error":"StalePrompt","message":"prompt of ${SENT} is not current"}}
{"expect":"GPService2.ConnectAuth"}
{"reply":{"error":"Rejected","failure":{"kind":{"code":"network"},"detail":"refused by ${GW2}","server":"${GW2}"}}}
"#,
    &[("GW2".to_owned(), "127.0.0.1:4443".to_owned())],
  )
  .await;
  let gui = bus.client().await;
  let mfa = json!({"kind": "mfa", "response": "1"}).to_string();

  let (name, message) = error_of(call(&gui, V6, "Answer", &(1u64, mfa.as_str())).await);
  assert_eq!(name, "io.github.techneut92.GPService2.Error.StalePrompt");
  let sent = message
    .strip_prefix("prompt of ")
    .and_then(|rest| rest.strip_suffix(" is not current"))
    .and_then(|sent| sent.parse::<u64>().ok());
  assert!(sent.is_some_and(|sent| sent > 1_700_000_000), "{message}");
  let (name, message) = error_of(call(&gui, V6, "ConnectAuth", &(password_request().to_string(),)).await);
  assert_eq!(name, "io.github.techneut92.GPService2.Error.Rejected");
  let failure: Failure = serde_json::from_str(&message).unwrap();
  assert_eq!(
    failure,
    Failure {
      kind: FailureKind::Network,
      detail: "refused by 127.0.0.1:4443".to_owned(),
      server: Some("127.0.0.1:4443".to_owned()),
      unsupported: None,
    }
  );
  finished(&mock).await;
  assert_eq!(violations(&mock.records()), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expect_timeout_ends_the_scenario_and_a_wrong_call_does_not_extend_it() {
  let bus = PrivateBus::start();
  let mock = mock(
    &bus,
    "{\"expect\":\"GPService2.Disconnect\",\"timeoutMs\":3000}\n{\"emit\":{\"attempt\":1,\"state\":{\"kind\":\"disconnecting\",\"cancelling\":false}}}",
  )
  .await;
  let gui = bus.client().await;
  tokio::time::sleep(Duration::from_millis(1000)).await;
  error_of(call(&gui, V6, "ExtendSession", &()).await);
  finished(&mock).await;
  let records = mock.records();
  let at = |wanted: &dyn Fn(&Event) -> bool| {
    records
      .iter()
      .find(|record| wanted(&record.event))
      .map(|record| record.at_ms)
      .unwrap_or_else(|| panic!("a record is missing: {records:#?}"))
  };
  let ready = at(&|event| matches!(event, Event::Ready { .. }));
  let wrong_call = at(&|event| matches!(event, Event::Call { member, .. } if member == "GPService2.ExtendSession"));
  let timeout = at(
    &|event| matches!(event, Event::Violation { message } if message.contains("no GPService2.Disconnect within 3000 ms")),
  );
  let finished_at = at(&|event| *event == Event::Finished);
  let violations = violations(&records);
  assert_eq!(violations.len(), 2, "{violations:#?}");
  assert!(
    violations
      .iter()
      .any(|message| message.contains("expected GPService2.Disconnect")),
    "{violations:#?}"
  );
  assert!(
    wrong_call < timeout,
    "the wrong call came after the deadline: {records:#?}"
  );
  assert!(
    finished_at + 1 >= ready + 3000,
    "the step ended before its timeout: {records:#?}"
  );
  assert!(
    finished_at < wrong_call + 3000,
    "the wrong call extended the timeout: {records:#?}"
  );
  assert!(signal_bodies(&records, "GPService2.StateChanged").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_controller_leaving_and_a_restart_are_seen() {
  let bus = PrivateBus::start();
  let mock = mock(
    &bus,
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
  let Some(Record {
    event: Event::Ready { unique_name: first },
    ..
  }) = mock.records().first().cloned()
  else {
    panic!("the first record is not `ready`");
  };

  let controller = bus.client().await;
  let controller_name = controller.unique_name().unwrap().to_string();
  call(&controller, V6, "ConnectAuth", &(password_request().to_string(),))
    .await
    .unwrap();
  controller.close().await.unwrap();
  let lost = mock
    .wait_for(WAIT, |record| matches!(record.event, Event::ControllerLost { .. }))
    .await
    .unwrap();
  assert_eq!(lost.event, Event::ControllerLost { name: controller_name });

  let ready = mock
    .wait_for(
      WAIT,
      |record| matches!(&record.event, Event::Ready { unique_name } if *unique_name != first),
    )
    .await
    .expect("no second owner");
  assert!(mock.records().iter().any(|record| record.event == Event::Stopped));
  assert!(ready.at_ms >= 200, "{ready:?}");
  assert!(
    mock.closed().now_or_never().is_none(),
    "a restart counts as losing the bus"
  );
  let gui = bus.client().await;
  let state: Value = serde_json::from_str(&call_str(&gui, V6, "State", &()).await).unwrap();
  assert_eq!(
    state,
    json!({"attempt": 0, "state": {"kind": "disconnected", "reason": {"kind": "idle"}}})
  );
  call(&gui, V6, "Disconnect", &()).await.unwrap();
  finished(&mock).await;
  assert_eq!(violations(&mock.records()), Vec::<String>::new());
}

/// A GUI that leaves the bus while its `ConnectAuth` waits for a delayed reply becomes the controller
/// when the reply is sent, after its `NameOwnerChanged`; it is lost then, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_that_left_before_its_reply_is_lost() {
  let bus = PrivateBus::start();
  let mock = mock(
    &bus,
    r#"
{"expect":"GPService2.ConnectAuth"}
{"reply":{"ok":1},"afterMs":1000}
{"expect":"ControllerLost","timeoutMs":5000}
{"emit":{"attempt":1,"state":{"kind":"disconnected","reason":{"kind":"controllerLost"}}}}
"#,
  )
  .await;
  let gui = bus.client().await;
  let name = gui.unique_name().unwrap().to_string();
  let connect_auth = zbus::Message::method_call(OBJECT_PATH, "ConnectAuth")
    .destination(BUS_NAME)
    .interface(V6)
    .build(&(password_request().to_string(),))
    .unwrap();
  gui.send(&connect_auth).await.unwrap();
  mock
    .wait_for(
      WAIT,
      |record| matches!(&record.event, Event::Call { member, .. } if member == "GPService2.ConnectAuth"),
    )
    .await
    .expect("ConnectAuth did not arrive");
  gui.close().await.unwrap();
  finished(&mock).await;
  let records = mock.records();
  assert_eq!(violations(&records), Vec::<String>::new());
  let lost: Vec<&Event> = records
    .iter()
    .map(|record| &record.event)
    .filter(|event| matches!(event, Event::ControllerLost { .. }))
    .collect();
  assert_eq!(lost, [&Event::ControllerLost { name }]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_frees_the_name_for_the_next_mock_at_once() {
  let bus = PrivateBus::start();
  let gui = bus.client().await;
  let dbus = zbus::fdo::DBusProxy::new(&gui).await.unwrap();
  let name = || zbus::names::BusName::try_from(BUS_NAME).unwrap();
  let mut owners = BTreeSet::new();
  for _ in 0..3 {
    let mock = mock(&bus, "{\"expect\":\"GPService2.Disconnect\"}").await;
    owners.insert(dbus.get_name_owner(name()).await.unwrap().to_string());
    mock.stop().await;
    assert!(
      !dbus.name_has_owner(name()).await.unwrap(),
      "the name still has an owner after stop"
    );
  }
  assert_eq!(owners.len(), 3, "{owners:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_resolves_when_the_bus_goes_away() {
  let bus = PrivateBus::start();
  let mock = mock(&bus, "{\"expect\":\"GPService2.Disconnect\"}").await;
  assert!(
    tokio::time::timeout(Duration::from_millis(200), mock.closed())
      .await
      .is_err()
  );
  drop(bus);
  tokio::time::timeout(WAIT, mock.closed())
    .await
    .expect("closed() did not see the bus go away");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_exits_when_its_bus_goes_away() {
  let bus = PrivateBus::start();
  let mut binary = Binary::start(&bus, &scenario_file("connected.jsonl"));
  assert!(matches!(binary.next_record().await.event, Event::Ready { .. }));
  drop(bus);
  assert_eq!(binary.exit_code().await, Some(1), "the scenario had not finished");
}

/// Far more records than a pipe holds while nobody reads stdout: the service keeps answering, and on
/// exit it still writes every record, in order.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_stops_reading_holds_up_neither_the_service_nor_a_record() {
  const CALLS: usize = 3000;
  let bus = PrivateBus::start();
  let mut binary = Binary::start(&bus, &scenario_file("connected.jsonl"));
  assert!(matches!(binary.next_record().await.event, Event::Ready { .. }));
  let gui = bus.client().await;
  for _ in 0..CALLS {
    tokio::time::timeout(WAIT, call(&gui, V6, "State", &()))
      .await
      .expect("the service stalled on a full stdout")
      .unwrap();
  }
  drop(gui);
  drop(bus);
  let records = binary.rest().await;
  let states = records
    .iter()
    .filter(|record| matches!(&record.event, Event::Call { member, .. } if member == "GPService2.State"))
    .count();
  assert_eq!(states, CALLS);
  assert!(
    records.windows(2).all(|pair| pair[0].at_ms <= pair[1].at_ms),
    "the records are out of order"
  );
  assert_eq!(binary.exit_code().await, Some(1), "the scenario had not finished");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_exits_when_its_bus_goes_away_during_a_restart() {
  let bus = PrivateBus::start();
  let dir = tempfile::tempdir().unwrap();
  let scenario = dir.path().join("restart.jsonl");
  std::fs::write(
    &scenario,
    "{\"restart\":2000}\n{\"expect\":\"GPService2.Disconnect\"}\n",
  )
  .unwrap();
  let mut binary = Binary::start(&bus, &scenario);
  assert!(matches!(binary.next_record().await.event, Event::Ready { .. }));
  assert_eq!(binary.next_record().await.event, Event::Stopped);
  drop(bus);
  let Event::Violation { message } = binary.next_record().await.event else {
    panic!("a failed restart records a violation");
  };
  assert!(message.starts_with("line 1: restart failed: "), "{message}");
  assert_eq!(
    binary.exit_code().await,
    Some(1),
    "a failed restart finished the scenario"
  );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mock_never_takes_the_name_from_another_owner() {
  let bus = PrivateBus::start();
  let first = mock(&bus, "{\"expect\":\"GPService2.Disconnect\"}").await;
  let scenario = Scenario::parse("{\"expect\":\"GPService2.Disconnect\"}", &[]).unwrap();
  let err = Mock::start(scenario, Bus::Address(bus.address.clone()), None)
    .await
    .err()
    .expect("a second mock took the name");
  assert!(matches!(err, zbus::Error::NameTaken), "{err}");
  let gui = bus.client().await;
  call(&gui, V6, "Disconnect", &()).await.unwrap();
  finished(&first).await;
  assert_eq!(violations(&first.records()), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_that_cannot_claim_the_name_again_closes_the_mock() {
  let bus = PrivateBus::start();
  let first = mock(&bus, "{\"restart\":1000}\n{\"expect\":\"GPService2.Disconnect\"}").await;
  first
    .wait_for(WAIT, |record| record.event == Event::Stopped)
    .await
    .expect("no restart");
  let second = mock(&bus, "{\"expect\":\"GPService2.Disconnect\"}").await;
  tokio::time::timeout(WAIT, first.closed())
    .await
    .expect("closed() did not see the failed restart");
  let records = first.records();
  let violations = violations(&records);
  assert!(
    matches!(&violations[..], [message] if message.starts_with("line 1: restart failed: ") && message.contains("name already taken")),
    "{violations:#?}"
  );
  assert!(
    !records.iter().any(|record| record.event == Event::Finished),
    "a failed restart finished the scenario: {records:#?}"
  );
  let gui = bus.client().await;
  let owner = zbus::fdo::DBusProxy::new(&gui)
    .await
    .unwrap()
    .get_name_owner(zbus::names::BusName::try_from(BUS_NAME).unwrap())
    .await
    .unwrap();
  assert!(
    matches!(&second.records()[0].event, Event::Ready { unique_name } if *unique_name == owner.as_str()),
    "the second mock lost the name"
  );
  first.stop().await;
  second.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnects_keep_their_timestamps_and_the_drop_names_its_server() {
  let bus = PrivateBus::start();
  let scenario = Scenario::load(scenario_file("13-reconnect-then-dropped.jsonl"), &[]).unwrap();
  let mock = Mock::start(scenario, Bus::Address(bus.address.clone()), None)
    .await
    .unwrap();
  let gui = bus.client().await;
  call_str(&gui, V6, "Probe", &(json!({"target": target()}).to_string(),)).await;
  call(&gui, V6, "ConnectAuth", &(password_request().to_string(),))
    .await
    .unwrap();
  finished(&mock).await;
  let records = mock.records();
  assert_eq!(violations(&records), Vec::<String>::new());
  let bodies = signal_bodies(&records, "GPService2.StateChanged");
  let all_equal = |key: &str, count: usize| {
    let values: Vec<&Value> = bodies
      .iter()
      .filter_map(|body| body["state"].get(key).or_else(|| body["state"]["info"].get(key)))
      .collect();
    assert_eq!(values.len(), count, "{key}: {values:?}");
    assert!(values.iter().all(|value| *value == values[0]), "{key}: {values:?}");
    assert!(values[0].is_u64(), "{key}: {values:?}");
  };
  all_equal("establishedAt", 4);
  all_equal("givesUpAt", 3);
  let dropped = &bodies.last().unwrap()["state"]["reason"];
  assert_eq!(dropped["kind"], "dropped");
  assert_eq!(dropped["failure"]["server"], "gw1.example.com");
}

/// Members per interface as `method Name(in)->out`, `signal Name(args)` and `property Name type access`.
fn members(xml: &str) -> BTreeMap<String, BTreeSet<String>> {
  fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.find(&format!(" {key}=\""))? + key.len() + 3;
    Some(&line[start..start + line[start..].find('"')?])
  }
  type Member = (String, String, String, String);
  fn close(out: &mut BTreeMap<String, BTreeSet<String>>, interface: &str, (kind, name, ins, outs): Member) {
    let text = match kind.as_str() {
      "method" => format!("method {name}({ins})->{outs}"),
      _ => format!("signal {name}({outs})"),
    };
    out.entry(interface.to_owned()).or_default().insert(text);
  }
  let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
  let (mut interface, mut member) = (String::new(), None::<Member>);
  for line in xml.lines().map(str::trim) {
    if line.starts_with("<interface ") {
      interface = attr(line, "name").unwrap().to_owned();
    } else if line.starts_with("<property ") {
      let text = format!(
        "property {} {} {}",
        attr(line, "name").unwrap(),
        attr(line, "type").unwrap(),
        attr(line, "access").unwrap()
      );
      out.entry(interface.clone()).or_default().insert(text);
    } else if let Some(kind) = ["method", "signal"]
      .into_iter()
      .find(|kind| line.starts_with(&format!("<{kind} ")))
    {
      let current = (
        kind.to_owned(),
        attr(line, "name").unwrap().to_owned(),
        String::new(),
        String::new(),
      );
      if line.ends_with("/>") {
        close(&mut out, &interface, current);
      } else {
        member = Some(current);
      }
    } else if line.starts_with("<arg ")
      && let Some((kind, _, ins, outs)) = member.as_mut()
    {
      let signature = attr(line, "type").unwrap();
      match attr(line, "direction") {
        Some("in") => ins.push_str(signature),
        None if kind == "method" => ins.push_str(signature),
        _ => outs.push_str(signature),
      }
    } else if (line == "</method>" || line == "</signal>")
      && let Some(current) = member.take()
    {
      close(&mut out, &interface, current);
    }
  }
  out
}

/// `Features` as a client reads it with the other properties: missing unless a scenario offers it.
#[tokio::test(flavor = "multi_thread")]
async fn features_are_offered_or_left_out() {
  for (scenario, expected) in [
    ("", None),
    ("{\"property\":\"Features\",\"value\":null}", None),
    (
      "{\"property\":\"Features\",\"value\":[\"tunnelEngine\"]}",
      Some(vec!["tunnelEngine".to_owned()]),
    ),
  ] {
    let bus = PrivateBus::start();
    let _mock = mock(&bus, scenario).await;
    let gui = bus.client().await;
    let mut properties: std::collections::HashMap<String, zbus::OwnedVariant> =
      call(&gui, "org.freedesktop.DBus.Properties", "GetAll", &(V6,))
        .await
        .unwrap()
        .body()
        .deserialize()
        .unwrap();
    assert!(properties.contains_key("Version"), "{properties:?}");
    let features = properties
      .remove("Features")
      .map(|value| Vec::<String>::try_from(value).unwrap());
    assert_eq!(features, expected, "{scenario}");
    let one = call(&gui, "org.freedesktop.DBus.Properties", "Get", &(V6, "Features")).await;
    assert_eq!(one.is_ok(), expected.is_some(), "{scenario}");
  }
}

#[tokio::test(flavor = "multi_thread")]
async fn introspection_matches_the_member_tables() {
  let bus = PrivateBus::start();
  let _mock = mock(
    &bus,
    "{\"property\":\"ProtocolRange\",\"value\":[7,7]}\n{\"property\":\"Version\",\"value\":\"1.7.0 (test)\"}",
  )
  .await;
  let gui = bus.client().await;
  let xml = call_str(&gui, "org.freedesktop.DBus.Introspectable", "Introspect", &()).await;
  let members = members(&xml);
  let set = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect::<BTreeSet<_>>();
  assert_eq!(
    members[V5],
    set(&[
      "method Connect(s)->",
      "method ConnectAuth(s)->",
      "method Disconnect()->",
      "method Probe(s)->s",
      "method ResendMfa()->",
      "method SelectGateway(s)->",
      "method Status()->s",
      "method SubmitMfa(s)->",
      "signal VpnStateChanged(s)",
    ])
  );
  assert_eq!(
    members[V6],
    set(&[
      "method Answer(ts)->",
      "method ConnectAuth(s)->t",
      "method Disconnect()->",
      "method ExtendSession()->",
      "method Probe(s)->s",
      "method PromptDetails(t)->s",
      "method State()->s",
      "method Statistics()->s",
      "method TakeIssuedSignIn(t)->s",
      "method VpncScripts()->as",
      "property Features as read",
      "property ProtocolRange (uu) read",
      "property Version s read",
      "signal StateChanged(s)",
    ]),
    "{xml}"
  );

  let get = async |name: &str| {
    call(&gui, "org.freedesktop.DBus.Properties", "Get", &(V6, name))
      .await
      .unwrap()
      .body()
      .deserialize::<zbus::OwnedVariant>()
      .unwrap()
  };
  let range = get("ProtocolRange").await;
  let zbus::Variant::Structure(range) = &*range else {
    panic!("ProtocolRange is not a structure: {range:?}");
  };
  assert_eq!(range.fields(), &[zbus::Variant::U32(7), zbus::Variant::U32(7)]);
  assert_eq!(String::try_from(get("Version").await).unwrap(), "1.7.0 (test)");
  let scripts: Vec<String> = call(&gui, V6, "VpncScripts", &())
    .await
    .unwrap()
    .body()
    .deserialize()
    .unwrap();
  assert!(scripts.is_empty());
  assert_eq!(call_str(&gui, V6, "Statistics", &()).await, "null");
}
