//! The mock on a D-Bus bus: it owns the name of the backend and serves the objects of both protocols.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use futures::StreamExt;
use gp_protocol::{
  AuthPrompt, ConnectAuthRequest, ProbeReply, ProbeRequest, PromptAnswer, SavedSignIn, ServiceState, v5,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::task::JoinHandle;
use zbus::fdo::NameOwnerChangedStream;
use zbus::message::{Header, Message};
use zbus::names::{BusName, ErrorName};
use zbus::object_server::SignalEmitter;

use super::{Bus, Input, STATE_CHANGED, Shared, StartError, VPN_STATE_CHANGED, decode, lock, v5_json};
use crate::record::Event;
use crate::scenario::{Member, MockError};
use crate::{BUS_NAME, OBJECT_PATH};

impl zbus::DBusError for MockError {
  fn create_reply(&self, call: &Header<'_>) -> zbus::Result<Message> {
    Message::error(call, self.name()).build(&(self.message.as_str(),))
  }

  fn name(&self) -> ErrorName<'_> {
    ErrorName::try_from(self.name.as_str())
      .unwrap_or_else(|_| ErrorName::from_static_str_unchecked("org.freedesktop.DBus.Error.Failed"))
  }

  fn description(&self) -> Option<&str> {
    Some(&self.message)
  }
}

/// Encodes a scenario reply through its gp-protocol type, so the wire text is the type's own.
fn encode<T: DeserializeOwned + Serialize>(value: Value) -> Result<String, MockError> {
  serde_json::from_value::<T>(value)
    .and_then(|typed| serde_json::to_string(&typed))
    .map_err(|err| MockError::failed(format!("gp-mock-service: the scenario reply does not fit: {err}")))
}

/// What the interface objects of one instance hold.
#[derive(Clone)]
struct Link {
  shared: Arc<Shared>,
  generation: u64,
}

impl Link {
  async fn call(
    &self,
    member: Member,
    header: &Header<'_>,
    args: Vec<(&str, Value)>,
    invalid: Option<String>,
  ) -> Result<Value, MockError> {
    let sender = header.sender().map(ToString::to_string);
    self.shared.call(self.generation, member, sender, args, invalid).await
  }

  fn read(&self, member: Member, header: Option<&Header<'_>>) {
    let sender = header.and_then(|h| h.sender()).map(ToString::to_string);
    self.shared.read(member, sender);
  }
}

impl Deref for Link {
  type Target = Shared;

  fn deref(&self) -> &Shared {
    &self.shared
  }
}

struct V5(Link);

#[zbus::interface(name = "io.github.techneut92.GPService1")]
impl V5 {
  async fn connect(&self, #[zbus(header)] header: Header<'_>, request: String) -> Result<(), MockError> {
    let (request, invalid) = decode::<v5::ConnectRequest>(&request);
    self
      .0
      .call(Member::V5Connect, &header, vec![("request", request)], invalid)
      .await
      .map(drop)
  }

  async fn disconnect(&self, #[zbus(header)] header: Header<'_>) -> Result<(), MockError> {
    self
      .0
      .call(Member::V5Disconnect, &header, Vec::new(), None)
      .await
      .map(drop)
  }

  async fn probe(&self, #[zbus(header)] header: Header<'_>, request: String) -> Result<String, MockError> {
    let (request, invalid) = decode::<v5::ProbeRequest>(&request);
    let reply = self
      .0
      .call(Member::V5Probe, &header, vec![("request", request)], invalid)
      .await?;
    encode::<v5::ProbeReply>(reply)
  }

  async fn connect_auth(&self, #[zbus(header)] header: Header<'_>, request: String) -> Result<(), MockError> {
    let (request, invalid) = decode::<v5::ConnectAuthRequest>(&request);
    self
      .0
      .call(Member::V5ConnectAuth, &header, vec![("request", request)], invalid)
      .await
      .map(drop)
  }

  async fn submit_mfa(&self, #[zbus(header)] header: Header<'_>, code: String) -> Result<(), MockError> {
    let args = vec![("code", Value::String(code))];
    self.0.call(Member::V5SubmitMfa, &header, args, None).await.map(drop)
  }

  async fn select_gateway(&self, #[zbus(header)] header: Header<'_>, gateway: String) -> Result<(), MockError> {
    let args = vec![("gateway", Value::String(gateway))];
    self
      .0
      .call(Member::V5SelectGateway, &header, args, None)
      .await
      .map(drop)
  }

  async fn resend_mfa(&self, #[zbus(header)] header: Header<'_>) -> Result<(), MockError> {
    self
      .0
      .call(Member::V5ResendMfa, &header, Vec::new(), None)
      .await
      .map(drop)
  }

  async fn status(&self, #[zbus(header)] header: Header<'_>) -> String {
    self.0.read(Member::V5Status, Some(&header));
    v5_json(&lock(&self.0.state))
  }

  #[zbus(signal)]
  async fn vpn_state_changed(emitter: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;
}

struct V6(Link);

#[zbus::interface(name = "io.github.techneut92.GPService2")]
impl V6 {
  #[zbus(property)]
  async fn protocol_range(&self, #[zbus(header)] header: Option<Header<'_>>) -> (u32, u32) {
    self.0.read(Member::V6ProtocolRange, header.as_ref());
    lock(&self.0.props).protocol_range
  }

  #[zbus(property)]
  async fn version(&self, #[zbus(header)] header: Option<Header<'_>>) -> String {
    self.0.read(Member::V6Version, header.as_ref());
    lock(&self.0.props).version.clone()
  }

  #[zbus(property)]
  async fn features(&self, #[zbus(header)] header: Option<Header<'_>>) -> zbus::fdo::Result<Vec<String>> {
    self.0.read(Member::V6Features, header.as_ref());
    lock(&self.0.props)
      .features
      .clone()
      .ok_or_else(|| zbus::fdo::Error::UnknownProperty("Features".into()))
  }

  async fn probe(&self, #[zbus(header)] header: Header<'_>, request: String) -> Result<String, MockError> {
    let (request, invalid) = decode::<ProbeRequest>(&request);
    let reply = self
      .0
      .call(Member::V6Probe, &header, vec![("request", request)], invalid)
      .await?;
    encode::<ProbeReply>(reply)
  }

  async fn connect_auth(&self, #[zbus(header)] header: Header<'_>, request: String) -> Result<u64, MockError> {
    let (request, invalid) = decode::<ConnectAuthRequest>(&request);
    let reply = self
      .0
      .call(Member::V6ConnectAuth, &header, vec![("request", request)], invalid)
      .await?;
    reply
      .as_u64()
      .ok_or_else(|| MockError::failed("gp-mock-service: the scenario reply is no attempt id"))
  }

  async fn disconnect(&self, #[zbus(header)] header: Header<'_>) -> Result<(), MockError> {
    self
      .0
      .call(Member::V6Disconnect, &header, Vec::new(), None)
      .await
      .map(drop)
  }

  async fn answer(&self, #[zbus(header)] header: Header<'_>, prompt_id: u64, answer: String) -> Result<(), MockError> {
    let (answer, invalid) = decode::<PromptAnswer>(&answer);
    let args = vec![("promptId", Value::from(prompt_id)), ("answer", answer)];
    self.0.call(Member::V6Answer, &header, args, invalid).await.map(drop)
  }

  async fn extend_session(&self, #[zbus(header)] header: Header<'_>) -> Result<(), MockError> {
    self
      .0
      .call(Member::V6ExtendSession, &header, Vec::new(), None)
      .await
      .map(drop)
  }

  async fn take_issued_sign_in(&self, #[zbus(header)] header: Header<'_>, attempt: u64) -> Result<String, MockError> {
    let args = vec![("attempt", Value::from(attempt))];
    let reply = self.0.call(Member::V6TakeIssuedSignIn, &header, args, None).await?;
    encode::<Option<SavedSignIn>>(reply)
  }

  async fn prompt_details(&self, #[zbus(header)] header: Header<'_>, prompt_id: u64) -> Result<String, MockError> {
    let args = vec![("promptId", Value::from(prompt_id))];
    let reply = self.0.call(Member::V6PromptDetails, &header, args, None).await?;
    encode::<AuthPrompt>(reply)
  }

  async fn state(&self, #[zbus(header)] header: Header<'_>) -> String {
    self.0.read(Member::V6State, Some(&header));
    serde_json::to_string(&*lock(&self.0.state)).unwrap_or_default()
  }

  async fn statistics(&self, #[zbus(header)] header: Header<'_>) -> String {
    self.0.read(Member::V6Statistics, Some(&header));
    serde_json::to_string(&self.0.statistics()).unwrap_or_default()
  }

  async fn vpnc_scripts(&self, #[zbus(header)] header: Header<'_>) -> Vec<String> {
    self.0.read(Member::V6VpncScripts, Some(&header));
    lock(&self.0.props).vpnc_scripts.clone()
  }

  #[zbus(signal)]
  async fn state_changed(emitter: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;
}

/// One claim of the bus name: the connection and its watch on the controller and the connection.
pub(super) struct Instance {
  conn: zbus::Connection,
  dbus: zbus::fdo::DBusProxy<'static>,
  watcher: JoinHandle<()>,
}

impl Instance {
  pub(super) async fn start(shared: &Arc<Shared>, generation: u64) -> Result<Self, StartError> {
    let link = Link {
      shared: Arc::clone(shared),
      generation,
    };
    let mut builder = match &shared.bus {
      Bus::Session => zbus::connection::Builder::session(),
      Bus::Address(address) => zbus::connection::Builder::address(address.as_str()),
    };
    if shared.serve.v5 {
      builder = builder.serve_at(OBJECT_PATH, V5(link.clone()));
    }
    if shared.serve.v6 {
      builder = builder.serve_at(OBJECT_PATH, V6(link));
    }
    let conn = builder
      .name(BUS_NAME)
      .allow_name_replacements(false)
      .replace_existing_names(false)
      .build()
      .await?;
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let owners = dbus.receive_name_owner_changed().await?;
    shared.live.store(generation, Ordering::SeqCst);
    let watcher = tokio::spawn(watch(Arc::clone(shared), conn.clone(), owners, generation));
    let unique_name = conn.unique_name().map(ToString::to_string).unwrap_or_default();
    shared.recorder.record(Event::Ready { unique_name });
    Ok(Self { conn, dbus, watcher })
  }

  /// Keeps `state` and sends its signals.
  pub(super) async fn emit(&self, shared: &Shared, state: ServiceState) -> Result<(), String> {
    let emitter = SignalEmitter::new(&self.conn, OBJECT_PATH).map_err(|err| err.to_string())?;
    let body = serde_json::to_string(&state).map_err(|err| err.to_string())?;
    let v5_body = v5_json(&state);
    *lock(&shared.state) = state;
    if shared.serve.v6 {
      shared.signal(STATE_CHANGED, &body);
      V6::state_changed(&emitter, &body)
        .await
        .map_err(|err| err.to_string())?;
    }
    if shared.serve.v5 && *lock(&shared.v5_sent) != v5_body {
      lock(&shared.v5_sent).clone_from(&v5_body);
      shared.signal(VPN_STATE_CHANGED, &v5_body);
      V5::vpn_state_changed(&emitter, &v5_body)
        .await
        .map_err(|err| err.to_string())?;
    }
    Ok(())
  }

  /// Whether the caller `name` is still on the bus. An error means the service lost the bus, which
  /// [`watch`] reports.
  pub(super) async fn has(&self, name: &str) -> bool {
    match BusName::try_from(name) {
      Ok(name) => !matches!(self.dbus.name_has_owner(name).await, Ok(false)),
      Err(_) => true,
    }
  }

  /// Leaves the bus: the name is free when this returns, and the unique name goes with the connection.
  pub(super) async fn stop(self) {
    let conn = self.conn.clone();
    drop(self);
    // Errors only mean the connection is already gone, and the name with it.
    let _ = conn.release_name(BUS_NAME).await;
    let _ = conn.close().await;
  }
}

impl Drop for Instance {
  fn drop(&mut self) {
    self.watcher.abort();
  }
}

async fn watch(shared: Arc<Shared>, conn: zbus::Connection, mut owners: NameOwnerChangedStream, generation: u64) {
  tokio::select! {
    () = conn.closed() => {}
    () = watch_controller(&shared, &mut owners, generation) => {}
  }
  shared.lost(generation);
}

async fn watch_controller(shared: &Shared, owners: &mut NameOwnerChangedStream, generation: u64) {
  while let Some(signal) = owners.next().await {
    let Ok(args) = signal.args() else { continue };
    if args.new_owner().is_none() && shared.controller_left(args.name().as_str()) {
      // The runner holds the receiver for as long as the mock runs.
      let _ = shared.inbox.send(Input::ControllerLost { generation });
    }
  }
}
