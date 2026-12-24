//! The mock on a named pipe of Windows, with the frames of `gp_protocol::pipe`. A caller is a connection: it
//! gets a name of its own with its `Hello`, and leaves when its pipe ends. The pipe has the access list that
//! Windows gives by default, with which another user can only read, and nothing is sent to one who does not
//! write first.

use std::collections::BTreeMap;
use std::io::{Error, ErrorKind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::{FuturesUnordered, unfold};
use gp_protocol::pipe::{
  Error as Refusal, ErrorCode, Event as Signal, EventKind, Hello, HelloReply, MAX_FRAME_LEN, Method, Reply, Request,
};
use gp_protocol::{ConnectAuthRequest, ProbeRequest, PromptAnswer, ServiceState};
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::{Bus, Input, STATE_CHANGED, Shared, StartError, decode, lock};
use crate::pattern::Shaped;
use crate::record::Event;
use crate::scenario::{Interface, Member, MockError};

/// How long a start waits for a name to come free: the pipe of a mock that has just stopped lasts until its
/// last client is gone too.
const TAKEN: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(20);
const ERROR_ACCESS_DENIED: i32 = 5;

type Frames = mpsc::UnboundedSender<Vec<u8>>;

/// One time on the pipe.
pub(super) struct Instance {
  clients: Arc<Clients>,
  accepting: JoinHandle<()>,
  /// Dropped to end the connections.
  stop: watch::Sender<()>,
}

struct Clients {
  shared: Arc<Shared>,
  generation: u64,
  /// The callers there are, with what goes out to each. Held while the state changes and while it is read, so
  /// that no older one follows a newer one on a pipe.
  open: Mutex<BTreeMap<String, Frames>>,
}

impl Instance {
  pub(super) async fn start(shared: &Arc<Shared>, generation: u64) -> Result<Self, StartError> {
    if !shared.serve.v6 {
      return Err(Error::new(ErrorKind::Unsupported, "a pipe serves GPService2 only"));
    }
    let Bus::Pipe(name) = &shared.bus;
    let path = format!(r"\\.\pipe\{name}");
    let until = Instant::now() + TAKEN;
    let first = loop {
      // The first instance fails where the name is served, unlike any other.
      match ServerOptions::new().first_pipe_instance(true).create(&path) {
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) && Instant::now() < until => {
          tokio::time::sleep(RETRY).await;
        }
        first => break first?,
      }
    };
    let clients = Arc::new(Clients {
      shared: Arc::clone(shared),
      generation,
      open: Mutex::default(),
    });
    shared.live.store(generation, Ordering::SeqCst);
    shared.recorder.record(Event::Ready {
      unique_name: name.clone(),
    });
    let (stop, stopped) = watch::channel(());
    let accepting = tokio::spawn(accept(Arc::clone(&clients), path, first, stopped));
    Ok(Self {
      clients,
      accepting,
      stop,
    })
  }

  /// Keeps `state` and sends it to every caller.
  pub(super) async fn emit(&self, shared: &Shared, state: ServiceState) -> Result<(), String> {
    let body = serde_json::to_string(&state).map_err(|err| err.to_string())?;
    let signal = frame(&Signal {
      event: EventKind::StateChanged,
      data: &state,
    })?;
    let open = lock(&self.clients.open);
    *lock(&shared.state) = state;
    shared.signal(STATE_CHANGED, &body);
    for frames in open.values() {
      let _ = frames.send(signal.clone());
    }
    Ok(())
  }

  /// Whether the caller `name` is still connected.
  pub(super) async fn has(&self, name: &str) -> bool {
    lock(&self.clients.open).contains_key(name)
  }

  /// Ends every connection: when this returns, no handle of ours to the pipe is left.
  pub(super) async fn stop(self) {
    let Self { accepting, stop, .. } = self;
    drop(stop);
    let _ = accepting.await;
  }
}

/// Lets callers in until the instance stops, with a free pipe at any time.
async fn accept(clients: Arc<Clients>, path: String, mut free: NamedPipeServer, mut stopped: watch::Receiver<()>) {
  let mut connections = JoinSet::new();
  let mut count = 0;
  loop {
    tokio::select! {
      _ = stopped.changed() => break,
      Some(_) = connections.join_next() => {}
      connected = free.connect() => {
        let next = match ServerOptions::new().create(&path) {
          Ok(next) => next,
          Err(_) => {
            clients.shared.lost(clients.generation);
            break;
          }
        };
        let pipe = std::mem::replace(&mut free, next);
        if connected.is_ok() {
          count += 1;
          let name = format!("client:{}.{count}", clients.generation);
          connections.spawn(serve(Arc::clone(&clients), name, pipe));
        }
      }
    }
  }
  connections.shutdown().await;
}

/// One connection, from its `Hello` to the end of its pipe.
async fn serve(clients: Arc<Clients>, name: String, mut pipe: NamedPipeServer) {
  if !greet(&clients.shared, &name, &mut pipe).await {
    return;
  }
  let (frames, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
  lock(&clients.open).insert(name.clone(), frames.clone());
  let (reader, mut writer) = tokio::io::split(pipe);
  tokio::select! {
    () = answer_calls(&clients, &name, reader, &frames) => {}
    () = async {
      while let Some(frame) = queue.recv().await {
        if writer.write_all(&frame).await.is_err() {
          break;
        }
      }
    } => {}
  }
  lock(&clients.open).remove(&name);
  if clients.shared.controller_left(&name) {
    // The runner holds the receiver for as long as the mock runs.
    let _ = clients.shared.inbox.send(Input::ControllerLost {
      generation: clients.generation,
    });
  }
}

/// Answers the `Hello`, which has to come first; `false` when the connection ends with it.
async fn greet(shared: &Shared, name: &str, pipe: &mut NamedPipeServer) -> bool {
  let hello = match read_frame(pipe).await {
    Ok(frame) => serde_json::from_slice::<Request<Hello>>(&frame),
    Err(_) => return false,
  };
  let Ok(Request {
    id,
    method: Method::Hello,
    params: Hello { range },
  }) = hello
  else {
    shared
      .recorder
      .violation("a connection does not begin with Hello".to_owned());
    return false;
  };
  shared.recorder.record(Event::Call {
    member: "GPService2.Hello".to_owned(),
    sender: Some(name.to_owned()),
    args: serde_json::json!({ "range": range }),
  });
  let answer = {
    let props = lock(&shared.props);
    HelloReply {
      range: props.protocol_range,
      version: props.version.clone(),
      features: props.features.clone().unwrap_or_default(),
    }
  };
  let shares_a_version = range.0 <= answer.range.1 && answer.range.0 <= range.1;
  let Ok(answer) = frame(&reply(id, Ok(answer))) else {
    return false;
  };
  pipe.write_all(&answer).await.is_ok() && shares_a_version
}

/// Reads the calls and answers each when its reply is there. Returns at the end of the pipe, or at a message
/// that is no request.
async fn answer_calls(clients: &Clients, name: &str, pipe: impl AsyncRead + Unpin, frames: &Frames) {
  let mut requests = std::pin::pin!(unfold(pipe, |mut pipe| async move {
    let frame = read_frame(&mut pipe).await.ok()?;
    Some((frame, pipe))
  }));
  let mut calls = FuturesUnordered::new();
  loop {
    tokio::select! {
      // Every call begins, and is recorded, before the next one is read.
      biased;
      Some(()) = calls.next() => {}
      frame = requests.next() => {
        let Some(frame) = frame else { return };
        let Ok(request) = serde_json::from_slice::<Request<Value>>(&frame) else {
          clients.shared.recorder.violation("a message that is no request".to_owned());
          return;
        };
        calls.push(call(clients, name, request, frames));
      }
    }
  }
}

async fn call(clients: &Clients, name: &str, request: Request<Value>, frames: &Frames) {
  let Request { id, method, params } = request;
  let shared = &clients.shared;
  let sender = Some(name.to_owned());
  let (member, args, invalid) = match method {
    Method::State | Method::Statistics | Method::VpncScripts => {
      return read(clients, name, id, method, frames);
    }
    Method::Probe => typed::<ProbeRequest>(Member::V6Probe, params),
    Method::ConnectAuth => typed::<ConnectAuthRequest>(Member::V6ConnectAuth, params),
    Method::Disconnect => (Member::V6Disconnect, Vec::new(), None),
    Method::ExtendSession => (Member::V6ExtendSession, Vec::new(), None),
    Method::TakeIssuedSignIn => (Member::V6TakeIssuedSignIn, vec![("attempt", params)], None),
    Method::PromptDetails => (Member::V6PromptDetails, vec![("promptId", params)], None),
    Method::Answer => {
      let (answer, invalid) = decode::<PromptAnswer>(&params["answer"].to_string());
      let args = vec![("promptId", params["promptId"].clone()), ("answer", answer)];
      (Member::V6Answer, args, invalid)
    }
    Method::Hello | Method::Unknown => {
      let message = "a second Hello, or a method the protocol does not have".to_owned();
      shared.recorder.violation(message.clone());
      let refused = MockError::of(Interface::V6, "InvalidRequest", message);
      return send(frames, &reply::<Value>(id, Err(refusal(refused))));
    }
  };
  let outcome = shared.call(clients.generation, member, sender, args, invalid).await;
  // A backend that goes away answers nothing more.
  if shared.live.load(Ordering::SeqCst) == clients.generation {
    send(frames, &reply(id, outcome.map_err(refusal)));
  }
}

type Arguments = (Member, Vec<(&'static str, Value)>, Option<String>);

fn typed<T: Shaped>(member: Member, params: Value) -> Arguments {
  let (request, invalid) = decode::<T>(&params.to_string());
  (member, vec![("request", request)], invalid)
}

/// A call that the mock answers from its state and properties.
fn read(clients: &Clients, name: &str, id: u64, method: Method, frames: &Frames) {
  let shared = &clients.shared;
  let read = |member| shared.read(member, Some(name.to_owned()));
  let _open = lock(&clients.open);
  match method {
    Method::State => {
      read(Member::V6State);
      send(frames, &reply(id, Ok(&*lock(&shared.state))));
    }
    Method::Statistics => {
      read(Member::V6Statistics);
      send(frames, &reply(id, Ok(shared.statistics())));
    }
    _ => {
      read(Member::V6VpncScripts);
      send(frames, &reply(id, Ok(&lock(&shared.props).vpnc_scripts)));
    }
  }
}

fn reply<R>(id: u64, outcome: Result<R, Refusal>) -> Reply<R> {
  Reply { id, outcome }
}

/// The error on the pipe; one that has no code there is `Internal`, as the service sends for its own faults.
fn refusal(err: MockError) -> Refusal {
  let short = err.name.strip_prefix(&Interface::V6.error_name(""));
  let code = short.and_then(|short| serde_json::from_value(Value::from(short)).ok());
  Refusal {
    code: code.unwrap_or(ErrorCode::Internal),
    message: err.message,
  }
}

/// Lost when the caller has gone.
fn send(frames: &Frames, message: &impl Serialize) {
  if let Ok(frame) = frame(message) {
    let _ = frames.send(frame);
  }
}

fn frame(message: &impl Serialize) -> Result<Vec<u8>, String> {
  let json = serde_json::to_vec(message).map_err(|err| err.to_string())?;
  let length = u32::try_from(json.len()).map_err(|err| err.to_string())?;
  Ok([&length.to_le_bytes(), json.as_slice()].concat())
}

async fn read_frame(pipe: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
  let length = pipe.read_u32_le().await? as usize;
  if length > MAX_FRAME_LEN {
    return Err(ErrorKind::InvalidData.into());
  }
  let mut frame = vec![0; length];
  pipe.read_exact(&mut frame).await?;
  Ok(frame)
}
