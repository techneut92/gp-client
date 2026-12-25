//! One GP Client per user and session, on Windows: a named pipe, claimed before any toolkit starts. A
//! second start sends `show`, or `cb:<url>` for a `globalprotectcallback:` argument, and exits. The access
//! list of the pipe lets in its own user only, and a second start sends nothing to a pipe of another owner.
//! A callback start never runs: without an instance of this user to take it, it exits, so a callback never
//! stays in the arguments of a running app. A message is its length in four bytes, little endian, and its
//! text, at most 1 MiB; the answer within 5 s is one byte, 0 accepted or 1 invalid. For a callback that is
//! the session's answer.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{Error, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::{
  ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
  ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
  SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
  GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
  TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
  FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Pipes::{
  CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::{APP_ID, CoreHandle};

const SHOW: &str = "show";
const CALLBACK_PREFIX: &str = "cb:";
const MAX_MESSAGE: usize = 1 << 20;
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_millis(50);
/// How many pipes are there from the claim on, as each start holds one until core serves it. A start that
/// finds none free for all its patience runs beside the first.
const PIPES: usize = 8;
const BUFFER: u32 = 4096;
const ACCEPTED: u8 = 0;
const INVALID: u8 = 1;

/// The claimed name; keep it until the process ends or restarts.
pub struct Listener {
  /// Only core's runtime can serve them, which does not run yet when the name is claimed.
  pipes: Vec<OwnedHandle>,
  name: String,
  user: String,
}

pub enum Instance {
  /// This is the first instance: serve the listener with [`serve`].
  Primary(Listener),
  /// Another instance got the message, or a callback start found no instance of this user; exit
  /// now, before any toolkit starts.
  Forwarded { accepted: bool },
  /// A `show` start found no instance of this user, or could not use the pipe; run without the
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
      .find(|a| gp_sso::is_callback_uri(a))
      .map_or(Self::Show, Self::Callback)
  }

  fn encode(&self) -> Vec<u8> {
    let text = match self {
      Self::Show => SHOW.to_owned(),
      Self::Callback(url) => format!("{CALLBACK_PREFIX}{url}"),
    };
    frame(text.as_bytes())
  }
}

fn frame(text: &[u8]) -> Vec<u8> {
  let length = u32::try_from(text.len()).unwrap_or(u32::MAX);
  [&length.to_le_bytes(), text].concat()
}

/// Claims the name, or forwards this start to the instance holding it. `args` are the process arguments.
pub fn acquire(args: impl IntoIterator<Item = String>) -> Instance {
  let message = Message::from_args(args);
  match own_user().and_then(|user| Ok((own_session()?, user))) {
    Ok((session, user)) => {
      let name = format!("{APP_ID}.single-instance.{user}.{session}");
      acquire_named(&name, &user, &message, READ_TIMEOUT)
    }
    Err(e) => {
      tracing::warn!("single-instance check unavailable: {e}");
      no_instance(&message)
    }
  }
}

/// [`acquire`] under a name of a test's own, beside a GP Client that the user runs.
#[cfg(feature = "test-support")]
pub fn acquire_as(name: &str, args: impl IntoIterator<Item = String>) -> Instance {
  let user = own_user().expect("the user of this process");
  acquire_named(name, &user, &Message::from_args(args), READ_TIMEOUT)
}

/// `user` is the only owner of a pipe that gets the message. A held name whose pipes are all taken is
/// tried again until `patience` runs out, and so is a name that its holder has just let go.
fn acquire_named(name: &str, user: &str, message: &Message, patience: Duration) -> Instance {
  let deadline = Instant::now() + patience;
  loop {
    if *message == Message::Show {
      match create(name, user, true) {
        Ok(first) => {
          // The first one holds the name, so fewer of the others are no reason to run without it.
          let more = (1..PIPES).map_while(|_| create(name, user, false).ok());
          return Instance::Primary(Listener {
            pipes: std::iter::once(first).chain(more).collect(),
            name: name.to_owned(),
            user: user.to_owned(),
          });
        }
        Err(e) if is(&e, ERROR_ACCESS_DENIED) => {}
        Err(e) => {
          tracing::warn!("single-instance pipe unavailable: {e}");
          return no_instance(message);
        }
      }
    }
    match connect(name) {
      Ok(pipe) => return forward(pipe, user, message),
      Err(e) if is(&e, ERROR_FILE_NOT_FOUND) && *message != Message::Show => return no_instance(message),
      Err(e) if (is(&e, ERROR_FILE_NOT_FOUND) || is(&e, ERROR_PIPE_BUSY)) && Instant::now() < deadline => {
        std::thread::sleep(RETRY);
      }
      Err(e) => {
        tracing::warn!("the single-instance name is held but takes no connection: {e}");
        return no_instance(message);
      }
    }
  }
}

pub(crate) fn is(error: &Error, code: u32) -> bool {
  error.raw_os_error().map(i32::cast_unsigned) == Some(code)
}

/// No instance of this user takes the message: a callback start exits rather than run with the URL in
/// its arguments, a `show` start runs unguarded.
fn no_instance(message: &Message) -> Instance {
  match message {
    Message::Show => Instance::Unguarded,
    Message::Callback(_) => Instance::Forwarded { accepted: false },
  }
}

pub(crate) fn path(name: &str) -> String {
  format!(r"\\.\pipe\{name}")
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
  text.encode_utf16().chain(Some(0)).collect()
}

/// A pipe of `name` that only `user` can open, from this machine. The first one fails where the name is held.
/// The owner is named because an elevated process would give its pipe to the administrators.
#[expect(unsafe_code, reason = "tokio creates a pipe only inside a runtime")]
fn create(name: &str, user: &str, first: bool) -> std::io::Result<OwnedHandle> {
  let access = wide(&format!("O:{user}D:P(A;;FA;;;{user})"));
  let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
  // SAFETY: `access` ends in a zero and `descriptor` is a live local.
  let ok = unsafe {
    ConvertStringSecurityDescriptorToSecurityDescriptorW(
      access.as_ptr(),
      SDDL_REVISION_1,
      &raw mut descriptor,
      null_mut(),
    )
  };
  if ok == 0 {
    return Err(Error::last_os_error());
  }
  let descriptor = Local(descriptor);
  let attributes = SECURITY_ATTRIBUTES {
    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
    lpSecurityDescriptor: descriptor.0,
    bInheritHandle: 0,
  };
  let first = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
  // SAFETY: the path ends in a zero, and `attributes` and the descriptor it names outlive the call.
  let pipe = unsafe {
    CreateNamedPipeW(
      wide(&path(name)).as_ptr(),
      PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
      PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
      PIPE_UNLIMITED_INSTANCES,
      BUFFER,
      BUFFER,
      0,
      &raw const attributes,
    )
  };
  if pipe == INVALID_HANDLE_VALUE {
    return Err(Error::last_os_error());
  }
  // SAFETY: `pipe` is a new handle that nothing else owns.
  Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

/// The holder of the name learns who connects, and cannot act as them.
fn connect(name: &str) -> std::io::Result<File> {
  OpenOptions::new()
    .read(true)
    .write(true)
    .security_qos_flags(SECURITY_IDENTIFICATION)
    .open(path(name))
}

/// A pipe with another owner gets nothing.
fn forward(pipe: File, user: &str, message: &Message) -> Instance {
  match owner(&pipe) {
    Ok(owner) if owner == user => {}
    Ok(_) => {
      tracing::warn!("the single-instance name is held by another user");
      return no_instance(message);
    }
    Err(e) => {
      tracing::warn!("the owner of the single-instance name is unknown: {e}");
      return no_instance(message);
    }
  }
  allow_foreground(&pipe);
  match exchange(pipe, message.encode(), READ_TIMEOUT) {
    Ok(reply) => Instance::Forwarded {
      accepted: reply == ACCEPTED,
    },
    Err(e) => {
      tracing::warn!("could not reach the running GP Client: {e}");
      Instance::Forwarded { accepted: false }
    }
  }
}

/// Sends `message` and reads the answer on a thread of its own: a pipe opened as a file has no time limit.
/// A thread that still waits ends with this process.
fn exchange(mut pipe: File, message: Vec<u8>, timeout: Duration) -> std::io::Result<u8> {
  let (answer, answered) = mpsc::channel();
  std::thread::Builder::new().name("gp-forward".into()).spawn(move || {
    let mut reply = [INVALID];
    let done = pipe.write_all(&message).and_then(|()| pipe.read_exact(&mut reply));
    let _ = answer.send(done.map(|()| reply[0]));
  })?;
  answered
    .recv_timeout(timeout)
    .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
}

/// The start that the user just made may come forward; this passes that right to the running instance,
/// whose window opens in its place.
#[expect(unsafe_code, reason = "AllowSetForegroundWindow")]
fn allow_foreground(pipe: &File) {
  if let Ok(process) = server_process(pipe) {
    // SAFETY: the call takes a number. Where it fails, the window only blinks in the task bar.
    unsafe { AllowSetForegroundWindow(process) };
  }
}

/// The process that serves the pipe behind a client's handle.
#[expect(unsafe_code, reason = "GetNamedPipeServerProcessId")]
pub(crate) fn server_process(pipe: &impl AsRawHandle) -> std::io::Result<u32> {
  let mut process = 0;
  // SAFETY: the handle stays open for the borrow and `process` is a live local.
  if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut process) } == 0 {
    return Err(Error::last_os_error());
  }
  Ok(process)
}

/// Memory that Windows gave out and wants back through `LocalFree`.
struct Local(*mut c_void);

impl Drop for Local {
  #[expect(unsafe_code, reason = "LocalFree")]
  fn drop(&mut self) {
    // SAFETY: the pointer came from a call that hands its memory over, and is given back once.
    unsafe { LocalFree(self.0) };
  }
}

/// The user of this process, as the text of its security identifier.
fn own_user() -> std::io::Result<String> {
  token_sid(TokenUser)
}

/// The owner of what this process makes without naming one: its user, or the administrators when it is elevated.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn default_owner() -> std::io::Result<String> {
  token_sid(windows_sys::Win32::Security::TokenOwner)
}

/// `class` is one whose structure begins with the pointer to an identifier.
#[expect(unsafe_code, reason = "the token of the process")]
fn token_sid(class: TOKEN_INFORMATION_CLASS) -> std::io::Result<String> {
  let mut token: HANDLE = null_mut();
  // SAFETY: the pseudo handle of this process is always valid and `token` is a live local.
  if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
    return Err(Error::last_os_error());
  }
  // SAFETY: `token` is a new handle that nothing else owns.
  let token = unsafe { OwnedHandle::from_raw_handle(token) };
  // Aligned for the structure, with room for it and the longest identifier, of 68 bytes.
  let mut answer = [0u64; 32];
  let mut length = 0;
  // SAFETY: the buffer and `length` are live locals, and the size given is that of the buffer.
  let ok = unsafe {
    GetTokenInformation(
      token.as_raw_handle(),
      class,
      answer.as_mut_ptr().cast(),
      size_of_val(&answer) as u32,
      &raw mut length,
    )
  };
  if ok == 0 {
    return Err(Error::last_os_error());
  }
  // SAFETY: the call filled the start of the buffer with the structure, whose identifier lies in it too.
  sid_text(unsafe { *answer.as_ptr().cast::<PSID>() })
}

/// The owner of an open pipe, as the text of its security identifier.
#[expect(unsafe_code, reason = "GetSecurityInfo")]
pub(crate) fn owner(pipe: &impl AsRawHandle) -> std::io::Result<String> {
  let mut sid: PSID = null_mut();
  let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
  // SAFETY: the handle stays open for the borrow, and the two results are live locals.
  let status = unsafe {
    GetSecurityInfo(
      pipe.as_raw_handle(),
      SE_KERNEL_OBJECT,
      OWNER_SECURITY_INFORMATION,
      &raw mut sid,
      null_mut(),
      null_mut(),
      null_mut(),
      &raw mut descriptor,
    )
  };
  if status != 0 {
    return Err(Error::from_raw_os_error(status.cast_signed()));
  }
  let _descriptor = Local(descriptor);
  sid_text(sid)
}

#[expect(unsafe_code, reason = "ConvertSidToStringSidW")]
fn sid_text(sid: PSID) -> std::io::Result<String> {
  let mut text = null_mut();
  // SAFETY: both callers pass an identifier that Windows filled in and that still lives.
  if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
    return Err(Error::last_os_error());
  }
  let owned = Local(text.cast());
  let length = (0..).take_while(|&i| {
    // SAFETY: the text ends in a zero, where this stops.
    unsafe { *text.add(i) != 0 }
  });
  // SAFETY: the units before the zero were just read, and `owned` keeps them until the copy is made.
  let units = unsafe { std::slice::from_raw_parts(text, length.count()) };
  let copy = String::from_utf16_lossy(units);
  drop(owned);
  Ok(copy)
}

/// The sign-in session, so that a user who works in two has a GP Client in each.
#[expect(unsafe_code, reason = "ProcessIdToSessionId")]
fn own_session() -> std::io::Result<u32> {
  let mut session = 0;
  // SAFETY: `session` is a live local.
  if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) } == 0 {
    return Err(Error::last_os_error());
  }
  Ok(session)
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
    if let Err(e) = serve_with(listener, READ_TIMEOUT, deliver).await {
      tracing::warn!("single-instance listener stopped: {e}");
    }
  });
  let previous = SERVING.lock().unwrap_or_else(PoisonError::into_inner).replace(task);
  if let Some(previous) = previous {
    previous.abort();
  }
}

/// Closes the listener so a restarted app can claim the name.
#[allow(dead_code, reason = "called by the app restart of the system task")]
pub(crate) async fn release() {
  let task = SERVING.lock().unwrap_or_else(PoisonError::into_inner).take();
  if let Some(task) = task {
    task.abort();
    let _ = task.await;
  }
}

#[expect(unsafe_code, reason = "tokio takes a pipe over by its raw handle")]
fn server(pipe: OwnedHandle) -> std::io::Result<NamedPipeServer> {
  // SAFETY: the handle is a pipe made for overlapped use, and its ownership goes along.
  unsafe { NamedPipeServer::from_raw_handle(pipe.into_raw_handle()) }
}

/// A pipe that belongs to the user of this process, also when that is an administrator.
#[cfg(test)]
pub(crate) fn own_pipe(name: &str) -> std::io::Result<NamedPipeServer> {
  server(create(name, &own_user()?, true)?)
}

/// `deliver` takes each valid message and answers whether it was accepted.
async fn serve_with<F, A>(listener: Listener, timeout: Duration, deliver: F) -> std::io::Result<()>
where
  F: Fn(Message) -> A + Send + Sync + 'static,
  A: Future<Output = bool> + Send + 'static,
{
  let Listener { pipes, name, user } = listener;
  let pipes = pipes.into_iter().map(server).collect::<std::io::Result<Vec<_>>>()?;
  let deliver = Arc::new(deliver);
  let served = pipes
    .into_iter()
    .map(|pipe| serve_pipe(pipe, &name, &user, timeout, &deliver));
  futures::future::join_all(served).await;
  Ok(())
}

/// Serves one start after the other. A pipe serves one, so the next one is there before a start is handled:
/// without any the name would be free.
async fn serve_pipe<F, A>(mut waiting: NamedPipeServer, name: &str, user: &str, timeout: Duration, deliver: &Arc<F>)
where
  F: Fn(Message) -> A + Send + Sync + 'static,
  A: Future<Output = bool> + Send + 'static,
{
  const PAUSE: Duration = Duration::from_millis(100);
  loop {
    if let Err(e) = waiting.connect().await {
      // A start that left at once.
      tracing::warn!("single-instance connection failed: {e}");
      let _ = waiting.disconnect();
      tokio::time::sleep(PAUSE).await;
      continue;
    }
    let next = loop {
      match create(name, user, false).and_then(server) {
        Ok(next) => break next,
        Err(e) => {
          tracing::warn!("single-instance pipe unavailable: {e}");
          tokio::time::sleep(PAUSE).await;
        }
      }
    };
    let connected = std::mem::replace(&mut waiting, next);
    let deliver = Arc::clone(deliver);
    tokio::spawn(receive(connected, timeout, move |message| deliver(message)));
  }
}

/// Reads one message, hands it to `deliver` and replies, all within `timeout`.
async fn receive<A: Future<Output = bool>>(
  mut pipe: NamedPipeServer,
  timeout: Duration,
  deliver: impl FnOnce(Message) -> A,
) {
  let accepted = tokio::time::timeout(timeout, async {
    let length = usize::try_from(pipe.read_u32_le().await.ok()?).ok()?;
    if length > MAX_MESSAGE {
      return None;
    }
    let mut bytes = vec![0; length];
    pipe.read_exact(&mut bytes).await.ok()?;
    Some(deliver(parse(&bytes)?).await)
  })
  .await;
  let reply = if matches!(accepted, Ok(Some(true))) {
    ACCEPTED
  } else {
    INVALID
  };
  let _ = pipe.write_all(&[reply]).await;
}

fn parse(bytes: &[u8]) -> Option<Message> {
  let text = std::str::from_utf8(bytes).ok()?;
  if text == SHOW {
    return Some(Message::Show);
  }
  let url = text.strip_prefix(CALLBACK_PREFIX)?;
  gp_sso::is_callback_uri(url).then(|| Message::Callback(url.to_owned()))
}

#[cfg(test)]
mod tests {
  use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

  use super::*;

  /// The identifier of the system itself, which owns no pipe of these tests.
  const OTHER_USER: &str = "S-1-5-18";
  /// For what takes no time, also on a machine that is busy with other tests.
  const LONG: Duration = Duration::from_secs(60);

  fn unique_name() -> String {
    format!("{APP_ID}.test.{}", uuid::Uuid::new_v4())
  }

  fn claimed(name: &str) -> Listener {
    match acquire_named(name, &own_user().unwrap(), &Message::Show, READ_TIMEOUT) {
      Instance::Primary(listener) => listener,
      _ => panic!("the name was taken"),
    }
  }

  fn primary_answering<A>(
    name: &str,
    timeout: Duration,
    answer: impl Fn(&Message) -> A + Send + Sync + 'static,
  ) -> UnboundedReceiver<Message>
  where
    A: Future<Output = bool> + Send + 'static,
  {
    serving(claimed(name), timeout, answer)
  }

  fn serving<A>(
    listener: Listener,
    timeout: Duration,
    answer: impl Fn(&Message) -> A + Send + Sync + 'static,
  ) -> UnboundedReceiver<Message>
  where
    A: Future<Output = bool> + Send + 'static,
  {
    let (tx, rx) = unbounded_channel();
    tokio::spawn(serve_with(listener, timeout, move |m| {
      let answer = answer(&m);
      let _ = tx.send(m);
      answer
    }));
    rx
  }

  /// Holds every pipe of a name that nobody serves yet.
  fn take_all(name: &str) -> Vec<File> {
    (0..PIPES).map(|_| connect(name).unwrap()).collect()
  }

  /// A primary whose session accepts every message.
  fn primary(name: &str, timeout: Duration) -> UnboundedReceiver<Message> {
    primary_answering(name, timeout, |_| async { true })
  }

  /// Sends raw bytes and returns the reply byte, if any.
  async fn send_raw(name: &str, bytes: Vec<u8>) -> Option<u8> {
    let name = name.to_owned();
    let sent = tokio::task::spawn_blocking(move || {
      let deadline = Instant::now() + LONG;
      let pipe = loop {
        match connect(&name) {
          Err(e) if is(&e, ERROR_PIPE_BUSY) && Instant::now() < deadline => std::thread::sleep(RETRY),
          pipe => break pipe.unwrap(),
        }
      };
      exchange(pipe, bytes, LONG).ok()
    });
    sent.await.unwrap()
  }

  /// A second start that forwards only to a pipe of `user`, on a thread of its own, so a start that hangs
  /// fails the test instead.
  async fn forward_from(name: &str, user: &str, args: &[&str], patience: Duration) -> Instance {
    let (name, user) = (name.to_owned(), user.to_owned());
    let message = Message::from_args(args.iter().map(|a| (*a).to_owned()));
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
      let _ = tx.send(acquire_named(&name, &user, &message, patience));
    });
    tokio::time::timeout(patience + LONG, rx)
      .await
      .expect("the start hung")
      .unwrap()
  }

  #[test]
  fn the_name_is_claimed_without_a_runtime_and_once() {
    let name = unique_name();
    let user = own_user().unwrap();
    assert!(user.starts_with("S-1-"), "{user}");
    let listener = claimed(&name);
    assert!(is(&create(&name, &user, true).unwrap_err(), ERROR_ACCESS_DENIED));
    assert_eq!(owner(&connect(&name).unwrap()).unwrap(), user);
    drop(listener);
    claimed(&name);
  }

  #[tokio::test]
  async fn a_second_start_forwards_show_or_the_callback() {
    let name = unique_name();
    let user = own_user().unwrap();
    let mut received = primary(&name, READ_TIMEOUT);
    let callback = |url: &str| Message::Callback(url.to_owned());
    for (arguments, message) in [
      (&["--hidden"][..], Message::Show),
      (
        &["globalprotectcallback:cas-token"],
        callback("globalprotectcallback:cas-token"),
      ),
      // A quotation mark in a link ends its argument.
      (
        &["GlobalProtectCallback:cas-token", "--hidden"],
        callback("GlobalProtectCallback:cas-token"),
      ),
    ] {
      let instance = forward_from(&name, &user, arguments, READ_TIMEOUT).await;
      assert!(
        matches!(instance, Instance::Forwarded { accepted: true }),
        "{arguments:?}"
      );
      assert_eq!(received.recv().await, Some(message));
    }
  }

  #[tokio::test]
  async fn many_starts_at_once_are_all_served() {
    let name = unique_name();
    let user = own_user().unwrap();
    let _received = primary(&name, READ_TIMEOUT);
    let starts = (0..12).map(|_| forward_from(&name, &user, &["gp-client.exe"], READ_TIMEOUT));
    for instance in futures::future::join_all(starts).await {
      assert!(matches!(instance, Instance::Forwarded { accepted: true }));
    }
  }

  /// Core starts after the name is claimed, and that can take longer than a start waits for a free pipe.
  #[tokio::test]
  async fn starts_that_come_before_the_first_one_serves_wait_for_its_answer() {
    let name = unique_name();
    let user = own_user().unwrap();
    let listener = claimed(&name);
    let patience = Duration::from_millis(200);
    let starts = (1..PIPES).map(|_| forward_from(&name, &user, &["gp-client.exe"], patience));
    let served = async {
      tokio::time::sleep(patience * 3).await;
      tokio::spawn(serve_with(listener, READ_TIMEOUT, |_| async { true }));
    };
    let (instances, ()) = tokio::join!(futures::future::join_all(starts), served);
    for instance in instances {
      assert!(matches!(instance, Instance::Forwarded { accepted: true }));
    }
  }

  #[tokio::test]
  async fn invalid_and_oversized_messages_are_refused() {
    let name = unique_name();
    let mut received = primary(&name, LONG);
    assert_eq!(send_raw(&name, frame(b"hello")).await, Some(INVALID));
    assert_eq!(send_raw(&name, frame(b"cb:https://evil.example")).await, Some(INVALID));

    let mut fits = b"cb:globalprotectcallback:".to_vec();
    fits.resize(MAX_MESSAGE, b'a');
    assert_eq!(send_raw(&name, frame(&fits)).await, Some(ACCEPTED));
    assert!(matches!(received.recv().await, Some(Message::Callback(url)) if url.len() == MAX_MESSAGE - 3));
    let too_long = u32::try_from(MAX_MESSAGE + 1).unwrap().to_le_bytes();
    assert_eq!(send_raw(&name, too_long.to_vec()).await, Some(INVALID));
    assert!(received.try_recv().is_err());
  }

  /// Each start has sent what it sends before the time begins, so a busy machine is not late with it.
  #[tokio::test]
  async fn a_start_that_says_nothing_or_half_a_message_is_refused_after_the_timeout() {
    let name = unique_name();
    let listener = claimed(&name);
    let starts = [&b""[..], &frame(b"show")[..6]].map(|said| {
      let mut pipe = connect(&name).unwrap();
      pipe.write_all(said).unwrap();
      pipe
    });
    let timeout = Duration::from_millis(300);
    let begun = Instant::now();
    let mut received = serving(listener, timeout, |_| async { true });
    let refused = starts
      .map(|pipe| tokio::task::spawn_blocking(move || (exchange(pipe, Vec::new(), LONG).unwrap(), begun.elapsed())));
    for refused in futures::future::join_all(refused).await {
      let (reply, after) = refused.unwrap();
      assert_eq!(reply, INVALID);
      assert!(after >= timeout, "{after:?}");
    }
    assert!(received.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_pipe_of_another_owner_gets_nothing_a_show_start_runs_and_a_callback_start_exits() {
    let name = unique_name();
    let mut received = primary(&name, Duration::from_millis(200));
    let show = forward_from(&name, OTHER_USER, &["gp-client.exe"], READ_TIMEOUT).await;
    assert!(matches!(show, Instance::Unguarded));
    let callback = forward_from(&name, OTHER_USER, &["globalprotectcallback:cas-token"], READ_TIMEOUT).await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(received.try_recv().is_err());
  }

  #[tokio::test]
  async fn a_name_whose_pipes_are_all_taken_is_given_up_after_the_patience() {
    let name = unique_name();
    let user = own_user().unwrap();
    let patience = Duration::from_millis(300);
    let _held = claimed(&name);
    let _taken = take_all(&name);
    let started = Instant::now();
    let show = forward_from(&name, &user, &["gp-client.exe"], patience).await;
    assert!(matches!(show, Instance::Unguarded));
    assert!(started.elapsed() >= patience);
    let callback = forward_from(&name, &user, &["globalprotectcallback:x"], patience).await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
  }

  #[tokio::test]
  async fn a_start_claims_the_name_once_its_holder_lets_go() {
    let name = unique_name();
    let user = own_user().unwrap();
    let held = (claimed(&name), take_all(&name));
    let start = forward_from(&name, &user, &["gp-client.exe"], READ_TIMEOUT);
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
    let user = own_user().unwrap();
    let started = Instant::now();
    let callback = forward_from(&name, &user, &["globalprotectcallback:cookie"], READ_TIMEOUT).await;
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
    assert!(started.elapsed() < READ_TIMEOUT, "{:?}", started.elapsed());
    claimed(&name);
  }

  #[tokio::test]
  async fn a_callback_gets_the_answer_of_the_session_within_the_timeout() {
    let name = unique_name();
    let mut received = primary_answering(&name, LONG, |message| {
      let refused = matches!(message, Message::Callback(url) if url.ends_with("refused"));
      async move { !refused }
    });
    for (sent, reply) in [
      ("show", ACCEPTED),
      ("cb:globalprotectcallback:taken", ACCEPTED),
      ("cb:globalprotectcallback:refused", INVALID),
    ] {
      assert_eq!(send_raw(&name, frame(sent.as_bytes())).await, Some(reply), "{sent}");
      assert!(received.recv().await.is_some(), "{sent}");
    }

    // What a busy machine reads too late is refused as well, so this looks for a message that was read.
    let name = unique_name();
    let mut received = primary_answering(&name, Duration::from_millis(500), |_| std::future::pending());
    let unanswered = async {
      loop {
        let reply = send_raw(&name, frame(b"cb:globalprotectcallback:slow")).await;
        if received.try_recv().is_ok() {
          return reply;
        }
      }
    };
    let reply = tokio::time::timeout(LONG, unanswered).await;
    assert_eq!(reply.expect("no message was read"), Some(INVALID));
  }

  #[tokio::test]
  async fn serve_hands_a_callback_to_the_session_and_release_frees_the_name() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::{broadcast, watch};

    use crate::handle::Command;
    use crate::session::SessionCommand;
    use crate::session::snapshot::{AppSnapshot, ConnSnapshot};

    let name = unique_name();
    let (commands, mut session) = unbounded_channel();
    let (_conn, conn) = watch::channel(ConnSnapshot::default());
    let (_app, app) = watch::channel(AppSnapshot::default());
    let (events, _) = broadcast::channel(1);
    let core = CoreHandle::new(commands, conn, app, events, tokio::runtime::Handle::current());
    let reveals = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&reveals);
    serve(claimed(&name), &core, move || {
      counted.fetch_add(1, Ordering::SeqCst);
    });
    tokio::spawn(async move {
      while let Some(command) = session.recv().await {
        if let Command::Session(SessionCommand::Callback { url, reply }) = command {
          let _ = reply.send(url.ends_with("taken"));
        }
      }
    });
    for (sent, reply) in [
      ("show", ACCEPTED),
      ("cb:globalprotectcallback:taken", ACCEPTED),
      ("cb:globalprotectcallback:refused", INVALID),
    ] {
      assert_eq!(send_raw(&name, frame(sent.as_bytes())).await, Some(reply), "{sent}");
    }
    assert_eq!(reveals.load(Ordering::SeqCst), 3);

    release().await;
    let user = own_user().unwrap();
    let restarted = forward_from(&name, &user, &["gp-client.exe"], READ_TIMEOUT).await;
    assert!(matches!(restarted, Instance::Primary(_)));
  }
}
