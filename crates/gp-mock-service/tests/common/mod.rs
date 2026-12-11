use std::process::{Child, Command, Stdio};

use futures::StreamExt;
use gp_mock_service::{BUS_NAME, OBJECT_PATH};
use serde_json::{Value, json};
use zbus::message::Type;
use zbus::{MatchRule, MessageStream};

use crate::pipe::Lines;
pub use crate::pipe::WAIT;

pub const V5: &str = "io.github.techneut92.GPService1";
pub const V6: &str = "io.github.techneut92.GPService2";

const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// A `dbus-daemon` of its own per test, found on `PATH`; the tests never use the session or system bus.
pub struct PrivateBus {
  child: Child,
  pub address: String,
  _dir: tempfile::TempDir,
}

impl PrivateBus {
  pub fn start() -> Self {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("bus.conf");
    std::fs::write(&config, CONFIG.replace("@DIR@", &dir.path().display().to_string())).unwrap();
    let mut child = Command::new("dbus-daemon")
      .arg(format!("--config-file={}", config.display()))
      .args(["--nofork", "--print-address=1"])
      .stdout(Stdio::piped())
      .spawn()
      .unwrap_or_else(|err| panic!("the bus tests need dbus-daemon on PATH (the dbus-daemon package): {err}"));
    let stdout = Lines::new("the stdout of dbus-daemon", child.stdout.take().unwrap());
    // Built first, so its drop ends the daemon when no address comes.
    let mut bus = Self {
      child,
      address: String::new(),
      _dir: dir,
    };
    bus.address = stdout.line().trim().to_owned();
    assert!(!bus.address.is_empty(), "dbus-daemon printed no address");
    bus
  }

  pub async fn client(&self) -> zbus::Connection {
    zbus::connection::Builder::address(self.address.as_str())
      .build()
      .await
      .unwrap()
  }
}

impl Drop for PrivateBus {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

/// A call to the mock; a mock that never answers fails the test after [`WAIT`].
pub async fn call<B>(conn: &zbus::Connection, interface: &str, member: &str, body: &B) -> zbus::Result<zbus::Message>
where
  B: serde::Serialize + zbus::DynamicType,
{
  let call = conn.call_method(Some(BUS_NAME), OBJECT_PATH, Some(interface), member, body);
  tokio::time::timeout(WAIT, call)
    .await
    .unwrap_or_else(|_| panic!("no answer to {interface}.{member} within {WAIT:?}"))
}

pub async fn call_str<B>(conn: &zbus::Connection, interface: &str, member: &str, body: &B) -> String
where
  B: serde::Serialize + zbus::DynamicType,
{
  call(conn, interface, member, body)
    .await
    .unwrap()
    .body()
    .deserialize::<String>()
    .unwrap()
}

/// The name and description of a D-Bus error reply.
pub fn error_of(result: zbus::Result<zbus::Message>) -> (String, String) {
  use zbus::DBusError as _;
  match result {
    Err(zbus::Error::MethodError(name, description, _)) => (name.to_string(), description.unwrap_or_default()),
    Err(zbus::Error::FDO(error)) => (
      error.name().to_string(),
      error.description().unwrap_or_default().to_owned(),
    ),
    other => panic!("expected a D-Bus error, got {other:?}"),
  }
}

pub async fn signals(conn: &zbus::Connection, interface: &'static str, member: &'static str) -> MessageStream {
  let rule = MatchRule::builder()
    .msg_type(Type::Signal)
    .interface(interface)
    .member(member)
    .build()
    .unwrap();
  MessageStream::for_match_rule(rule, conn, None).await.unwrap()
}

/// The next signal body, parsed as JSON.
pub async fn next_body(stream: &mut MessageStream) -> Value {
  let message = tokio::time::timeout(WAIT, stream.next())
    .await
    .expect("no signal in time")
    .unwrap()
    .unwrap();
  serde_json::from_str(&message.body().deserialize::<String>().unwrap()).unwrap()
}

/// Waits for a signal whose body has `state.kind == kind`, and returns it.
pub async fn until_kind(stream: &mut MessageStream, kind: &str) -> Value {
  loop {
    let body = next_body(stream).await;
    if body["state"]["kind"] == kind {
      return body;
    }
  }
}

pub fn target() -> Value {
  json!({
    "server": "vpn.example.com",
    "asGateway": false,
    "clientCertificate": null,
    "ignoreTlsErrors": false,
    "profile": {"os": "linux", "osVersion": null, "userAgent": null, "clientVersion": null},
    "sso": "embedded"
  })
}

pub fn password_request() -> Value {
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
