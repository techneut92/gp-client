//! One GP Client per user session (design 1.8): an abstract Unix socket, claimed before any toolkit
//! starts. A second start forwards `show`, or `cb:<url>` for a `globalprotectcallback:` argument, as
//! 1.6.1 did (write, then shut down), and exits. Both sides trust only a peer with their own uid. A
//! name held by another user, or by a socket that takes no connection within 5 s, gets nothing: a
//! `show` start then runs unguarded. A callback start never runs: without an instance of this user to
//! take it, it exits, so a callback never stays in the argv of a running app (R4). The listener reads
//! at most 1 MiB and answers one byte within 5 s, 0 accepted or 1 invalid, which 1.6.1 senders
//! ignore; for a callback that is the session's answer (2.8).

use std::future::Future;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener as StdListener, UnixStream as StdStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinHandle;

use crate::{APP_ID, CoreHandle};

const SHOW: &str = "show";
const CALLBACK_PREFIX: &str = "cb:";
const CALLBACK_SCHEME: &str = "globalprotectcallback:";
const MAX_MESSAGE: u64 = 1 << 20;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(50);
const ACCEPTED: u8 = 0;
const INVALID: u8 = 1;

/// The claimed name; keep it until the process ends or restarts.
pub struct Listener(StdListener);

pub enum Instance {
  /// This is the first instance: serve the listener with [`serve`].
  Primary(Listener),
  /// Another instance got the message, or a callback start found no instance of this user; exit
  /// now, before any toolkit starts.
  Forwarded { accepted: bool },
  /// A `show` start found no instance of this user, or could not use the socket; run without the
  /// guard.
  Unguarded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Message {
  Show,
  Callback(String),
}

impl Message {
  fn from_args(args: impl IntoIterator<Item = String>) -> Self {
    args
      .into_iter()
      .find(|a| a.starts_with(CALLBACK_SCHEME))
      .map_or(Self::Show, Self::Callback)
  }

  fn encode(&self) -> String {
    match self {
      Self::Show => SHOW.to_owned(),
      Self::Callback(url) => format!("{CALLBACK_PREFIX}{url}"),
    }
  }
}

/// Claims the name, or forwards this start to the instance holding it. `args` are the process arguments.
pub fn acquire(args: impl IntoIterator<Item = String>) -> Instance {
  let message = Message::from_args(args);
  match own_uid() {
    Ok(uid) => acquire_named(
      format!("{APP_ID}.single-instance").as_bytes(),
      uid,
      &message,
      READ_TIMEOUT,
    ),
    Err(e) => {
      tracing::warn!("single-instance check unavailable: {e}");
      no_instance(&message)
    }
  }
}

/// `uid` is the only listener uid a message is forwarded to. A held name that refuses or queues the
/// connection is tried again until `patience` runs out: its holder may be closing, or between its bind
/// and its listen.
fn acquire_named(name: &[u8], uid: u32, message: &Message, patience: Duration) -> Instance {
  let deadline = Instant::now() + patience;
  loop {
    match claim(name, message) {
      Ok(Some(listener)) => return Instance::Primary(listener),
      Ok(None) => return no_instance(message),
      Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {}
      Err(e) => {
        tracing::warn!("single-instance socket unavailable: {e}");
        return no_instance(message);
      }
    }
    match connect_now(name) {
      Ok(stream) => return forward(stream, uid, message),
      Err(e)
        if matches!(
          e.kind(),
          std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::WouldBlock
        ) && Instant::now() < deadline =>
      {
        std::thread::sleep(RETRY);
      }
      Err(e) => {
        tracing::warn!("the single-instance name is held but takes no connection: {e}");
        return no_instance(message);
      }
    }
  }
}

/// A `show` start binds and listens. A callback start, which never serves, only learns whether the
/// name is free: it binds without listening and lets go, so a start racing it retries rather than
/// reach a listener that is about to close.
fn claim(name: &[u8], message: &Message) -> std::io::Result<Option<Listener>> {
  match message {
    Message::Show => {
      let addr = SocketAddr::from_abstract_name(name)?;
      StdListener::bind_addr(&addr).map(|listener| Some(Listener(listener)))
    }
    Message::Callback(_) => bind_unlistened(name).map(|_| None),
  }
}

/// No instance of this user takes the message: a callback start exits rather than run with the URL in
/// its argv, a `show` start runs unguarded.
fn no_instance(message: &Message) -> Instance {
  match message {
    Message::Show => Instance::Unguarded,
    Message::Callback(_) => Instance::Forwarded { accepted: false },
  }
}

/// A 1.6.1 primary closes without a reply; that counts as accepted. A listener with another uid gets
/// nothing.
fn forward(mut stream: StdStream, uid: u32, message: &Message) -> Instance {
  let mut attempt = || -> std::io::Result<Option<bool>> {
    if peer_uid(&stream)? != uid {
      return Ok(None);
    }
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    stream.write_all(message.encode().as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = [0u8; 1];
    Ok(Some(stream.read(&mut reply)? == 0 || reply[0] == ACCEPTED))
  };
  match attempt() {
    Ok(Some(accepted)) => Instance::Forwarded { accepted },
    Ok(None) => {
      tracing::warn!("the single-instance name is held by another user");
      no_instance(message)
    }
    Err(e) => {
      tracing::warn!("could not reach the running GP Client: {e}");
      Instance::Forwarded { accepted: false }
    }
  }
}

/// A new non-blocking stream socket and the abstract address `name`, for the calls std lacks.
#[expect(unsafe_code, reason = "socket(2) with SOCK_NONBLOCK")]
fn abstract_socket(name: &[u8]) -> std::io::Result<(OwnedFd, libc::sockaddr_un, libc::socklen_t)> {
  let mut addr = libc::sockaddr_un {
    sun_family: libc::AF_UNIX as libc::sa_family_t,
    sun_path: [0; 108],
  };
  let path = addr
    .sun_path
    .get_mut(1..=name.len())
    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
  for (slot, byte) in path.iter_mut().zip(name) {
    *slot = *byte as libc::c_char;
  }
  let len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + 1 + name.len()) as libc::socklen_t;
  // SAFETY: socket(2) takes no pointers.
  let fd = unsafe {
    libc::socket(
      libc::AF_UNIX,
      libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
      0,
    )
  };
  if fd < 0 {
    return Err(std::io::Error::last_os_error());
  }
  // SAFETY: `fd` is a new socket that nothing else owns.
  Ok((unsafe { OwnedFd::from_raw_fd(fd) }, addr, len))
}

/// Connects without waiting: a holder whose backlog is full gives `WouldBlock` at once, where std's
/// connect waits until the holder accepts.
#[expect(unsafe_code, reason = "connect(2) on a non-blocking socket")]
fn connect_now(name: &[u8]) -> std::io::Result<StdStream> {
  let (socket, addr, len) = abstract_socket(name)?;
  // SAFETY: `addr` is a live `sockaddr_un` and `len` does not exceed its size.
  let ret = unsafe { libc::connect(socket.as_raw_fd(), std::ptr::from_ref(&addr).cast(), len) };
  if ret != 0 {
    return Err(std::io::Error::last_os_error());
  }
  let stream = StdStream::from(socket);
  stream.set_nonblocking(false)?;
  Ok(stream)
}

#[expect(unsafe_code, reason = "bind(2) without listen(2)")]
fn bind_unlistened(name: &[u8]) -> std::io::Result<OwnedFd> {
  let (socket, addr, len) = abstract_socket(name)?;
  // SAFETY: `addr` is a live `sockaddr_un` and `len` does not exceed its size.
  if unsafe { libc::bind(socket.as_raw_fd(), std::ptr::from_ref(&addr).cast(), len) } != 0 {
    return Err(std::io::Error::last_os_error());
  }
  Ok(socket)
}

static SERVING: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Serves the listener on core's runtime: `show` calls `reveal`; a callback goes to the session, whose
/// answer is the reply, and `reveal` is called. `reveal` runs on a core thread.
pub fn serve(listener: Listener, core: &CoreHandle, reveal: impl Fn() + Send + Sync + 'static) {
  let session = core.clone();
  let task = core.runtime().spawn(async move {
    let deliver = move |message| {
      let answer = match message {
        Message::Show => None,
        Message::Callback(url) => Some(session.callback(url)),
      };
      reveal();
      async move {
        match answer {
          None => true,
          Some(answer) => answer.await.unwrap_or(false),
        }
      }
    };
    let served = match own_uid() {
      Ok(uid) => serve_with(listener, uid, READ_TIMEOUT, deliver).await,
      Err(e) => Err(e),
    };
    if let Err(e) = served {
      tracing::warn!("single-instance listener stopped: {e}");
    }
  });
  let previous = SERVING.lock().unwrap_or_else(PoisonError::into_inner).replace(task);
  if let Some(previous) = previous {
    previous.abort();
  }
}

/// Closes the listener so a re-executed app can claim the name (D15).
#[allow(dead_code, reason = "called by the app restart of the system task")]
pub(crate) async fn release() {
  let task = SERVING.lock().unwrap_or_else(PoisonError::into_inner).take();
  if let Some(task) = task {
    task.abort();
    let _ = task.await;
  }
}

/// The process's uid, read through `SO_PEERCRED` on a socket pair.
fn own_uid() -> std::io::Result<u32> {
  let (ours, _peer) = StdStream::pair()?;
  peer_uid(&ours)
}

/// The uid of a connected socket's peer, from `SO_PEERCRED`: the sender for the listener, the listener
/// for the sender. std's `peer_cred` is unstable and tokio's needs a runtime, which a forwarding start
/// does not have.
#[expect(unsafe_code, reason = "getsockopt(SO_PEERCRED), as 1.6.1 read it")]
fn peer_uid(socket: &impl AsFd) -> std::io::Result<u32> {
  let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
  let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
  // SAFETY: the fd stays open for the borrow; `cred` and `len` are live locals and `len` holds the
  // size of `cred`, so the kernel writes within them.
  let ret = unsafe {
    libc::getsockopt(
      socket.as_fd().as_raw_fd(),
      libc::SOL_SOCKET,
      libc::SO_PEERCRED,
      std::ptr::from_mut(&mut cred).cast(),
      &raw mut len,
    )
  };
  if ret != 0 {
    return Err(std::io::Error::last_os_error());
  }
  Ok(cred.uid)
}

/// `deliver` takes each valid message and answers whether it was accepted.
async fn serve_with<F, A>(listener: Listener, uid: u32, timeout: Duration, deliver: F) -> std::io::Result<()>
where
  F: Fn(Message) -> A + Send + Sync + 'static,
  A: Future<Output = bool> + Send + 'static,
{
  listener.0.set_nonblocking(true)?;
  let listener = UnixListener::from_std(listener.0)?;
  let deliver = Arc::new(deliver);
  loop {
    match listener.accept().await {
      Ok((stream, _)) => {
        let deliver = Arc::clone(&deliver);
        tokio::spawn(receive(stream, uid, timeout, move |message| deliver(message)));
      }
      Err(e) => {
        tracing::warn!("single-instance accept failed: {e}");
        tokio::time::sleep(Duration::from_millis(100)).await;
      }
    }
  }
}

/// Reads one message, hands it to `deliver` and replies, all within `timeout`.
async fn receive<A: Future<Output = bool>>(
  mut stream: UnixStream,
  uid: u32,
  timeout: Duration,
  deliver: impl FnOnce(Message) -> A,
) {
  if !peer_uid(&stream).is_ok_and(|peer| peer == uid) {
    tracing::warn!("single-instance message from another user ignored");
    return;
  }
  let accepted = tokio::time::timeout(timeout, async {
    let mut bytes = Vec::new();
    let len = (&mut stream).take(MAX_MESSAGE + 1).read_to_end(&mut bytes).await.ok()?;
    if len as u64 > MAX_MESSAGE {
      return None;
    }
    Some(deliver(parse(&bytes)?).await)
  })
  .await;
  let reply = if matches!(accepted, Ok(Some(true))) {
    ACCEPTED
  } else {
    INVALID
  };
  let _ = stream.write_all(&[reply]).await;
}

fn parse(bytes: &[u8]) -> Option<Message> {
  let text = std::str::from_utf8(bytes).ok()?;
  if text == SHOW {
    return Some(Message::Show);
  }
  let url = text.strip_prefix(CALLBACK_PREFIX)?;
  url
    .starts_with(CALLBACK_SCHEME)
    .then(|| Message::Callback(url.to_owned()))
}

#[cfg(test)]
mod tests {
  use std::process::{Command, Stdio};
  use std::time::Instant;

  use tokio::sync::mpsc;

  use super::*;

  const CHILD_ENV: &str = "GP_CLIENT_TEST_SINGLE_INSTANCE_NAME";

  fn unique_name() -> String {
    format!("{APP_ID}.test.{}", uuid::Uuid::new_v4())
  }

  fn claimed(name: &str, uid: u32) -> Listener {
    let Instance::Primary(listener) = acquire_named(name.as_bytes(), uid, &Message::Show, READ_TIMEOUT) else {
      panic!("the name was taken")
    };
    listener
  }

  /// A primary whose session accepts every message.
  fn primary(name: &str, uid: u32, timeout: Duration) -> mpsc::UnboundedReceiver<Message> {
    primary_answering(name, uid, timeout, |_| async { true })
  }

  fn primary_answering<A>(
    name: &str,
    uid: u32,
    timeout: Duration,
    answer: impl Fn(&Message) -> A + Send + Sync + 'static,
  ) -> mpsc::UnboundedReceiver<Message>
  where
    A: Future<Output = bool> + Send + 'static,
  {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(serve_with(claimed(name, uid), uid, timeout, move |m| {
      let answer = answer(&m);
      let _ = tx.send(m);
      answer
    }));
    rx
  }

  /// Sends raw bytes like a sender of any version and returns the reply byte, if any. A listener that
  /// closes without reading resets the connection, before or after the bytes went out: no reply.
  async fn send_raw(name: &str, bytes: Vec<u8>, shutdown: bool) -> Option<u8> {
    let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let closed = |e: &std::io::Error| {
      matches!(
        e.kind(),
        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
      )
    };
    tokio::task::spawn_blocking(move || {
      let mut stream = StdStream::connect_addr(&addr).unwrap();
      stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
      let sent = stream.write_all(&bytes).and_then(|()| match shutdown {
        true => stream.shutdown(std::net::Shutdown::Write),
        false => Ok(()),
      });
      match sent {
        Ok(()) if shutdown => {}
        Ok(()) => return None,
        Err(e) if closed(&e) => return None,
        Err(e) => panic!("sending: {e}"),
      }
      let mut reply = [0u8; 1];
      match stream.read(&mut reply) {
        Ok(read) => (read == 1).then_some(reply[0]),
        Err(e) if closed(&e) => None,
        Err(e) => panic!("reading the reply: {e}"),
      }
    })
    .await
    .unwrap()
  }

  /// A second start that forwards only to a listener with `uid`, on a thread of its own, so a start
  /// that hangs fails the test instead.
  async fn forward_from(name: &str, uid: u32, args: &[&str], patience: Duration) -> Instance {
    let name = name.to_owned();
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
      let _ = tx.send(acquire_named(name.as_bytes(), uid, &Message::from_args(args), patience));
    });
    tokio::time::timeout(patience + Duration::from_secs(5), rx)
      .await
      .expect("the start hung")
      .unwrap()
  }

  /// Holds `name` without accepting: not listening at all, or listening with a backlog that one
  /// connection fills, as another user can.
  #[expect(unsafe_code, reason = "listen(2) with a backlog of 0")]
  fn squat(name: &str, listen: bool) -> (OwnedFd, Option<StdStream>) {
    let socket = bind_unlistened(name.as_bytes()).unwrap();
    if !listen {
      return (socket, None);
    }
    // SAFETY: listen(2) on a socket this function owns.
    assert_eq!(unsafe { libc::listen(socket.as_raw_fd(), 0) }, 0);
    let filler = connect_now(name.as_bytes()).unwrap();
    (socket, Some(filler))
  }

  #[tokio::test]
  async fn a_second_start_forwards_show_or_the_callback() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap(), READ_TIMEOUT);

    let instance = forward_from(&name, own_uid().unwrap(), &["gp-client", "--hidden"], READ_TIMEOUT).await;
    assert!(matches!(instance, Instance::Forwarded { accepted: true }));
    assert_eq!(received.recv().await, Some(Message::Show));

    let instance = forward_from(
      &name,
      own_uid().unwrap(),
      &["gp-client", "globalprotectcallback:cas-token"],
      READ_TIMEOUT,
    )
    .await;
    assert!(matches!(instance, Instance::Forwarded { accepted: true }));
    assert_eq!(
      received.recv().await,
      Some(Message::Callback("globalprotectcallback:cas-token".into()))
    );
  }

  #[tokio::test]
  async fn a_1_6_1_sender_that_closes_without_reading_is_served() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap(), READ_TIMEOUT);
    assert_eq!(
      send_raw(&name, b"cb:globalprotectcallback:x".to_vec(), false).await,
      None
    );
    assert_eq!(
      received.recv().await,
      Some(Message::Callback("globalprotectcallback:x".into()))
    );
  }

  #[tokio::test]
  async fn invalid_oversized_and_silent_messages_are_refused() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap(), Duration::from_millis(300));
    assert_eq!(send_raw(&name, b"hello".to_vec(), true).await, Some(INVALID));
    assert_eq!(
      send_raw(&name, b"cb:https://evil.example".to_vec(), true).await,
      Some(INVALID)
    );

    let mut big = b"cb:globalprotectcallback:".to_vec();
    big.resize(usize::try_from(MAX_MESSAGE).unwrap() + 1, b'a');
    assert_eq!(send_raw(&name, big, true).await, Some(INVALID));
    let mut fits = b"cb:globalprotectcallback:".to_vec();
    fits.resize(usize::try_from(MAX_MESSAGE).unwrap(), b'a');
    assert_eq!(send_raw(&name, fits, true).await, Some(ACCEPTED));
    assert!(matches!(received.recv().await, Some(Message::Callback(url)) if url.len() == (1 << 20) - 3));

    let addr = SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let started = Instant::now();
    let silent = tokio::task::spawn_blocking(move || {
      let mut stream = StdStream::connect_addr(&addr).unwrap();
      stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
      let mut reply = [0u8; 1];
      stream.read(&mut reply).map(|n| (n, reply[0])).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(silent, (1, INVALID));
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(received.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_peer_with_another_uid_is_ignored() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap() + 1, READ_TIMEOUT);
    assert_eq!(send_raw(&name, b"show".to_vec(), true).await, None);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(received.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_listener_with_another_uid_gets_nothing_a_show_start_runs_and_a_callback_start_exits() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap(), READ_TIMEOUT);
    let other = own_uid().unwrap() + 1;
    let show = forward_from(&name, other, &["gp-client"], READ_TIMEOUT).await;
    assert!(matches!(show, Instance::Unguarded));
    let callback = forward_from(
      &name,
      other,
      &["gp-client", "globalprotectcallback:cas-token"],
      READ_TIMEOUT,
    )
    .await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(received.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_name_held_by_a_socket_that_takes_no_connection_is_given_up_after_the_patience() {
    let patience = Duration::from_millis(300);
    for listen in [false, true] {
      let name = unique_name();
      let _held = squat(&name, listen);
      let started = Instant::now();
      let show = forward_from(&name, own_uid().unwrap(), &["gp-client"], patience).await;
      assert!(matches!(show, Instance::Unguarded), "listening: {listen}");
      assert!(started.elapsed() >= patience, "listening: {listen}");
      let callback = forward_from(&name, own_uid().unwrap(), &["globalprotectcallback:x"], patience).await;
      assert!(
        matches!(callback, Instance::Forwarded { accepted: false }),
        "listening: {listen}"
      );
    }
  }

  #[tokio::test]
  async fn a_start_claims_the_name_once_a_holder_that_takes_no_connection_lets_go() {
    let name = unique_name();
    let held = squat(&name, false);
    let start = forward_from(&name, own_uid().unwrap(), &["gp-client"], READ_TIMEOUT);
    let release = async move {
      tokio::time::sleep(Duration::from_millis(200)).await;
      drop(held);
    };
    let (instance, ()) = tokio::join!(start, release);
    assert!(matches!(instance, Instance::Primary(_)));
  }

  #[tokio::test]
  async fn a_callback_start_without_an_instance_exits_and_leaves_the_name_free() {
    let name = unique_name();
    let started = Instant::now();
    let callback = forward_from(
      &name,
      own_uid().unwrap(),
      &["gp-client", "globalprotectcallback:cookie"],
      READ_TIMEOUT,
    )
    .await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
    assert!(started.elapsed() < READ_TIMEOUT, "{:?}", started.elapsed());
    let show = forward_from(&name, own_uid().unwrap(), &["gp-client"], READ_TIMEOUT).await;
    assert!(matches!(show, Instance::Primary(_)));
  }

  #[tokio::test]
  async fn a_name_the_socket_cannot_take_exits_a_callback_start_and_runs_a_show_start_unguarded() {
    let name = "x".repeat(200);
    let callback = forward_from(&name, own_uid().unwrap(), &["globalprotectcallback:x"], READ_TIMEOUT).await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
    let show = forward_from(&name, own_uid().unwrap(), &["gp-client"], READ_TIMEOUT).await;
    assert!(matches!(show, Instance::Unguarded));
  }

  #[tokio::test]
  async fn a_callback_gets_the_answer_of_the_session_within_the_timeout() {
    let name = unique_name();
    let timeout = Duration::from_millis(300);
    let mut received = primary_answering(&name, own_uid().unwrap(), timeout, |message| {
      let url = match message {
        Message::Show => String::new(),
        Message::Callback(url) => url.clone(),
      };
      async move {
        if url.ends_with("slow") {
          tokio::time::sleep(Duration::from_secs(10)).await;
        }
        !url.ends_with("refused")
      }
    });
    assert_eq!(send_raw(&name, b"show".to_vec(), true).await, Some(ACCEPTED));
    for (url, reply) in [
      ("globalprotectcallback:taken", ACCEPTED),
      ("globalprotectcallback:refused", INVALID),
    ] {
      let sent = format!("cb:{url}").into_bytes();
      assert_eq!(send_raw(&name, sent, true).await, Some(reply), "{url}");
    }
    let started = Instant::now();
    let slow = send_raw(&name, b"cb:globalprotectcallback:slow".to_vec(), true).await;
    assert_eq!(slow, Some(INVALID));
    assert!(started.elapsed() >= timeout && started.elapsed() < Duration::from_secs(5));
    let mut delivered = Vec::new();
    while let Ok(message) = received.try_recv() {
      delivered.push(message);
    }
    assert_eq!(delivered.len(), 4, "{delivered:?}");
  }

  #[tokio::test]
  async fn serve_hands_a_callback_to_the_session_and_replies_with_its_answer() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::{broadcast, watch};

    use crate::handle::Command;
    use crate::session::SessionCommand;
    use crate::session::snapshot::{AppSnapshot, ConnSnapshot};

    let name = unique_name();
    let (commands, mut session) = mpsc::unbounded_channel();
    let (_conn, conn) = watch::channel(ConnSnapshot::default());
    let (_app, app) = watch::channel(AppSnapshot::default());
    let (events, _) = broadcast::channel(1);
    let core = CoreHandle::new(commands, conn, app, events, tokio::runtime::Handle::current());
    let reveals = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reveals);
    serve(claimed(&name, own_uid().unwrap()), &core, move || {
      counted.fetch_add(1, Ordering::SeqCst);
    });
    tokio::spawn(async move {
      while let Some(command) = session.recv().await {
        if let Command::Session(SessionCommand::Callback { url, reply }) = command {
          match url.rsplit(':').next() {
            Some("taken") => {
              let _ = reply.send(true);
            }
            Some("refused") => {
              let _ = reply.send(false);
            }
            _ => drop(reply),
          }
        }
      }
    });
    for (sent, reply) in [
      ("show", ACCEPTED),
      ("cb:globalprotectcallback:taken", ACCEPTED),
      ("cb:globalprotectcallback:refused", INVALID),
      ("cb:globalprotectcallback:unanswered", INVALID),
    ] {
      assert_eq!(send_raw(&name, sent.into(), true).await, Some(reply), "{sent}");
    }
    assert_eq!(reveals.load(Ordering::SeqCst), 4);
  }

  /// The forwarding instance of the R4 test, run in a child process of this test binary.
  #[test]
  fn forwarding_child() {
    let Ok(name) = std::env::var(CHILD_ENV) else { return };
    let instance = acquire_named(
      name.as_bytes(),
      own_uid().unwrap(),
      &Message::Callback("globalprotectcallback:r4".into()),
      READ_TIMEOUT,
    );
    std::process::exit(if matches!(instance, Instance::Forwarded { accepted: true }) {
      0
    } else {
      3
    });
  }

  #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
  async fn a_forwarding_instance_exits_within_50_ms_of_its_exec() {
    let name = unique_name();
    let mut received = primary(&name, own_uid().unwrap(), READ_TIMEOUT);
    let exe = std::env::current_exe().unwrap();
    let mut fastest = Duration::MAX;
    for _ in 0..5 {
      let (exe, name) = (exe.clone(), name.clone());
      let (elapsed, status) = tokio::task::spawn_blocking(move || {
        let started = Instant::now();
        let status = Command::new(exe)
          .args([
            "--exact",
            "single_instance::tests::forwarding_child",
            "--test-threads=1",
            "-q",
          ])
          .env(CHILD_ENV, name)
          .stdout(Stdio::null())
          .stderr(Stdio::null())
          .status()
          .unwrap();
        (started.elapsed(), status)
      })
      .await
      .unwrap();
      assert_eq!(status.code(), Some(0));
      assert_eq!(
        received.recv().await,
        Some(Message::Callback("globalprotectcallback:r4".into()))
      );
      fastest = fastest.min(elapsed);
    }
    assert!(fastest < Duration::from_millis(50), "fastest exec to exit: {fastest:?}");
  }
}
