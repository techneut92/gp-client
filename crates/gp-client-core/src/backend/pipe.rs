//! The backend on Windows, over a named pipe with the frames of `gp_protocol::pipe`. One task owns the
//! connection: it looks for the backend, checks who serves the pipe, says `Hello` and carries the calls, and
//! after the end of a connection it looks again. Each connection counts as a backend of its own, `pipe:1`,
//! then `pipe:2`, as each owner of the bus name does on Linux. Nothing here starts the service. Requests and
//! replies lie here in buffers that are wiped, but tokio's pipe copies what goes through it into buffers of
//! its own, and frees them without that.

use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use zeroize::Zeroizing;

use super::{
  Activation, BackendEvent, CallError, GateRead, ProxyBackend, answered_error, encode, failure, internal, parse, read,
};
use crate::protocol::pipe::{
  Answer, Error as Refusal, Event, EventKind, Hello, HelloReply, MAX_FRAME_LEN, Method, RANGE, Reply, Request,
  ServiceMessage,
};
use crate::protocol::{
  AuthPrompt, ConnectAuthRequest, FailureKind, ProbeReply, ProbeRequest, PromptAnswer, SavedSignIn, ServiceState,
  Target, TunnelStatistics,
};
use crate::runtime::{Bus, Trust};
use crate::service;
use crate::single_instance;
use crate::system::BackendGate;

/// The installed service: its name in Windows, and that of its pipe.
const SERVICE: &str = "io.github.techneut92.GPService";
/// The owners that the pipe of a service can have, the system and the administrators. A user without their
/// rights can give a pipe neither of them.
const PRIVILEGED: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];
/// How long a backend that has just gone, or whose pipes are all taken, may stay away before the gate says that
/// it is missing: a service that is started again is back well within it.
const RESTART: Duration = Duration::from_secs(5);
/// Between two looks for a backend during [`RESTART`].
const SOON: Duration = Duration::from_millis(100);
/// Between two looks after that.
const LATER: Duration = Duration::from_secs(2);
/// For the answer to `Hello`.
const HELLO_LIMIT: Duration = Duration::from_secs(5);
/// For what a backend that has left still sent, which waits in the pipe.
const LAST_WORDS: Duration = Duration::from_secs(1);
/// The details of a `backendStopped`.
const NOT_RUNNING: &str = "the backend is not running";
const PIPE_ENDED: &str = "the backend ended before it answered";

fn stopped(detail: &str) -> CallError {
  CallError::Failed(failure(FailureKind::BackendStopped, detail))
}

/// A place in what the connection received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Position(u64);

/// What the task that owns the connection found.
#[derive(Clone)]
enum Link {
  /// Nothing yet, or the backend has just gone. It always becomes one of the others.
  Looking,
  Open(Arc<Connection>),
  /// A backend that speaks other versions of the protocol, which gets nothing after its `Hello`, or something
  /// that is not the backend, which gets nothing at all.
  Refused(GateRead),
  Missing,
}

impl Link {
  fn gate(&self) -> Option<GateRead> {
    match self {
      Self::Looking => None,
      Self::Open(connection) => Some(connection.gate.clone()),
      Self::Refused(gate) => Some(gate.clone()),
      Self::Missing => Some(GateRead::without_info(BackendGate::Missing)),
    }
  }
}

struct Connection {
  owner: String,
  gate: GateRead,
  ids: AtomicU64,
  calls: mpsc::UnboundedSender<Call>,
}

/// The result as JSON and its place, or the error of the backend.
type Outcome = Result<(Zeroizing<String>, Position), Refusal>;

struct Call {
  id: u64,
  frame: Zeroizing<Vec<u8>>,
  reply: oneshot::Sender<Outcome>,
}

impl Connection {
  /// Sends one request, whole also when the caller stops waiting, and waits for its reply.
  async fn call<R: DeserializeOwned>(
    &self,
    method: Method,
    params: &impl Serialize,
  ) -> Result<(R, Position), CallError> {
    let id = self.ids.fetch_add(1, Ordering::Relaxed);
    let frame = frame(&Request { id, method, params })?;
    let (reply, mut answered) = oneshot::channel();
    self
      .calls
      .send(Call { id, frame, reply })
      .map_err(|_| stopped(PIPE_ENDED))?;
    let outcome = tokio::select! {
      biased;
      outcome = &mut answered => outcome.ok(),
      // A queue that ends at the moment of the send can keep the call, and `reply` with it, which then nobody
      // drops. The calls that waited were told before the queue ended.
      () = self.calls.closed() => answered.try_recv().ok(),
    };
    match outcome {
      Some(Ok((mut json, at))) => Ok((parse(&format!("{method:?}"), std::mem::take(&mut *json))?, at)),
      Some(Err(error)) => Err(answered_error(&format!("{:?}", error.code), Some(&error.message))),
      None => Err(stopped(PIPE_ENDED)),
    }
  }
}

/// Where the events go, once the session asked for them. Held while the link changes, so that the owner given
/// with the events is the one they follow.
#[derive(Clone, Default)]
struct Subscriber(Arc<Mutex<Option<mpsc::UnboundedSender<BackendEvent>>>>);

impl Subscriber {
  fn lock(&self) -> MutexGuard<'_, Option<mpsc::UnboundedSender<BackendEvent>>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn send(&self, event: BackendEvent) {
    if let Some(events) = &*self.lock() {
      let _ = events.send(event);
    }
  }
}

pub(crate) struct Events(mpsc::UnboundedReceiver<BackendEvent>);

impl Events {
  /// The next owner change, state of the owner or gate without one; `None` when nothing looks for the backend
  /// any more. A wait that is dropped loses no event.
  pub(crate) async fn next(&mut self) -> Option<BackendEvent> {
    self.0.recv().await
  }
}

/// The one way to the backend (R25), shared by the session actor and the editor's probes. The connection ends
/// with the last of them.
#[derive(Clone)]
pub(crate) struct Backend {
  link: watch::Receiver<Link>,
  subscriber: Subscriber,
  /// Each is answered after a look that began later.
  looks: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

impl Backend {
  /// Begins to look for the backend, and does not wait for it.
  pub(crate) async fn connect(bus: &Bus) -> std::io::Result<Self> {
    match bus {
      Bus::System => Ok(Self::at(SERVICE, Trust::Service)),
      Bus::Session => Err(Error::new(ErrorKind::Unsupported, "there is no bus on Windows")),
      Bus::Pipe { name, trust } => Ok(Self::at(name, *trust)),
    }
  }

  fn at(name: &str, trust: Trust) -> Self {
    let (link, found) = watch::channel(Link::Looking);
    let (looks, asked) = mpsc::unbounded_channel();
    let subscriber = Subscriber::default();
    let supervisor = Supervisor {
      name: name.to_owned(),
      trust,
      link: link.clone(),
      subscriber: subscriber.clone(),
      looks: asked,
      connections: 0,
      missing_from: Instant::now(),
      patient: true,
      refused: None,
      complaint: None,
    };
    tokio::spawn(async move {
      tokio::select! {
        () = link.closed() => {}
        () = supervisor.run() => {}
      }
    });
    Self {
      link: found,
      subscriber,
      looks,
    }
  }

  /// What was found, after a wait while the backend may come back.
  async fn settled(&self) -> Link {
    let mut link = self.link.clone();
    let found = link.wait_for(|link| !matches!(link, Link::Looking)).await;
    found.map_or(Link::Missing, |link| link.clone())
  }

  /// For a call that begins something, and so waits for a backend that is on its way back.
  async fn coming(&self) -> Result<Arc<Connection>, CallError> {
    match self.settled().await {
      Link::Open(connection) => Ok(connection),
      _ => Err(stopped(NOT_RUNNING)),
    }
  }

  /// A proxy in `target` goes only over the connection whose backend said it takes one.
  async fn starting(&self, target: &Target) -> Result<Arc<Connection>, CallError> {
    match target.proxy {
      Some(_) => self.of(&self.takes_proxy().await?.owner),
      None => self.coming().await,
    }
  }

  /// For a call about the running backend: one that left stays gone (R7).
  fn running(&self) -> Result<Arc<Connection>, CallError> {
    match &*self.link.borrow() {
      Link::Open(connection) => Ok(Arc::clone(connection)),
      _ => Err(stopped(NOT_RUNNING)),
    }
  }

  fn of(&self, owner: &str) -> Result<Arc<Connection>, CallError> {
    self
      .running()
      .ok()
      .filter(|connection| connection.owner == owner)
      .ok_or_else(|| stopped(NOT_RUNNING))
  }

  /// The backend, when it lists the feature `proxy`. What the gate read earlier can be of a backend
  /// replaced since.
  pub(crate) async fn takes_proxy(&self) -> Result<ProxyBackend, CallError> {
    let connection = self.coming().await?;
    connection.gate.clone().takes_proxy(Some(connection.owner.clone()))
  }

  pub(crate) async fn probe(&self, request: &ProbeRequest) -> Result<ProbeReply, CallError> {
    let connection = self.starting(&request.target).await?;
    Ok(connection.call(Method::Probe, request).await?.0)
  }

  /// The attempt id and the name of the connection that took it.
  pub(crate) async fn connect_auth(&self, request: &ConnectAuthRequest) -> Result<(u64, Option<String>), CallError> {
    let connection = self.starting(&request.target).await?;
    let (id, _) = connection.call(Method::ConnectAuth, request).await?;
    Ok((id, Some(connection.owner.clone())))
  }

  pub(crate) async fn disconnect(&self) -> Result<(), CallError> {
    let ((), _) = self.running()?.call(Method::Disconnect, &()).await?;
    Ok(())
  }

  pub(crate) async fn answer(&self, prompt_id: u64, answer: &PromptAnswer) -> Result<(), CallError> {
    let answer = Answer {
      prompt_id,
      answer: answer.clone(),
    };
    let ((), _) = self.running()?.call(Method::Answer, &answer).await?;
    Ok(())
  }

  pub(crate) async fn extend_session(&self) -> Result<(), CallError> {
    let ((), _) = self.running()?.call(Method::ExtendSession, &()).await?;
    Ok(())
  }

  pub(crate) async fn take_issued_sign_in(&self, attempt: u64) -> Result<Option<SavedSignIn>, CallError> {
    Ok(self.running()?.call(Method::TakeIssuedSignIn, &attempt).await?.0)
  }

  pub(crate) async fn prompt_details(&self, prompt_id: u64) -> Result<AuthPrompt, CallError> {
    Ok(self.running()?.call(Method::PromptDetails, &prompt_id).await?.0)
  }

  /// `State()` over the connection `owner` names, and the reply's place in what it received: that owner's
  /// states received before it are older.
  pub(crate) async fn state(&self, owner: &str) -> Result<(ServiceState, Position), CallError> {
    read("State", async { self.of(owner)?.call(Method::State, &()).await }).await
  }

  pub(crate) async fn statistics(&self) -> Result<Option<TunnelStatistics>, CallError> {
    read("Statistics", async {
      Ok(self.running()?.call(Method::Statistics, &()).await?.0)
    })
    .await
  }

  /// Does not wait for a backend on its way back: the session reads this by itself, and a connect would wait
  /// behind it.
  pub(crate) async fn vpnc_scripts(&self) -> Result<Vec<String>, CallError> {
    read("VpncScripts", async {
      Ok(self.running()?.call(Method::VpncScripts, &()).await?.0)
    })
    .await
  }

  /// The events from now on, and the name of the connection now; waits for the first look.
  pub(crate) async fn events(&self) -> (Events, Option<String>) {
    self.settled().await;
    let (events, received) = mpsc::unbounded_channel();
    let mut subscriber = self.subscriber.lock();
    *subscriber = Some(events);
    let owner = self.running().ok().map(|connection| connection.owner.clone());
    (Events(received), owner)
  }

  /// The gate of design 3.1 from the answer to `Hello`. [`Activation::Allowed`] looks for a backend that was
  /// not there; with [`Activation::Never`], `None` when none runs to answer.
  pub(crate) async fn gate(&self, activation: Activation) -> Option<GateRead> {
    let mut link = self.link.clone();
    let found = link.borrow_and_update().clone();
    if activation == Activation::Never {
      return match found {
        Link::Looking | Link::Missing => None,
        found => found.gate(),
      };
    }
    if matches!(found, Link::Refused(_) | Link::Missing) {
      let (asked, looked) = oneshot::channel();
      let _ = self.looks.send(asked);
      tokio::select! {
        _ = looked => {}
        _ = link.changed() => {}
      }
    }
    self.settled().await.gate()
  }
}

/// Whether what serves the pipe may get requests. Runs before the first byte goes out. `name` is that of the
/// service in Windows.
fn check(trust: Trust, name: &str, pipe: &NamedPipeClient) -> Result<(), String> {
  let owner = single_instance::owner(pipe).map_err(|e| format!("its owner is unknown: {e}"))?;
  let passed = match trust {
    Trust::Service => {
      let process = single_instance::server_process(pipe).map_err(|e| format!("its process is unknown: {e}"))?;
      let service = service::process_of(name).map_err(|e| format!("the service is unknown: {e}"))?;
      privileged(&owner).and_then(|()| same_process(process, service))
    }
    #[cfg(debug_assertions)]
    Trust::Administrators => privileged(&owner),
    #[cfg(any(test, feature = "test-support"))]
    Trust::SameUser => {
      let own = single_instance::default_owner().map_err(|e| format!("our own user is unknown: {e}"))?;
      (owner == own).then_some(()).ok_or("another user serves it")
    }
  };
  passed.map_err(str::to_owned)
}

fn privileged(owner: &str) -> Result<(), &'static str> {
  let known = PRIVILEGED.contains(&owner);
  known
    .then_some(())
    .ok_or("neither the system nor the administrators own it")
}

/// The owner alone does not name the service: another program with the rights of an administrator has the same.
fn same_process(process: u32, service: Option<u32>) -> Result<(), &'static str> {
  match service {
    Some(service) if service == process => Ok(()),
    Some(_) => Err("the service is another process"),
    None => Err("the service does not run"),
  }
}

/// Why a look gave no connection.
enum Failed {
  /// No pipe of the name, or none that is free.
  Absent(Error),
  /// Something else than the backend has the name.
  Untrusted(String),
  Hello(Error),
}

/// Lives as long as a [`Backend`] does, and is the only writer of the link.
struct Supervisor {
  /// Of the pipe, and of the service that has to serve it.
  name: String,
  trust: Trust,
  link: watch::Sender<Link>,
  subscriber: Subscriber,
  looks: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
  connections: u64,
  /// From then on a backend that is not found is missing.
  missing_from: Instant,
  /// Whether the next backend that is there but does not serve gets [`RESTART`]. Only a connection that lasted
  /// as long gives that again: a backend that always leaves at once is as good as missing, and is not looked
  /// for all the time.
  patient: bool,
  /// Why the last pipe that could be opened got nothing. While the name is there and has no free pipe, that is
  /// still so: a program that serves its only pipe once leaves it busy.
  refused: Option<String>,
  /// What the last look logged, so that the same is not logged again.
  complaint: Option<String>,
}

impl Supervisor {
  async fn run(mut self) {
    let mut asked = Vec::new();
    loop {
      let found = self.look().await;
      self.refused = match &found {
        Err(Failed::Untrusted(reason)) => Some(reason.clone()),
        _ => None,
      };
      match found {
        Ok((pipe, hello)) => {
          let gate = GateRead::answered(Some(hello.range), Some(hello.version), hello.features);
          if gate.gate == BackendGate::Ok {
            asked.clear();
            let since = Instant::now();
            self.serve(pipe, gate).await;
            self.patient |= since.elapsed() >= RESTART;
            self.expect_soon();
            self.settle(Link::Missing);
          } else {
            self.show(Link::Refused(gate));
          }
        }
        Err(Failed::Untrusted(reason)) => {
          self.complain(format!("nothing sent to what serves the pipe of the backend: {reason}"));
          self.settle(Link::Refused(GateRead::without_info(BackendGate::Untrusted)));
        }
        Err(Failed::Hello(e)) => {
          self.complain(format!("no answer to Hello from the backend: {e}"));
          self.settle(Link::Missing);
        }
        Err(Failed::Absent(e)) => {
          if !single_instance::is(&e, ERROR_FILE_NOT_FOUND) {
            self.complain(format!("the pipe of the backend: {e}"));
          }
          if single_instance::is(&e, ERROR_PIPE_BUSY) {
            self.expect_soon();
          }
          self.settle(Link::Missing);
        }
      }
      asked.clear();
      let pause = if matches!(*self.link.borrow(), Link::Looking) {
        SOON
      } else {
        LATER
      };
      tokio::select! {
        () = tokio::time::sleep(pause) => {}
        Some(look) = self.looks.recv() => asked.push(look),
      }
      while let Ok(look) = self.looks.try_recv() {
        asked.push(look);
      }
    }
  }

  /// The backend was there just now, or is there for others.
  fn expect_soon(&mut self) {
    if std::mem::take(&mut self.patient) {
      self.missing_from = Instant::now() + RESTART;
    }
  }

  /// Shows that the backend is not there, once it had its time to come back. A service that stops has no
  /// process any more a moment before its pipe is gone.
  fn settle(&self, found: Link) {
    if Instant::now() >= self.missing_from {
      self.show(found);
    }
  }

  fn complain(&mut self, text: String) {
    if self.complaint.as_ref() != Some(&text) {
      tracing::warn!("{text}");
      self.complaint = Some(text);
    }
  }

  /// Opens the pipe, lets its server know who we are but not act as us, and says `Hello` to one that may be
  /// spoken to.
  async fn look(&self) -> Result<(NamedPipeClient, HelloReply), Failed> {
    let mut pipe = ClientOptions::new()
      .security_qos_flags(SECURITY_IDENTIFICATION)
      .open(single_instance::path(&self.name))
      .map_err(|e| match &self.refused {
        // The service lets in everyone who signed in at this machine.
        _ if single_instance::is(&e, ERROR_ACCESS_DENIED) => Failed::Untrusted("it does not let us in".to_owned()),
        Some(reason) if single_instance::is(&e, ERROR_PIPE_BUSY) => Failed::Untrusted(reason.clone()),
        _ => Failed::Absent(e),
      })?;
    check(self.trust, &self.name, &pipe).map_err(Failed::Untrusted)?;
    let hello = tokio::time::timeout(HELLO_LIMIT, hello(&mut pipe))
      .await
      .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
      .map_err(Failed::Hello)?;
    Ok((pipe, hello))
  }

  /// A finding without a connection. The session reads the gate by itself only from a backend that came.
  fn show(&self, found: Link) {
    let known = self.link.borrow().gate();
    let gate = found.gate().filter(|gate| known.as_ref() != Some(gate));
    self.publish(found, gate.map(BackendEvent::Gate));
  }

  fn change(&self, link: Link, old: &str, new: &str) {
    let event = BackendEvent::Owner {
      old: old.to_owned(),
      new: new.to_owned(),
    };
    self.publish(link, Some(event));
  }

  fn publish(&self, link: Link, event: Option<BackendEvent>) {
    let subscriber = self.subscriber.lock();
    self.link.send_replace(link);
    if let (Some(events), Some(event)) = (&*subscriber, event) {
      let _ = events.send(event);
    }
  }

  /// Carries the calls and the states until the pipe ends. The calls that wait then fail after the session
  /// was told, as on a bus.
  async fn serve(&mut self, pipe: NamedPipeClient, gate: GateRead) {
    self.connections += 1;
    self.complaint = None;
    let owner = format!("pipe:{}", self.connections);
    let (calls, mut queue) = mpsc::unbounded_channel();
    let connection = Connection {
      owner: owner.clone(),
      gate,
      ids: AtomicU64::new(1),
      calls,
    };
    self.change(Link::Open(Arc::new(connection)), "", &owner);
    let waiting = Waiting::default();
    let (reader, writer) = tokio::io::split(pipe);
    let ended = {
      let mut received = std::pin::pin!(receive(reader, &owner, &waiting, &self.subscriber));
      tokio::select! {
        ended = &mut received => ended,
        ended = send(writer, &mut queue, &waiting) => {
          tokio::time::timeout(LAST_WORDS, received).await.unwrap_or(ended)
        }
      }
    };
    self.change(Link::Looking, &owner, "");
    tracing::info!("the pipe to the backend ended: {ended}");
  }
}

/// The calls whose reply is still to come.
#[derive(Default)]
struct Waiting(Mutex<HashMap<u64, oneshot::Sender<Outcome>>>);

impl Waiting {
  fn lock(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Outcome>>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }
}

/// Never ends but with an error: the calls come from the link, which outlives this.
async fn send(
  mut pipe: impl AsyncWrite + Unpin,
  calls: &mut mpsc::UnboundedReceiver<Call>,
  waiting: &Waiting,
) -> Error {
  while let Some(Call { id, frame, reply }) = calls.recv().await {
    waiting.lock().insert(id, reply);
    if let Err(e) = pipe.write_all(&frame).await {
      return e;
    }
  }
  std::future::pending().await
}

async fn receive(mut pipe: impl AsyncRead + Unpin, owner: &str, waiting: &Waiting, subscriber: &Subscriber) -> Error {
  let mut position = 0;
  loop {
    let frame = match read_frame(&mut pipe).await {
      Ok(frame) => frame,
      Err(e) => return e,
    };
    position += 1;
    match message(&frame) {
      Ok(ServiceMessage::Reply(Reply { id, outcome })) => {
        // Nobody waits any more for the reply of a call that was dropped.
        if let Some(reply) = waiting.lock().remove(&id) {
          let _ = reply.send(outcome.map(|json| (Zeroizing::new(json.get().to_owned()), Position(position))));
        }
      }
      Ok(ServiceMessage::Event(Event {
        event: EventKind::StateChanged,
        data,
      })) => match serde_json::from_str(data.get()) {
        Ok(state) => subscriber.send(BackendEvent::State {
          owner: owner.to_owned(),
          at: Position(position),
          state,
        }),
        Err(e) => tracing::warn!("StateChanged not decoded: {:?}", e.classify()),
      },
      Ok(ServiceMessage::Event(_)) => tracing::debug!("an event of a later backend: ignored"),
      Err(e) => return e,
    }
  }
}

/// `Hello` and its answer, before anything else.
async fn hello(pipe: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> std::io::Result<HelloReply> {
  let request = Request {
    id: 0,
    method: Method::Hello,
    params: Hello { range: RANGE },
  };
  let request = frame(&request).map_err(|e| Error::other(e.into_failure().detail))?;
  pipe.write_all(&request).await?;
  let answer = read_frame(pipe).await?;
  match message(&answer)? {
    ServiceMessage::Reply(Reply {
      id: 0,
      outcome: Ok(hello),
    }) => serde_json::from_str(hello.get()).map_err(|e| undecodable(&e)),
    ServiceMessage::Reply(Reply {
      outcome: Err(refusal), ..
    }) => Err(Error::other(format!("refused with {:?}", refusal.code))),
    _ => Err(Error::new(ErrorKind::InvalidData, "something else came first")),
  }
}

/// The envelope of a frame, whose content stays as it came.
fn message(frame: &[u8]) -> std::io::Result<ServiceMessage<&RawValue>> {
  serde_json::from_slice(frame).map_err(|e| undecodable(&e))
}

/// Without the input, which the texts of serde can quote.
fn undecodable(error: &serde_json::Error) -> Error {
  let what = format!("an undecodable message ({:?})", error.classify());
  Error::new(ErrorKind::InvalidData, what)
}

/// The length, little endian, then the message as JSON.
fn frame(message: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, CallError> {
  let json = encode(message)?;
  let length = u32::try_from(json.len()).ok().filter(|_| json.len() <= MAX_FRAME_LEN);
  let length = length.ok_or_else(|| {
    let detail = format!("a request of {} bytes, more than the backend takes", json.len());
    CallError::Failed(internal(detail))
  })?;
  let mut frame = Zeroizing::new(Vec::with_capacity(size_of::<u32>() + json.len()));
  frame.extend_from_slice(&length.to_le_bytes());
  frame.extend_from_slice(json.as_bytes());
  Ok(frame)
}

/// One frame. After one above the limit the pipe cannot be used any more, since its content stays unread.
async fn read_frame(pipe: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Zeroizing<Vec<u8>>> {
  let length = pipe.read_u32_le().await? as usize;
  if length > MAX_FRAME_LEN {
    let what = format!("a message of {length} bytes, more than the limit");
    return Err(Error::new(ErrorKind::InvalidData, what));
  }
  let mut frame = Zeroizing::new(vec![0; length]);
  pipe.read_exact(&mut frame).await?;
  Ok(frame)
}

#[cfg(test)]
mod tests {
  use std::future::Future;

  use serde_json::{Value, json};
  use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

  use super::*;
  use crate::protocol::pipe::ErrorCode;
  use crate::protocol::{PROTOCOL_MAX, PROTOCOL_MIN, Secret, features};
  use crate::system::BackendInfo;

  const WAIT: Duration = Duration::from_secs(20);
  const OURS: (u32, u32) = (PROTOCOL_MIN, PROTOCOL_MAX);

  async fn within<T>(wait: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, wait)
      .await
      .expect("nothing within the limit")
  }

  /// A name of this test alone.
  fn name() -> String {
    format!("gp-client-test.{}", uuid::Uuid::new_v4())
  }

  /// The backend's end of one connection.
  struct Peer(NamedPipeServer);

  impl Peer {
    fn free(name: &str) -> Self {
      Self(ServerOptions::new().create(single_instance::path(name)).unwrap())
    }

    async fn greet(name: &str, range: (u32, u32), features: &[&str]) -> Self {
      Self::free(name).greeted(range, features).await
    }

    async fn greeted(mut self, range: (u32, u32), features: &[&str]) -> Self {
      within(self.0.connect()).await.unwrap();
      let hello = self.request().await;
      assert_eq!(hello, json!({"id": 0, "method": "Hello", "params": {"range": OURS}}));
      let answer = json!({"range": range, "version": "1.8.0 (test)", "features": features});
      self.send(json!({"id": 0, "result": answer})).await;
      self
    }

    async fn request(&mut self) -> Value {
      let frame = within(read_frame(&mut self.0)).await.unwrap();
      serde_json::from_slice(&frame).unwrap()
    }

    async fn send(&mut self, message: Value) {
      self.0.write_all(&frame(&message).unwrap()).await.unwrap();
    }

    async fn ended(&mut self) -> bool {
      within(self.0.read_u8()).await.is_err()
    }
  }

  /// Whether what `attempt` measures stays below `limit`. A busy machine makes a try late, but not each one.
  async fn once_below(limit: Duration, attempt: impl AsyncFn() -> Duration) {
    let mut took = Vec::new();
    while took.len() < 10 {
      took.push(attempt().await);
      if took.last() < Some(&limit) {
        return;
      }
    }
    panic!("not once below {limit:?}: {took:?}");
  }

  fn state(attempt: u64) -> Value {
    json!({"attempt": attempt, "state": {"kind": "disconnecting", "cancelling": false}})
  }

  async fn owner(events: &mut Events) -> (String, String) {
    match within(events.next()).await {
      Some(BackendEvent::Owner { old, new }) => (old, new),
      Some(BackendEvent::State { .. }) => panic!("a state in place of an owner change"),
      Some(BackendEvent::Gate(read)) => panic!("{read:?} in place of an owner change"),
      None => panic!("no more events"),
    }
  }

  fn change(old: &str, new: &str) -> (String, String) {
    (old.to_owned(), new.to_owned())
  }

  /// A probe through the proxy `proxy`, or through none.
  fn probe(proxy: Option<&str>) -> ProbeRequest {
    serde_json::from_value(json!({"target": {
      "server": "vpn.example.com", "asGateway": false, "clientCertificate": null, "ignoreTlsErrors": false,
      "profile": {"os": "windows", "osVersion": null, "userAgent": null, "clientVersion": null},
      "sso": "embedded",
      "proxy": proxy.map(|url| json!({"url": url, "username": null, "password": null})),
    }}))
    .unwrap()
  }

  #[tokio::test]
  async fn a_connection_carries_calls_and_states_and_counts_as_a_backend_of_its_own() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let mut peer = pipe.greeted(OURS, &["aLaterOne"]).await;
    let (mut events, first) = within(backend.events()).await;
    assert_eq!(first.as_deref(), Some("pipe:1"));
    let info = BackendInfo {
      version: "1.8.0 (test)".into(),
      protocol: OURS,
      features: vec!["aLaterOne".into()],
    };
    let gate = GateRead {
      gate: BackendGate::Ok,
      info: Some(info),
    };
    assert_eq!(backend.gate(Activation::Never).await, Some(gate));

    // A reply finds its call, whatever comes between, and the backend answers in its own order.
    let (details, read, ()) = tokio::join!(backend.prompt_details(7), backend.state("pipe:1"), async {
      let details = peer.request().await;
      let read = peer.request().await;
      assert_eq!(
        (&details["method"], &details["params"]),
        (&json!("PromptDetails"), &json!(7))
      );
      peer.send(json!({"event": "OfALaterBackend", "data": {"x": 1}})).await;
      peer.send(json!({"event": "StateChanged", "data": state(1)})).await;
      peer.send(json!({"id": read["id"], "result": state(2)})).await;
      peer.send(json!({"event": "StateChanged", "data": state(3)})).await;
      let stale = json!({"code": "StalePrompt", "message": "prompt 7 is not current"});
      peer.send(json!({"id": details["id"], "error": stale})).await;
    });
    assert_eq!(details.unwrap_err(), CallError::Stale);
    let (read, at) = read.unwrap();
    assert_eq!(read.attempt, 2);
    for (attempt, older) in [(1, true), (3, false)] {
      let Some(BackendEvent::State {
        owner,
        at: received,
        state,
      }) = within(events.next()).await
      else {
        panic!("no state");
      };
      assert_eq!((owner.as_str(), state.attempt), ("pipe:1", attempt));
      assert_eq!(received < at, older, "the state of attempt {attempt}");
    }

    // The end fails the call that waits, and a call about the backend does not wait for the next one.
    let (disconnected, ()) = tokio::join!(backend.disconnect(), async {
      assert_eq!(peer.request().await["method"], "Disconnect");
      drop(peer);
    });
    assert_eq!(disconnected.unwrap_err(), stopped(PIPE_ENDED));
    assert_eq!(owner(&mut events).await, change("pipe:1", ""));
    assert_eq!(backend.disconnect().await.unwrap_err(), stopped(NOT_RUNNING));
    assert_eq!(backend.gate(Activation::Never).await, None);
    let scripts = tokio::time::timeout(RESTART / 2, backend.vpnc_scripts()).await;
    assert!(scripts.expect("it waited for the next one").is_err());

    // One that begins something does.
    let request = probe(None);
    let (reply, second) = tokio::join!(backend.probe(&request), async {
      let mut peer = Peer::greet(&name, OURS, &[]).await;
      let probe = peer.request().await;
      assert_eq!((&probe["id"], &probe["method"]), (&json!(1), &json!("Probe")));
      let failure = json!({"kind": {"code": "network"}, "detail": "d", "server": null});
      peer
        .send(json!({"id": 1, "result": {"kind": "error", "failure": failure}}))
        .await;
      peer
    });
    assert!(matches!(reply, Ok(ProbeReply::Error { .. })), "{reply:?}");
    assert_eq!(owner(&mut events).await, change("", "pipe:2"));
    assert!(backend.state("pipe:1").await.is_err());
    drop(second);
  }

  #[tokio::test]
  async fn a_backend_that_stays_away_is_missing_until_it_comes() {
    let name = name();
    let backend = Backend::at(&name, Trust::SameUser);
    let missing = GateRead::without_info(BackendGate::Missing);
    let (mut events, none) = within(backend.events()).await;
    assert_eq!(none, None);
    assert_eq!(within(backend.gate(Activation::Allowed)).await.as_ref(), Some(&missing));
    assert_eq!(backend.probe(&probe(None)).await.unwrap_err(), stopped(NOT_RUNNING));

    let peer = Peer::greet(&name, OURS, &[]).await;
    assert_eq!(owner(&mut events).await, change("", "pipe:1"));

    // Gone: the gate follows after a while, once, without an owner.
    let gone = Instant::now();
    drop(peer);
    assert_eq!(owner(&mut events).await, change("pipe:1", ""));
    let Some(BackendEvent::Gate(read)) = within(events.next()).await else {
      panic!("not the gate");
    };
    assert_eq!(read, missing);
    assert!(gone.elapsed() >= RESTART - SOON, "{:?}", gone.elapsed());
  }

  #[tokio::test]
  async fn a_check_does_not_wait_for_the_next_look() {
    once_below(LATER / 2, async || {
      let name = name();
      let backend = Backend::at(&name, Trust::SameUser);
      let missing = within(backend.gate(Activation::Allowed)).await;
      assert_eq!(missing, Some(GateRead::without_info(BackendGate::Missing)));
      let free = Peer::free(&name);
      let asked = Instant::now();
      let (gate, _peer) = tokio::join!(backend.gate(Activation::Allowed), free.greeted(OURS, &[]));
      assert_eq!(gate.map(|read| read.gate), Some(BackendGate::Ok));
      asked.elapsed()
    })
    .await;
  }

  #[tokio::test]
  async fn a_backend_of_another_version_gets_only_the_hello() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let newer = (PROTOCOL_MAX + 1, PROTOCOL_MAX + 1);
    let mut peer = pipe.greeted(newer, &[features::PROXY]).await;
    let (_events, owner) = within(backend.events()).await;
    assert_eq!(owner, None);
    let read = backend.gate(Activation::Never).await.unwrap();
    assert_eq!(read.gate, BackendGate::TooNew);
    assert_eq!(read.info.unwrap().protocol, newer);
    assert_eq!(backend.probe(&probe(None)).await.unwrap_err(), stopped(NOT_RUNNING));
    assert!(peer.ended().await, "it got more than the Hello");
  }

  /// Once a pipe of the user, and once one with the owner that this process gives by itself. When the tests run
  /// elevated that is the administrators, and then only its process tells that it is not the service.
  #[tokio::test]
  async fn an_unknown_server_gets_not_one_byte() {
    for (trust, users) in [
      (Trust::Service, true),
      (Trust::Service, false),
      #[cfg(debug_assertions)]
      (Trust::Administrators, true),
    ] {
      let name = name();
      let mut peer = if users {
        Peer(single_instance::own_pipe(&name).unwrap())
      } else {
        Peer::free(&name)
      };
      let backend = Backend::at(&name, trust);
      within(peer.0.connect()).await.unwrap();
      assert!(peer.ended().await, "{trust:?}: something was sent to it");
      let read = within(backend.gate(Activation::Allowed)).await;
      assert_eq!(read, Some(GateRead::without_info(BackendGate::Untrusted)), "{trust:?}");
      assert_eq!(backend.probe(&probe(None)).await.unwrap_err(), stopped(NOT_RUNNING));
    }
  }

  #[tokio::test]
  async fn a_pipe_that_lets_nobody_in_is_not_the_service() {
    let name = name();
    // A client opens a pipe for both directions, which this one refuses.
    let _pipe = ServerOptions::new()
      .access_outbound(false)
      .create(single_instance::path(&name))
      .unwrap();
    let backend = Backend::at(&name, Trust::SameUser);
    let read = within(backend.gate(Activation::Allowed)).await;
    assert_eq!(read, Some(GateRead::without_info(BackendGate::Untrusted)));
  }

  /// A service that restarts has a pipe for a moment that is of no service any more, or not yet.
  #[tokio::test]
  async fn a_backend_that_restarts_is_not_called_another_program() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let peer = pipe.greeted(OURS, &[]).await;
    let (mut events, _) = within(backend.events()).await;
    let gone = Instant::now();
    drop(peer);
    assert_eq!(owner(&mut events).await, change("pipe:1", ""));
    let _other = ServerOptions::new()
      .access_outbound(false)
      .create(single_instance::path(&name))
      .unwrap();
    let Some(BackendEvent::Gate(read)) = within(events.next()).await else {
      panic!("not the gate");
    };
    assert_eq!(read.gate, BackendGate::Untrusted);
    assert!(gone.elapsed() >= RESTART - SOON, "{:?}", gone.elapsed());
  }

  /// A program that serves its only pipe once keeps the name, and that pipe is busy from then on. That is not a
  /// backend that is missing.
  #[tokio::test]
  async fn another_program_with_a_busy_pipe_stays_another_program() {
    let gate = async |events: &mut Events| match within(events.next()).await {
      Some(BackendEvent::Gate(read)) => read.gate,
      _ => panic!("not the gate"),
    };
    let from_the_start = async {
      let name = name();
      let other = single_instance::own_pipe(&name).unwrap();
      let backend = Backend::at(&name, Trust::Service);
      let (mut events, _) = within(backend.events()).await;
      let untrusted = GateRead::without_info(BackendGate::Untrusted);
      assert_eq!(backend.gate(Activation::Never).await.as_ref(), Some(&untrusted));
      let changed = tokio::time::timeout(RESTART + LATER * 2, events.next()).await;
      assert!(changed.is_err(), "it became something else");
      assert_eq!(within(backend.gate(Activation::Allowed)).await, Some(untrusted));
      drop(other);
      assert_eq!(gate(&mut events).await, BackendGate::Missing);
    };
    let after_a_backend = async {
      // Only an elevated process can make a pipe that passes for its own and one that does not.
      if !PRIVILEGED.contains(&single_instance::default_owner().unwrap().as_str()) {
        return;
      }
      let name = name();
      let pipe = Peer::free(&name);
      let backend = Backend::at(&name, Trust::SameUser);
      let peer = pipe.greeted(OURS, &[]).await;
      let (mut events, _) = within(backend.events()).await;
      drop(peer);
      assert_eq!(owner(&mut events).await, change("pipe:1", ""));
      let _other = single_instance::own_pipe(&name).unwrap();
      assert_eq!(gate(&mut events).await, BackendGate::Untrusted);
    };
    tokio::join!(from_the_start, after_a_backend);
  }

  /// Against services that every Windows runs, which get nothing sent. Each half of the check refuses by itself,
  /// also when the tests run as a normal user.
  #[tokio::test]
  async fn the_pipe_of_a_service_passes_for_that_service_only() {
    let checked = async |pipe: &str, service: &str| loop {
      match ClientOptions::new().open(single_instance::path(pipe)) {
        Err(e) if single_instance::is(&e, ERROR_PIPE_BUSY) => tokio::time::sleep(SOON).await,
        pipe => return check(Trust::Service, service, &pipe.unwrap()),
      }
    };
    // The system owns the pipe of the first, an account with few rights that of the second.
    assert_eq!(within(checked("atsvc", "Schedule")).await, Ok(()));
    let process = within(checked("atsvc", "RpcSs")).await.unwrap_err();
    assert_eq!(process, "the service is another process");
    let owner = within(checked("epmapper", "RpcSs")).await.unwrap_err();
    assert_eq!(owner, "neither the system nor the administrators own it");
  }

  #[test]
  fn only_the_process_of_the_service_passes_for_it() {
    for (owner, passes) in [
      ("S-1-5-18", true),
      ("S-1-5-32-544", true),
      ("S-1-5-21-1-2-3-1001", false),
      ("S-1-5-19", false),
      ("S-1-5-32-545", false),
      ("", false),
    ] {
      assert_eq!(privileged(owner).is_ok(), passes, "{owner}");
    }
    for (process, service, passes) in [(7, Some(7), true), (7, Some(8), false), (7, None, false)] {
      assert_eq!(same_process(process, service).is_ok(), passes, "{process} {service:?}");
    }
  }

  /// The pipe of a service in a console, whose owner is what an elevated process gives by itself.
  #[cfg(debug_assertions)]
  #[tokio::test]
  async fn a_development_build_takes_what_an_administrator_serves() {
    let name = name();
    let server = Peer::free(&name);
    let client = ClientOptions::new().open(single_instance::path(&name)).unwrap();
    within(server.0.connect()).await.unwrap();
    assert_eq!(single_instance::server_process(&client).unwrap(), std::process::id());
    let elevated = PRIVILEGED.contains(&single_instance::default_owner().unwrap().as_str());
    assert_eq!(check(Trust::Administrators, SERVICE, &client).is_ok(), elevated);
    assert!(check(Trust::Service, SERVICE, &client).is_err());
  }

  #[tokio::test]
  async fn a_message_above_the_limit_ends_the_connection() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let mut peer = pipe.greeted(OURS, &[]).await;
    let (mut events, _) = within(backend.events()).await;
    let length = u32::try_from(MAX_FRAME_LEN + 1).unwrap();
    peer.0.write_all(&length.to_le_bytes()).await.unwrap();
    assert_eq!(owner(&mut events).await, change("pipe:1", ""));
    assert!(peer.ended().await);
  }

  #[tokio::test]
  async fn a_proxy_goes_only_to_a_backend_that_takes_one() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let mut without = pipe.greeted(OURS, &[]).await;
    let (mut events, _) = within(backend.events()).await;
    let request = probe(Some("http://proxy.example.com:3128"));
    assert_eq!(backend.probe(&request).await.unwrap_err(), CallError::NoProxy);
    let (scripts, ()) = tokio::join!(backend.vpnc_scripts(), async {
      let request = without.request().await;
      assert_eq!(request["method"], "VpncScripts", "the refused probe was sent");
      without.send(json!({"id": request["id"], "result": []})).await;
    });
    assert_eq!(scripts.unwrap(), Vec::<String>::new());

    drop(without);
    assert_eq!(owner(&mut events).await, change("pipe:1", ""));
    let mut with = Peer::greet(&name, OURS, &[features::PROXY, features::TUNNEL_ENGINE]).await;
    let taker = backend.takes_proxy().await.unwrap();
    assert_eq!((taker.owner.as_str(), taker.takes_engine), ("pipe:2", true));
    let (reply, ()) = tokio::join!(backend.probe(&request), async {
      let request = with.request().await;
      assert_eq!(
        request["params"]["target"]["proxy"]["url"],
        "http://proxy.example.com:3128"
      );
      drop(with);
    });
    assert_eq!(reply.unwrap_err(), stopped(PIPE_ENDED), "sent again on the next one");
  }

  /// All pipes of a backend are taken for a moment when another client was just there first. When that lasts,
  /// the gate says so in the end.
  #[tokio::test]
  async fn a_backend_whose_pipes_are_taken_is_waited_for() {
    let taken = async |name: &str| {
      let pipe = Peer::free(name);
      let client = ClientOptions::new().open(single_instance::path(name)).unwrap();
      within(pipe.0.connect()).await.unwrap();
      (pipe, client)
    };
    let short = async || {
      let name = name();
      let _held = taken(&name).await;
      let asked = Instant::now();
      let backend = Backend::at(&name, Trust::SameUser);
      let (gate, _peer) = tokio::join!(backend.gate(Activation::Allowed), async {
        tokio::time::sleep(SOON * 3).await;
        Peer::greet(&name, OURS, &[]).await
      });
      assert_eq!(gate.map(|read| read.gate), Some(BackendGate::Ok));
      asked.elapsed()
    };
    let long = async {
      let name = name();
      let _held = taken(&name).await;
      let asked = Instant::now();
      let backend = Backend::at(&name, Trust::SameUser);
      let gate = within(backend.gate(Activation::Allowed)).await;
      assert_eq!(gate, Some(GateRead::without_info(BackendGate::Missing)));
      assert!(asked.elapsed() >= RESTART - SOON, "{:?}", asked.elapsed());
    };
    tokio::join!(once_below(LATER / 2, short), long);
  }

  /// A backend that stops sends its last words and leaves. A request that goes out at that moment fails, and
  /// takes nothing of them away. The two seldom meet, so this tries often.
  #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
  async fn what_the_backend_sent_before_it_left_arrives() {
    let mut lost = 0;
    for _ in 0..300 {
      let name = name();
      let pipe = Peer::free(&name);
      let backend = Backend::at(&name, Trust::SameUser);
      let mut peer = pipe.greeted(OURS, &[]).await;
      let (mut events, _) = within(backend.events()).await;
      let (disconnect, statistics) = (backend.clone(), backend.clone());
      let disconnected = tokio::spawn(async move { disconnect.disconnect().await });
      let request = peer.request().await;
      let late = tokio::spawn(async move { statistics.statistics().await });
      peer.send(json!({"event": "StateChanged", "data": state(1)})).await;
      peer.send(json!({"id": request["id"], "result": null})).await;
      drop(peer);
      let told = matches!(within(events.next()).await, Some(BackendEvent::State { .. }));
      let answered = within(disconnected).await.unwrap() == Ok(());
      assert!(within(late).await.unwrap().is_err());
      lost += u32::from(!told || !answered);
    }
    assert_eq!(lost, 0, "of 300");
  }

  /// A channel can take a message while its receiver goes away, and then keeps it: nobody answers that call,
  /// and nobody drops it. The two seldom meet, so this tries often.
  #[test]
  fn a_call_that_goes_out_as_the_connection_ends_is_over_too() {
    let runtime = tokio::runtime::Builder::new_current_thread()
      .enable_time()
      .build()
      .unwrap();
    let together = std::sync::Barrier::new(2);
    let (ending, ended) = std::sync::mpsc::channel::<mpsc::UnboundedReceiver<Call>>();
    std::thread::scope(|threads| {
      threads.spawn(|| {
        for (round, queue) in ended.into_iter().enumerate() {
          together.wait();
          for _ in 0..round % 1000 {
            std::hint::spin_loop();
          }
          drop(queue);
        }
      });
      for _ in 0..20_000 {
        let (calls, queue) = mpsc::unbounded_channel();
        let connection = Connection {
          owner: "pipe:1".into(),
          gate: GateRead::without_info(BackendGate::Ok),
          ids: AtomicU64::new(1),
          calls,
        };
        ending.send(queue).unwrap();
        together.wait();
        let ended = runtime.block_on(within(connection.call::<()>(Method::Disconnect, &())));
        assert_eq!(ended, Err(stopped(PIPE_ENDED)));
      }
      drop(ending);
    });
  }

  #[tokio::test]
  async fn dropped_waits_lose_nothing_and_the_connection_ends_with_its_users() {
    let name = name();
    let pipe = Peer::free(&name);
    let backend = Backend::at(&name, Trust::SameUser);
    let mut peer = pipe.greeted(OURS, &[]).await;
    let (mut events, _) = within(backend.events()).await;
    assert!(tokio::time::timeout(SOON, events.next()).await.is_err());
    peer.send(json!({"event": "StateChanged", "data": state(1)})).await;
    assert!(matches!(within(events.next()).await, Some(BackendEvent::State { .. })));

    // The caller of the first request leaves; its late reply is not that of the second.
    assert!(tokio::time::timeout(SOON, backend.disconnect()).await.is_err());
    let left = peer.request().await;
    let (extended, ()) = tokio::join!(backend.extend_session(), async {
      let request = peer.request().await;
      assert_eq!(request["method"], "ExtendSession");
      peer
        .send(json!({"id": left["id"], "error": {"code": "Busy", "message": ""}}))
        .await;
      peer.send(json!({"id": request["id"], "result": null})).await;
    });
    assert_eq!(extended, Ok(()));

    drop(backend);
    assert!(peer.ended().await, "the connection outlived its users");
    assert!(within(events.next()).await.is_none());
  }

  #[test]
  fn frames_hold_their_length_and_have_a_limit() {
    let short = frame(&json!({"a": "é"})).unwrap();
    assert_eq!(*short, b"\x0a\0\0\0{\"a\":\"\xc3\xa9\"}");
    assert_eq!(short.capacity(), short.len());
    // Two quotes around it.
    assert!(frame(&"x".repeat(MAX_FRAME_LEN - 2)).is_ok());
    let CallError::Failed(refused) = frame(&"x".repeat(MAX_FRAME_LEN - 1)).unwrap_err() else {
      panic!("not a failure");
    };
    assert_eq!(refused.kind, FailureKind::Internal);
  }

  #[test]
  fn what_the_log_shows_of_a_message_is_not_its_content() {
    let secret = "cookie-ABCDEF";
    let error = message(format!(r#"{{"id": "{secret}"}}"#).as_bytes()).unwrap_err();
    assert!(!format!("{error:?} {error}").contains(secret));
    let answer = Request {
      id: 1,
      method: Method::Answer,
      params: Answer {
        prompt_id: 1,
        answer: PromptAnswer::Mfa {
          response: Secret::from(secret),
        },
      },
    };
    assert!(!format!("{answer:?} {:?}", answer.params).contains(secret));
    assert_eq!(format!("{:?}", ErrorCode::NotAuthorized), "NotAuthorized");
  }
}
