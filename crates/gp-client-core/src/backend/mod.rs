//! The backend's protocol 6 surface (design 3.1, 3.3): `GPService2` calls with JSON in `s`, the gate, the
//! signal streams and the one mapping from D-Bus errors to failures. Requests and replies can carry
//! secrets and SAML requests, so nothing here logs them, and a request is encoded into a buffer of its
//! exact size. zbus copies the body into its message and reads a reply into its own buffer, and frees
//! both without zeroing them; only a sealed memfd in place of `s` would close that (a protocol change).

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zbus::message::{Sequence, Type};
use zbus::names::{BusName, WellKnownName};
use zbus::proxy::{CacheProperties, MethodFlags};
use zbus::wire::DynamicDeserialize;
use zbus::{Connection, DynamicType, MatchRule, Message, MessageStream, OwnedVariant};
use zeroize::Zeroizing;

use crate::protocol::{
  self, AuthPrompt, Compat, ConnectAuthRequest, Failure, FailureKind, ProbeReply, ProbeRequest, PromptAnswer,
  SavedSignIn, ServiceState, Target, TunnelEngine, TunnelStatistics, features,
};
use crate::runtime::Bus;
use crate::session::ProxyRefusal;
use crate::system::{BackendGate, BackendInfo};

pub(crate) const BUS_NAME: &str = "io.github.techneut92.GPService";
pub(crate) const OBJECT_PATH: &str = "/io/github/techneut92/GPService";
pub(crate) const INTERFACE: &str = "io.github.techneut92.GPService2";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const ERRORS: &str = "io.github.techneut92.GPService2.Error.";
const DBUS_ERRORS: &str = "org.freedesktop.DBus.Error.";
/// The bus driver's name, which no client can send as.
const DBUS: &str = "org.freedesktop.DBus";
/// How long an ungated call (3.3) may take, as long as the bus gives an activation. A gated call waits
/// for polkit, which can show an authentication dialog, so nothing bounds it: quit is capped on its own
/// and a cancel waits for the reply anyway (R2).
const READ_LIMIT: Duration = Duration::from_secs(25);
/// `org.freedesktop.DBus.Error` names that say the backend is gone or never answered.
const GONE: [&str; 3] = ["NoReply", "ServiceUnknown", "NameHasNoOwner"];

fn bus_name() -> BusName<'static> {
  BusName::WellKnown(WellKnownName::from_static_str_unchecked(BUS_NAME))
}

/// A failed call. `Stale` is the `StalePrompt` answer, which ends nothing (R4, scenario 9). `NoProxy`: the
/// request has a proxy and was not sent, since the backend would drop it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallError {
  Stale,
  NoProxy,
  Failed(Failure),
}

impl CallError {
  pub(crate) fn into_failure(self) -> Failure {
    match self {
      Self::Stale => internal(format!("{ERRORS}StalePrompt")),
      Self::NoProxy => internal(ProxyRefusal::Backend.to_string()),
      Self::Failed(failure) => failure,
    }
  }
}

pub(crate) fn internal(detail: impl Into<String>) -> Failure {
  Failure {
    kind: FailureKind::Internal,
    detail: detail.into(),
    server: None,
    unsupported: None,
  }
}

/// The one mapping (design 1.7): `NotAuthorized` is `notAuthorized`, `Rejected` carries the backend's
/// failure, `StalePrompt` is [`CallError::Stale`], a backend that left or is not running is
/// `backendStopped`, anything else is `internal` with the error name.
fn call_error(error: &zbus::Error) -> CallError {
  let Some((name, description)) = reply_error(error) else {
    return CallError::Failed(internal(error.to_string()));
  };
  let name = name.as_str();
  if gone(name) {
    return CallError::Failed(Failure {
      kind: FailureKind::BackendStopped,
      detail: name.to_owned(),
      server: None,
      unsupported: None,
    });
  }
  match name.strip_prefix(ERRORS) {
    Some("StalePrompt") => CallError::Stale,
    Some("NotAuthorized") => CallError::Failed(Failure {
      kind: FailureKind::NotAuthorized,
      detail: name.to_owned(),
      server: None,
      unsupported: None,
    }),
    Some("Rejected") => CallError::Failed(
      description
        .and_then(|text| serde_json::from_str::<Failure>(text).ok())
        .unwrap_or_else(|| internal(name)),
    ),
    _ => CallError::Failed(internal(name)),
  }
}

/// The name and description of an error reply: zbus reports a name that `fdo::Error` defines as
/// `Error::FDO`, any other as `Error::MethodError`.
fn reply_error(error: &zbus::Error) -> Option<(String, Option<&str>)> {
  use zbus::DBusError as _;
  match error {
    zbus::Error::MethodError(name, description, _) => Some((name.to_string(), description.as_deref())),
    zbus::Error::FDO(error) => Some((error.name().to_string(), error.description())),
    _ => None,
  }
}

/// A decode error without the input: serde's messages can quote the value they refused.
fn undecodable(member: &str, error: &serde_json::Error) -> CallError {
  CallError::Failed(internal(format!(
    "{member}: undecodable reply ({:?} at line {} column {})",
    error.classify(),
    error.line(),
    error.column()
  )))
}

fn gone(name: &str) -> bool {
  name
    .strip_prefix(DBUS_ERRORS)
    .is_some_and(|short| GONE.contains(&short))
}

/// An ungated call within [`READ_LIMIT`].
async fn read<T>(member: &str, call: impl Future<Output = Result<T, CallError>>) -> Result<T, CallError> {
  tokio::time::timeout(READ_LIMIT, call).await.unwrap_or_else(|_| {
    Err(CallError::Failed(internal(format!(
      "{member}: no reply within {} s",
      READ_LIMIT.as_secs()
    ))))
  })
}

fn decode<R: DeserializeOwned + zbus::Type>(member: &str, reply: &Message) -> Result<R, CallError> {
  reply
    .body()
    .deserialize::<R>()
    .map_err(|e| CallError::Failed(internal(format!("{member}: unexpected reply signature: {e}"))))
}

fn parse<T: DeserializeOwned>(member: &str, text: String) -> Result<T, CallError> {
  let text = Zeroizing::new(text);
  serde_json::from_str(&text).map_err(|e| undecodable(member, &e))
}

/// A state in which an engine that this version does not know is `None`. gp-protocol's own types refuse the
/// whole state for such a name, and the window would miss the connection.
fn service_state(text: &str) -> serde_json::Result<ServiceState> {
  serde_json::from_str(text).or_else(|error| {
    let mut state: Value = serde_json::from_str(text)?;
    if let Some(info) = state.pointer_mut("/state/info").and_then(Value::as_object_mut) {
      info.retain(|field, value| {
        !matches!(field.as_str(), "engine" | "advisedEngine") || Option::<TunnelEngine>::deserialize(&*value).is_ok()
      });
    }
    serde_json::from_value(state).map_err(|_| error)
  })
}

/// Whether a call may start the service through D-Bus activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
  Allowed,
  /// Only a running service answers.
  Never,
}

/// The gate (design 3.1) and what the backend answered with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GateRead {
  pub gate: BackendGate,
  pub info: Option<BackendInfo>,
}

impl GateRead {
  fn without_info(gate: BackendGate) -> Self {
    Self { gate, info: None }
  }
}

/// A running backend that lists the feature `proxy`.
pub(crate) struct ProxyBackend {
  /// Its unique name.
  owner: String,
  /// It lists `tunnelEngine` too, so it runs the engine that an identity asks for.
  pub takes_engine: bool,
}

/// The one D-Bus connection of the process (R25), shared by the session actor and the editor's probes.
#[derive(Clone)]
pub(crate) struct Backend {
  conn: Connection,
  dbus: zbus::fdo::DBusProxy<'static>,
  service: zbus::Proxy<'static>,
  properties: zbus::Proxy<'static>,
}

impl Backend {
  pub(crate) async fn connect(bus: Bus) -> zbus::Result<Self> {
    let conn = match bus {
      Bus::System => Connection::system().await?,
      Bus::Session => Connection::session().await?,
    };
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let service = proxy(&conn, INTERFACE).await?;
    let properties = proxy(&conn, PROPERTIES).await?;
    Ok(Self {
      conn,
      dbus,
      service,
      properties,
    })
  }

  /// A gated call that begins something and may start the service: `Probe`, `ConnectAuth`. A proxy in
  /// `target` goes only to the running backend that said it takes one.
  async fn starting<B: Serialize + DynamicType>(
    &self,
    member: &str,
    target: &Target,
    body: &B,
  ) -> Result<Message, CallError> {
    let destination = match target.proxy {
      Some(_) => self.takes_proxy().await?.owner,
      None => BUS_NAME.to_owned(),
    };
    self
      .conn
      .call_method(Some(destination.as_str()), OBJECT_PATH, Some(INTERFACE), member, body)
      .await
      .map_err(|e| call_error(&e))
  }

  /// The backend, when it lists the feature `proxy`; may start the service. What the gate read earlier can be
  /// of a backend replaced since.
  pub(crate) async fn takes_proxy(&self) -> Result<ProxyBackend, CallError> {
    read("Features", async {
      let reply = self
        .conn
        .call_method(Some(BUS_NAME), OBJECT_PATH, Some(PROPERTIES), "GetAll", &(INTERFACE,))
        .await
        .map_err(|e| call_error(&e))?;
      let GateRead { gate, info } = answered(decode("Features", &reply)?);
      let info = info.filter(|info| gate == BackendGate::Ok && info.has(features::PROXY));
      let owner = reply.header().sender().map(ToString::to_string);
      let (info, owner) = info.zip(owner).ok_or(CallError::NoProxy)?;
      Ok(ProxyBackend {
        owner,
        takes_engine: info.has(features::TUNNEL_ENGINE),
      })
    })
    .await
  }

  /// A call about the running service with `NO_AUTO_START`: a backend that left stays gone and the
  /// call fails with `backendStopped` (R7).
  async fn running<B, R>(&self, member: &str, body: &B) -> Result<R, CallError>
  where
    B: Serialize + DynamicType,
    R: for<'d> DynamicDeserialize<'d>,
  {
    self
      .service
      .call_with_flags(member, MethodFlags::NO_AUTO_START, body)
      .await
      .map_err(|e| call_error(&e))?
      .ok_or_else(|| CallError::Failed(internal(format!("{member}: no reply"))))
  }

  async fn running_json<B, T>(&self, member: &str, body: &B) -> Result<T, CallError>
  where
    B: Serialize + DynamicType,
    T: DeserializeOwned,
  {
    parse(member, self.running::<_, String>(member, body).await?)
  }

  /// Two passes, so no buffer that grew leaves a copy of a secret behind.
  fn json(value: &impl Serialize) -> Result<Zeroizing<String>, CallError> {
    let encoding = |e: serde_json::Error| CallError::Failed(internal(format!("request not encoded: {e}")));
    let mut size = ByteCount(0);
    serde_json::to_writer(&mut size, value).map_err(encoding)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(size.0));
    serde_json::to_writer(&mut *bytes, value).map_err(encoding)?;
    String::from_utf8(std::mem::take(&mut *bytes))
      .map(Zeroizing::new)
      .map_err(|e| {
        drop(Zeroizing::new(e.into_bytes()));
        CallError::Failed(internal("request not encoded as UTF-8"))
      })
  }

  pub(crate) async fn probe(&self, request: &ProbeRequest) -> Result<ProbeReply, CallError> {
    let json = Self::json(request)?;
    let reply = self.starting("Probe", &request.target, &(json.as_str(),)).await?;
    parse("Probe", decode::<String>("Probe", &reply)?)
  }

  /// The attempt id and the unique name of the backend that took it, which can be one this call
  /// started.
  pub(crate) async fn connect_auth(&self, request: &ConnectAuthRequest) -> Result<(u64, Option<String>), CallError> {
    let json = Self::json(request)?;
    let reply = self.starting("ConnectAuth", &request.target, &(json.as_str(),)).await?;
    let owner = reply.header().sender().map(ToString::to_string);
    Ok((decode("ConnectAuth", &reply)?, owner))
  }

  pub(crate) async fn disconnect(&self) -> Result<(), CallError> {
    self.running("Disconnect", &()).await
  }

  pub(crate) async fn answer(&self, prompt_id: u64, answer: &PromptAnswer) -> Result<(), CallError> {
    let json = Self::json(answer)?;
    self.running("Answer", &(prompt_id, json.as_str())).await
  }

  pub(crate) async fn extend_session(&self) -> Result<(), CallError> {
    self.running("ExtendSession", &()).await
  }

  pub(crate) async fn take_issued_sign_in(&self, attempt: u64) -> Result<Option<SavedSignIn>, CallError> {
    self.running_json("TakeIssuedSignIn", &(attempt,)).await
  }

  pub(crate) async fn prompt_details(&self, prompt_id: u64) -> Result<AuthPrompt, CallError> {
    self.running_json("PromptDetails", &(prompt_id,)).await
  }

  /// `State()` of the backend `owner` names. A unique name is never activated, so this starts nothing.
  /// With the state comes the reply's place in what this connection received: that owner's signals
  /// received before it are older than the state.
  pub(crate) async fn state(&self, owner: &str) -> Result<(ServiceState, Sequence), CallError> {
    read("State", async {
      let reply = self
        .conn
        .call_method(Some(owner), OBJECT_PATH, Some(INTERFACE), "State", &())
        .await
        .map_err(|e| call_error(&e))?;
      let text = Zeroizing::new(decode::<String>("State", &reply)?);
      let state = service_state(&text).map_err(|e| undecodable("State", &e))?;
      Ok((state, reply.recv_position()))
    })
    .await
  }

  pub(crate) async fn statistics(&self) -> Result<Option<TunnelStatistics>, CallError> {
    read("Statistics", self.running_json("Statistics", &())).await
  }

  /// Ungated, and starts the service: the list is read after an unlock and on the editor's request.
  pub(crate) async fn vpnc_scripts(&self) -> Result<Vec<String>, CallError> {
    read("VpncScripts", async {
      let reply = self
        .conn
        .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), "VpncScripts", &())
        .await
        .map_err(|e| call_error(&e))?;
      decode("VpncScripts", &reply)
    })
    .await
  }

  /// The unique name that owns the bus name, if any; never starts the service.
  pub(crate) async fn owner(&self) -> Option<String> {
    self
      .dbus
      .get_name_owner(bus_name())
      .await
      .ok()
      .map(|owner| owner.to_string())
  }

  /// The gate of design 3.1 from the `GPService2` properties: `ProtocolRange` through `negotiate`, and
  /// `Version` beside it. With [`Activation::Never`], `None` when no backend runs to answer.
  pub(crate) async fn gate(&self, activation: Activation) -> Option<GateRead> {
    let owned = self.dbus.name_has_owner(bus_name()).await.unwrap_or(false);
    if !owned && activation == Activation::Never {
      return None;
    }
    let activatable = owned
      || self
        .dbus
        .list_activatable_names()
        .await
        .is_ok_and(|names| names.iter().any(|n| n.as_str() == BUS_NAME));
    if !activatable {
      return Some(GateRead::without_info(BackendGate::Missing));
    }
    let flags = match activation {
      Activation::Allowed => Default::default(),
      Activation::Never => MethodFlags::NO_AUTO_START,
    };
    let reply = tokio::time::timeout(
      READ_LIMIT,
      self
        .properties
        .call_with_flags::<_, _, HashMap<String, OwnedVariant>>("GetAll", flags, &(INTERFACE,)),
    )
    .await
    .unwrap_or_else(|_| Err(zbus::Error::Failure("no reply".into())));
    match reply {
      Ok(properties) => Some(answered(properties.unwrap_or_default())),
      Err(e) => match reply_error(&e) {
        Some((name, _)) => match name.strip_prefix(DBUS_ERRORS) {
          Some("UnknownInterface" | "UnknownProperty" | "InvalidArgs" | "UnknownObject" | "UnknownMethod") => {
            Some(GateRead::without_info(BackendGate::TooOld))
          }
          _ if activation == Activation::Never && gone(&name) => None,
          _ => {
            tracing::warn!("ProtocolRange not read: {name}");
            Some(GateRead::without_info(BackendGate::Missing))
          }
        },
        None => {
          tracing::warn!("ProtocolRange not read: {e}");
          Some(GateRead::without_info(BackendGate::Missing))
        }
      },
    }
  }

  /// `StateChanged` the owner of the bus name broadcasts. Any client can also send one straight to this
  /// connection, and zbus does not check a well-known sender, so [`Backend::state_of`] checks the sender
  /// against the owner the session knows.
  pub(crate) async fn state_changes(&self) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
      .msg_type(Type::Signal)
      .sender(BUS_NAME)
      .interface(INTERFACE)
      .member("StateChanged")
      .path(OBJECT_PATH)
      .build()?;
    MessageStream::for_match_rule(rule, &self.conn, None).await
  }

  /// `NameOwnerChanged` for the bus name; [`Backend::owner_change`] takes it from the bus driver only,
  /// whatever zbus filters.
  pub(crate) async fn owner_changes(&self) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
      .msg_type(Type::Signal)
      .sender(DBUS)
      .interface(DBUS)
      .member("NameOwnerChanged")
      .arg(0, BUS_NAME)
      .build()?;
    MessageStream::for_match_rule(rule, &self.conn, None).await
  }

  /// The state in a `StateChanged` signal, when the current owner of the bus name sent it: any local
  /// client can send a signal with this interface.
  pub(crate) fn state_of(message: &Message, owner: Option<&str>) -> Option<ServiceState> {
    let header = message.header();
    let sender = header.sender()?;
    if Some(sender.as_str()) != owner {
      tracing::debug!("StateChanged from {sender}, which does not own {BUS_NAME}: ignored");
      return None;
    }
    let text = Zeroizing::new(message.body().deserialize::<String>().ok()?);
    service_state(&text)
      .inspect_err(|e| tracing::warn!("StateChanged not decoded: {:?}", e.classify()))
      .ok()
  }

  /// `(old, new)` owners from a `NameOwnerChanged` the bus sent; empty strings mean none.
  pub(crate) fn owner_change(message: &Message) -> Option<(String, String)> {
    let header = message.header();
    let sender = header.sender()?;
    if sender.as_str() != DBUS {
      tracing::debug!("NameOwnerChanged from {sender}, which is not the bus: ignored");
      return None;
    }
    let (name, old, new) = message.body().deserialize::<(String, String, String)>().ok()?;
    (name == BUS_NAME).then_some((old, new))
  }
}

struct ByteCount(usize);

impl std::io::Write for ByteCount {
  fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
    self.0 += buf.len();
    Ok(buf.len())
  }

  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }
}

async fn proxy(conn: &Connection, interface: &'static str) -> zbus::Result<zbus::Proxy<'static>> {
  zbus::proxy::Builder::new(conn)
    .destination(BUS_NAME)
    .path(OBJECT_PATH)
    .interface(interface)
    .cache_properties(CacheProperties::No)
    .build()
    .await
}

/// The gate from the properties a `GPService2` answered with; a range missing or of another type is a
/// backend older than 1.7.0, and `Features` missing or of another type is a backend that has none.
fn answered(mut properties: HashMap<String, OwnedVariant>) -> GateRead {
  let protocol = properties
    .remove("ProtocolRange")
    .and_then(|value| <(u32, u32)>::try_from(value).ok());
  let version = properties
    .remove("Version")
    .and_then(|value| String::try_from(value).ok());
  let features = properties
    .remove("Features")
    .and_then(|value| Vec::<String>::try_from(value).ok())
    .unwrap_or_default();
  let gate = match protocol.map(|(min, max)| protocol::negotiate(min, max)) {
    Some(Compat::Ok(_)) => BackendGate::Ok,
    Some(Compat::PeerTooNew) => BackendGate::TooNew,
    Some(Compat::PeerTooOld) | None => BackendGate::TooOld,
  };
  let info = protocol.zip(version).map(|(protocol, version)| BackendInfo {
    version,
    protocol,
    features,
  });
  GateRead { gate, info }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;
  use crate::protocol::RejectedField;

  /// The error zbus makes of an error reply named `name`.
  fn method_error(name: &str, description: Option<&str>) -> zbus::Error {
    let call = Message::method_call("/", "Ping").build(&()).unwrap();
    let reply = Message::error(&call.header(), name);
    let reply = match description {
      Some(text) => reply.build(&(text,)),
      None => reply.build(&()),
    };
    zbus::Error::from(reply.unwrap())
  }

  #[test]
  fn error_mapping() {
    let denied = call_error(&method_error(
      "io.github.techneut92.GPService2.Error.NotAuthorized",
      None,
    ));
    assert!(matches!(
      denied,
      CallError::Failed(Failure {
        kind: FailureKind::NotAuthorized,
        ..
      })
    ));
    assert_eq!(
      call_error(&method_error(
        "io.github.techneut92.GPService2.Error.StalePrompt",
        Some("old")
      )),
      CallError::Stale
    );
    let failure = Failure {
      kind: FailureKind::RequestRejected {
        field: RejectedField::VpncScript,
      },
      detail: "not allowlisted".into(),
      server: None,
      unsupported: None,
    };
    let rejected = method_error(
      "io.github.techneut92.GPService2.Error.Rejected",
      Some(&serde_json::to_string(&failure).unwrap()),
    );
    assert_eq!(call_error(&rejected), CallError::Failed(failure));
    let busy = call_error(&method_error(
      "io.github.techneut92.GPService2.Error.Busy",
      Some("an attempt runs"),
    ));
    assert_eq!(
      busy,
      CallError::Failed(internal("io.github.techneut92.GPService2.Error.Busy"))
    );
    let denied_v5 = call_error(&method_error("org.freedesktop.DBus.Error.AccessDenied", None));
    assert_eq!(
      denied_v5,
      CallError::Failed(internal("org.freedesktop.DBus.Error.AccessDenied"))
    );
    for gone in ["NoReply", "ServiceUnknown", "NameHasNoOwner"] {
      let name = format!("org.freedesktop.DBus.Error.{gone}");
      let CallError::Failed(failure) = call_error(&method_error(&name, Some("gone"))) else {
        panic!("{gone} is not a failure");
      };
      assert_eq!(failure.kind, FailureKind::BackendStopped, "{gone}");
    }
  }

  #[test]
  fn the_gate_keeps_version_and_range() {
    let properties = |range: Option<OwnedVariant>, version: Option<&str>| {
      let mut map = HashMap::new();
      if let Some(range) = range {
        map.insert("ProtocolRange".to_owned(), range);
      }
      if let Some(version) = version {
        map.insert(
          "Version".to_owned(),
          OwnedVariant::from(zbus::Str::from(version.to_owned())),
        );
      }
      answered(map)
    };
    let range = |min: u32, max: u32| Some(OwnedVariant::try_from(zbus::Structure::from((min, max))).unwrap());
    let info = |protocol| {
      Some(BackendInfo {
        version: "1.7.0 (abc)".into(),
        protocol,
        features: Vec::new(),
      })
    };
    assert_eq!(
      properties(range(5, 6), Some("1.7.0 (abc)")),
      GateRead {
        gate: BackendGate::Ok,
        info: info((5, 6))
      }
    );
    assert_eq!(
      properties(range(5, 5), Some("1.7.0 (abc)")),
      GateRead {
        gate: BackendGate::TooOld,
        info: info((5, 5))
      }
    );
    assert_eq!(
      properties(range(7, 7), None),
      GateRead::without_info(BackendGate::TooNew)
    );
    assert_eq!(
      properties(None, Some("1.7.0 (abc)")),
      GateRead::without_info(BackendGate::TooOld)
    );
    assert_eq!(
      properties(Some(OwnedVariant::from(6_u32)), Some("1.7.0 (abc)")),
      GateRead::without_info(BackendGate::TooOld)
    );
  }

  #[test]
  fn features_missing_or_of_another_type_are_none() {
    let read = |features: Option<OwnedVariant>| {
      let mut map = HashMap::from([
        (
          "ProtocolRange".to_owned(),
          OwnedVariant::try_from(zbus::Structure::from((5_u32, 6_u32))).unwrap(),
        ),
        ("Version".to_owned(), OwnedVariant::from(zbus::Str::from("1.8.0 (abc)"))),
      ]);
      map.extend(features.map(|value| ("Features".to_owned(), value)));
      let read = answered(map);
      assert_eq!(read.gate, BackendGate::Ok);
      read.info.unwrap()
    };
    let names = |names: &[&str]| OwnedVariant::try_from(zbus::Array::from(names.to_vec())).unwrap();
    let info = read(Some(names(&["tunnelEngine", "aLaterOne"])));
    assert_eq!(info.features, ["tunnelEngine", "aLaterOne"]);
    assert!(info.has(protocol::features::TUNNEL_ENGINE) && !info.has(protocol::features::PROXY));
    for none in [
      None,
      Some(names(&[])),
      Some(OwnedVariant::from(zbus::Str::from("tunnelEngine"))),
      Some(OwnedVariant::try_from(zbus::Array::from(vec![1_u32])).unwrap()),
    ] {
      let info = read(none);
      assert!(info.features.is_empty() && !info.has(protocol::features::TUNNEL_ENGINE));
    }
  }

  #[test]
  fn requests_fill_a_buffer_of_their_size() {
    let request = vec!["secret".repeat(16); 6];
    let json = Backend::json(&request).unwrap();
    assert_eq!(*json, serde_json::to_string(&request).unwrap());
    assert_eq!(json.capacity(), json.len());
  }

  #[test]
  fn owner_changes_count_only_from_the_bus() {
    let change = |sender: &str| {
      let message = Message::signal("/org/freedesktop/DBus", DBUS, "NameOwnerChanged")
        .sender(sender)
        .build(&(BUS_NAME, ":1.5", ""))
        .unwrap();
      Backend::owner_change(&message)
    };
    assert_eq!(change(DBUS), Some((":1.5".to_owned(), String::new())));
    assert_eq!(change(":1.9"), None);
  }

  #[test]
  fn an_engine_of_a_later_backend_leaves_the_state_readable() {
    use crate::protocol::VpnState;
    let read = |kind: &str, engine: &str, advised: &str, mtu: Value| {
      let gateway = json!({"name": "EU-West", "address": "gw1.example.com"});
      let info = json!({
        "portal": "vpn.example.com", "gateway": gateway, "gateways": [gateway], "establishedAt": 1, "session": null,
        "tunnel": {"interface": "tun0", "ipv4": null, "ipv6": null, "gatewayIp": "192.0.2.10", "dns": [],
          "searchDomains": [], "splitDns": [], "includedRoutes": [], "excludedRoutes": [], "mtu": mtu,
          "truncated": false},
        "transport": "esp", "skipped": [], "signIn": "interactive", "engine": engine, "advisedEngine": advised
      });
      let state = json!({"attempt": 3, "state": {"kind": kind, "retry": 1, "givesUpAt": 0, "info": info}});
      let message = Message::signal(OBJECT_PATH, INTERFACE, "StateChanged")
        .sender(":1.5")
        .build(&(state.to_string(),))
        .unwrap();
      Backend::state_of(&message, Some(":1.5"))
    };
    let (native, openconnect) = (Some(TunnelEngine::Native), Some(TunnelEngine::Openconnect));
    for kind in ["connected", "reconnecting"] {
      for (engine, advised, expected) in [
        ("openconnect", "native", (openconnect, native)),
        ("openconnect", "other", (openconnect, None)),
        ("other", "native", (None, native)),
        ("other", "other", (None, None)),
      ] {
        let state = read(kind, engine, advised, json!(1400)).expect("a state");
        let (VpnState::Connected { info } | VpnState::Reconnecting { info, .. }) = state.state else {
          panic!("not {kind}");
        };
        assert_eq!((state.attempt, info.tunnel.mtu), (3, 1400));
        assert_eq!(
          (info.engine, info.advised_engine),
          expected,
          "{kind} {engine} {advised}"
        );
      }
      assert_eq!(read(kind, "other", "other", json!("large")), None);
    }
  }

  #[test]
  fn decode_errors_never_quote_the_input() {
    let error = serde_json::from_str::<u64>("\"cookie-ABCDEF\"").unwrap_err();
    let CallError::Failed(failure) = undecodable("TakeIssuedSignIn", &error) else {
      panic!("not a failure");
    };
    assert!(!failure.detail.contains("cookie-ABCDEF"), "{}", failure.detail);
  }
}
