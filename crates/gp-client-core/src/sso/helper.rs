//! The sign-in helper process (design 2.1): one request line on stdin, which stays open; one result line
//! on stdout, accepted only with its own exit code; stderr kept as the last lines for render recovery;
//! the exit code kept for diagnostics (1.17). One helper runs at a time: a launch waits until the one
//! before was reaped.
//! Cancel closes stdin, waits 2 s, then kills the helper's process group; a render failure on stderr
//! stops the helper the same way (2.5). The request and the result live in buffers of a fixed size, so
//! no copy of them is left behind by a buffer that grew.

use std::collections::VecDeque;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gp_sso::contract::{MAX_REQUEST_LEN, MAX_RESULT_LEN, SsoRequest, SsoResult};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio_util::sync::CancellationToken;
use zeroize::{Zeroize, Zeroizing};

#[cfg(windows)]
use super::job::{GroupId, group_of, kill_group};
use crate::config::SsoGraphics;

pub(crate) const STDERR_LINES: usize = 200;
const STDERR_LINE_MAX: usize = 4096;
pub(crate) const CANCEL_GRACE: Duration = Duration::from_secs(2);
/// How long the pipes are read after the helper exited; a child it left behind can hold them open.
const DRAIN: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) enum Ended {
  /// The result and the last stderr lines.
  Result(SsoResult, Vec<String>),
  /// A signal, a crash, no result line or a result whose exit code differs: stdout is discarded.
  Abnormal(Vec<String>),
  Cancelled,
  NotStarted(String),
}

/// What ended the wait for the helper.
enum Wait {
  Exited(std::io::Result<ExitStatus>),
  Cancelled,
  RenderFailed,
}

/// The helper command: the GUI's environment plus the render setting (design 2.1).
pub(crate) fn command(program: &Path, graphics: SsoGraphics) -> Command {
  let mut command = Command::new(program);
  match graphics {
    SsoGraphics::Default => {}
    SsoGraphics::DmabufOff => {
      command.env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    SsoGraphics::ForceShm => {
      command.env("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1");
    }
  }
  command
}

/// Held by a launch from before its spawn until its helper was reaped, so a launch after a cancel waits
/// for the cancelled helper, and two helpers never share the WebKit data dir (2.1).
#[derive(Default)]
pub(crate) struct OneHelper(tokio::sync::Mutex<()>);

/// Kills the helper's process group, on Windows its job, unless it was reaped: also when the run is dropped mid-way.
struct Group {
  id: Option<GroupId>,
}

impl Group {
  fn reaped(&mut self) {
    self.id = None;
  }

  fn kill(&mut self) {
    if let Some(id) = &self.id {
      kill_group(id);
    }
  }
}

impl Drop for Group {
  fn drop(&mut self) {
    self.kill();
  }
}

#[cfg(unix)]
type GroupId = i32;

#[cfg(unix)]
fn group_of(helper: &Child) -> Option<GroupId> {
  helper.id().and_then(|pid| i32::try_from(pid).ok())
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "killpg(2) on the helper's own process group")]
fn kill_group(&pgid: &GroupId) {
  // SAFETY: killpg takes two integers and touches no memory; `pgid` is the helper's pid, the leader of
  // the group it was spawned into, and the leader is not reaped yet, so the id is still that group's.
  let _ = unsafe { libc::killpg(pgid, libc::SIGKILL) };
}

/// The request and its newline, at most [`MAX_REQUEST_LEN`] bytes before it.
fn request_line(request: &SsoRequest) -> Result<Zeroizing<Vec<u8>>, String> {
  let mut line = Zeroizing::new(vec![0; MAX_REQUEST_LEN + 1]);
  let free = {
    let mut rest = &mut line[..MAX_REQUEST_LEN];
    serde_json::to_writer(&mut rest, request).map_err(|e| {
      if e.is_io() {
        format!("request over the limit of {MAX_REQUEST_LEN} bytes")
      } else {
        format!("request not encoded: {e}")
      }
    })?;
    rest.len()
  };
  let len = MAX_REQUEST_LEN - free;
  line[len] = b'\n';
  line.truncate(len + 1);
  Ok(line)
}

/// The exit code, 128 plus the signal for a helper a signal ended, as a shell reports it.
#[cfg(unix)]
fn exit_code(status: ExitStatus) -> Option<i32> {
  status.code().or_else(|| status.signal().map(|signal| 128 + signal))
}

#[cfg(windows)]
fn exit_code(status: ExitStatus) -> Option<i32> {
  status.code()
}

/// How the launch ended, and the exit code of the helper when one was reaped. Waits for `one` first.
/// With `stop_on_render_failure`, a render failure on stderr stops the helper, which then ends as it
/// does without a result.
pub(crate) async fn run(
  command: Command,
  request: &SsoRequest,
  cancel: &CancellationToken,
  one: &OneHelper,
  stop_on_render_failure: bool,
) -> (Ended, Option<i32>) {
  let _turn = tokio::select! {
    biased;
    () = cancel.cancelled() => return (Ended::Cancelled, None),
    turn = one.0.lock() => turn,
  };
  let mut exit = None;
  let ended = launch(command, request, cancel, stop_on_render_failure, &mut exit).await;
  (ended, exit.and_then(exit_code))
}

async fn launch(
  mut command: Command,
  request: &SsoRequest,
  cancel: &CancellationToken,
  stop_on_render_failure: bool,
  exit: &mut Option<ExitStatus>,
) -> Ended {
  let line = match request_line(request) {
    Ok(line) => line,
    Err(detail) => return Ended::NotStarted(detail),
  };
  command
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(cfg!(windows));
  #[cfg(unix)]
  command.process_group(0);
  let mut child = match command.spawn() {
    Ok(child) => child,
    Err(e) => return Ended::NotStarted(format!("helper not started: {e}")),
  };
  let mut group = Group { id: group_of(&child) };
  let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
  else {
    return Ended::NotStarted("helper pipes missing".into());
  };
  let ring = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_LINES)));
  let render_failed = CancellationToken::new();
  let mut stderr_task = tokio::spawn(keep_stderr(
    BufReader::new(stderr),
    Arc::clone(&ring),
    stop_on_render_failure.then(|| render_failed.clone()),
  ));
  let out = Arc::new(Mutex::new(Stdout {
    bytes: Zeroizing::new(Vec::with_capacity(MAX_RESULT_LEN)),
    over: false,
  }));
  let mut stdout_task = tokio::spawn(read_stdout(stdout, Arc::clone(&out)));

  let written = tokio::select! {
    biased;
    () = cancel.cancelled() => None,
    written = async { stdin.write_all(&line).await.and(stdin.flush().await) } => Some(written),
  };
  drop(line);
  if let Some(Err(e)) = &written {
    tracing::debug!("helper request not written: {e}");
  }
  let wait = if written.is_none() {
    Wait::Cancelled
  } else {
    tokio::select! {
      biased;
      () = cancel.cancelled() => Wait::Cancelled,
      status = child.wait() => Wait::Exited(status),
      () = render_failed.cancelled() => Wait::RenderFailed,
    }
  };
  let status = match wait {
    Wait::Exited(status) => {
      group.reaped();
      drop(stdin);
      status
    }
    Wait::Cancelled => {
      *exit = stop(&mut child, stdin, &mut group).await.ok();
      stdout_task.abort();
      stderr_task.abort();
      return Ended::Cancelled;
    }
    Wait::RenderFailed => {
      tracing::info!("the sign-in window cannot render; stopping the helper");
      stop(&mut child, stdin, &mut group).await
    }
  };
  let _ = tokio::time::timeout(DRAIN, async {
    let _ = (&mut stdout_task).await;
    let _ = (&mut stderr_task).await;
  })
  .await;
  stdout_task.abort();
  stderr_task.abort();
  let result = {
    let stdout = out.lock().unwrap_or_else(PoisonError::into_inner);
    if stdout.over { None } else { result_line(&stdout.bytes) }
  };
  let lines: Vec<String> = ring
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
    .iter()
    .cloned()
    .collect();
  let status = match status {
    Ok(status) => status,
    Err(e) => {
      tracing::warn!("sign-in helper not reaped: {e}");
      return Ended::Abnormal(lines);
    }
  };
  *exit = Some(status);
  match result {
    Some(result) if status.code() == Some(result.exit_code()) => Ended::Result(result, lines),
    _ => {
      tracing::info!("the sign-in helper ended abnormally ({status})");
      Ended::Abnormal(lines)
    }
  }
}

/// Closes stdin, waits [`CANCEL_GRACE`] for the helper to exit, then kills its process group, and reaps
/// it.
async fn stop(child: &mut Child, stdin: ChildStdin, group: &mut Group) -> std::io::Result<ExitStatus> {
  drop(stdin);
  let status = match tokio::time::timeout(CANCEL_GRACE, child.wait()).await {
    Ok(status) => status,
    Err(_) => {
      tracing::info!("the sign-in helper did not exit when its input closed; killing its process group");
      group.kill();
      // Without a job, only the helper itself.
      #[cfg(windows)]
      let _ = child.start_kill();
      child.wait().await
    }
  };
  group.reaped();
  status
}

/// The one result line: valid JSON, then nothing but whitespace.
fn result_line(stdout: &[u8]) -> Option<SsoResult> {
  let end = stdout.iter().position(|&b| b == b'\n')?;
  let (line, rest) = stdout.split_at(end);
  if !rest.iter().all(u8::is_ascii_whitespace) {
    return None;
  }
  serde_json::from_slice(line).ok()
}

/// Stdout as it arrives, up to [`MAX_RESULT_LEN`]; `over` once there was more.
struct Stdout {
  bytes: Zeroizing<Vec<u8>>,
  over: bool,
}

async fn read_stdout(mut stdout: impl AsyncRead + Unpin, out: Arc<Mutex<Stdout>>) {
  let mut chunk = Zeroizing::new([0; 4096]);
  loop {
    let read = match stdout.read(&mut chunk[..]).await {
      Ok(0) | Err(_) => return,
      Ok(read) => read,
    };
    let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
    if out.bytes.len() + read > MAX_RESULT_LEN {
      out.over = true;
      out.bytes.zeroize();
      return;
    }
    out.bytes.extend_from_slice(&chunk[..read]);
  }
}

/// Stderr as bytes until EOF, so the pipe stays open for as long as the helper writes to it: each line
/// is kept up to [`STDERR_LINE_MAX`] bytes, the rest of it is dropped, and bytes that are not UTF-8 are
/// replaced. A render failure cancels `render_failed`.
async fn keep_stderr(
  mut stderr: impl AsyncBufRead + Unpin,
  ring: Arc<Mutex<VecDeque<String>>>,
  render_failed: Option<CancellationToken>,
) {
  let mut line = Vec::with_capacity(STDERR_LINE_MAX);
  loop {
    let (newline, used) = match stderr.fill_buf().await {
      Ok([]) | Err(_) => break,
      Ok(chunk) => {
        let newline = chunk.iter().position(|&b| b == b'\n');
        let part = &chunk[..newline.unwrap_or(chunk.len())];
        let room = STDERR_LINE_MAX - line.len();
        line.extend_from_slice(&part[..part.len().min(room)]);
        (newline.is_some(), newline.map_or(chunk.len(), |at| at + 1))
      }
    };
    stderr.consume(used);
    if newline {
      keep_line(&ring, &line, render_failed.as_ref());
      line.clear();
    }
  }
  if !line.is_empty() {
    keep_line(&ring, &line, render_failed.as_ref());
  }
}

fn keep_line(ring: &Mutex<VecDeque<String>>, line: &[u8], render_failed: Option<&CancellationToken>) {
  let line = line.strip_suffix(b"\r").unwrap_or(line);
  let line = String::from_utf8_lossy(line).into_owned();
  tracing::debug!(target: "gp_client_core::sso::helper", "helper: {}", super::logged_line(&line));
  if let Some(token) = render_failed
    && super::render_failed(&line)
  {
    token.cancel();
  }
  let mut ring = ring.lock().unwrap_or_else(PoisonError::into_inner);
  if ring.len() == STDERR_LINES {
    ring.pop_front();
  }
  ring.push_back(line);
}

#[cfg(test)]
pub(crate) fn test_request() -> SsoRequest {
  use gp_sso::contract::{SsoStrings, UserAgent};

  use crate::protocol::SamlMethod;

  let text = String::new;
  SsoRequest {
    v: 1,
    server: "https://vpn.example.com".into(),
    gateway: false,
    saml_method: SamlMethod::Redirect,
    saml_request: "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL".into(),
    user_agent: UserAgent {
      prefix: "PAN GlobalProtect".into(),
      projected_default: None,
    },
    ignore_tls_errors: false,
    forget_origins: Vec::new(),
    attempt: 1,
    data_dir: "/nonexistent".into(),
    cache_dir: "/nonexistent".into(),
    ca_files: Vec::new(),
    lang: "en".into(),
    session_cookies: Vec::new(),
    proxy: None,
    strings: SsoStrings {
      window_title: text(),
      address_loading: text(),
      status_loading: text(),
      status_restarting: text(),
      status_failed: text(),
      status_rejected: text(),
      status_tls_handshake: text(),
      status_tls_identity: text(),
      status_cert_bypassed: text(),
      tls_reason_expired: text(),
      tls_reason_not_yet_valid: text(),
      tls_reason_untrusted: text(),
      tls_reason_hostname: text(),
      tls_reason_invalid: text(),
      tls_reason_handshake: text(),
      try_again: text(),
      cancel: text(),
    },
  }
}

#[cfg(all(test, unix))]
mod tests {
  use std::time::Instant;

  use super::test_request as request;
  use super::*;

  fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.arg("-c").arg(script);
    command
  }

  async fn run_script(script: &str) -> Ended {
    run(
      sh(script),
      &request(),
      &CancellationToken::new(),
      &OneHelper::default(),
      false,
    )
    .await
    .0
  }

  const GBM: &str = "(WebKitWebProcess:42): Failed to create GBM buffer of size 280x404: Invalid argument";

  #[tokio::test]
  async fn a_result_needs_its_own_exit_code() {
    let ok = run_script(r#"read -r line; echo '{"result":"cancelled"}'; exit 1"#).await;
    assert!(matches!(ok, Ended::Result(SsoResult::Cancelled, _)), "{ok:?}");
    let mismatch = run_script(r#"read -r line; echo '{"result":"cancelled"}'; exit 0"#).await;
    assert!(matches!(mismatch, Ended::Abnormal(_)), "{mismatch:?}");
    let two_lines = run_script(r#"read -r line; echo '{"result":"cancelled"}'; echo more; exit 1"#).await;
    assert!(matches!(two_lines, Ended::Abnormal(_)), "{two_lines:?}");
    let signal = run_script("read -r line; kill -9 $$").await;
    assert!(matches!(signal, Ended::Abnormal(_)), "{signal:?}");
  }

  /// A child the helper left behind holds stdout open; the result line is read all the same.
  #[tokio::test]
  async fn a_result_counts_while_a_grandchild_holds_stdout() {
    let start = Instant::now();
    let ended = run_script(r#"read -r line; (sleep 3) & echo '{"result":"cancelled"}'; exit 1"#).await;
    assert!(matches!(ended, Ended::Result(SsoResult::Cancelled, _)), "{ended:?}");
    assert!(start.elapsed() < Duration::from_millis(2500), "{:?}", start.elapsed());
  }

  #[test]
  fn the_request_line_is_capped() {
    let line = request_line(&request()).unwrap();
    assert_eq!(line.last(), Some(&b'\n'));
    assert_eq!(line.iter().filter(|&&b| b == b'\n').count(), 1);
    let mut big = request();
    big.saml_request = "a".repeat(MAX_REQUEST_LEN);
    assert!(request_line(&big).unwrap_err().contains("over the limit"));
  }

  #[tokio::test]
  async fn the_request_arrives_as_one_line() {
    let ended = run_script(
      r#"read -r line; case "$line" in *saml-request-SENTINEL*) echo '{"result":"cancelled"}'; exit 1;; esac; exit 5"#,
    )
    .await;
    assert!(matches!(ended, Ended::Result(SsoResult::Cancelled, _)), "{ended:?}");
  }

  #[tokio::test]
  async fn stderr_is_kept_for_recovery() {
    let ended = run_script(
      "read -r line; echo 'Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display.' >&2; exit 1",
    )
    .await;
    let Ended::Abnormal(lines) = ended else {
      panic!("{ended:?}");
    };
    assert_eq!(super::super::recovery(None, &lines), Some(SsoGraphics::DmabufOff));
  }

  /// A GBM failure leaves the window blank while the helper runs on: the line alone closes its stdin,
  /// and the launch ends as one without a result, with the line kept for the recovery.
  #[tokio::test]
  async fn a_render_failure_stops_the_helper() {
    let script = format!("read -r line; echo '{GBM}' >&2; read -r eof; exit 1");
    let start = Instant::now();
    let (ended, exit) = run(
      sh(&script),
      &request(),
      &CancellationToken::new(),
      &OneHelper::default(),
      true,
    )
    .await;
    assert!(start.elapsed() < CANCEL_GRACE, "{:?}", start.elapsed());
    assert_eq!(exit, Some(1));
    let Ended::Abnormal(lines) = ended else {
      panic!("{ended:?}");
    };
    assert_eq!(lines, [GBM]);
    assert_eq!(super::super::recovery(None, &lines), Some(SsoGraphics::ForceShm));
  }

  /// Without the watch, the line is only kept: the result counts, and carries the line.
  #[tokio::test]
  async fn a_render_failure_is_kept_with_the_result() {
    let ended = run_script(&format!(
      r#"read -r line; echo '{GBM}' >&2; sleep 0.2; echo '{{"result":"cancelled"}}'; exit 1"#
    ))
    .await;
    let Ended::Result(SsoResult::Cancelled, lines) = ended else {
      panic!("{ended:?}");
    };
    assert_eq!(lines, [GBM]);
    let result = SsoResult::Cancelled;
    assert_eq!(
      super::super::recovery(Some(&result), &lines),
      Some(SsoGraphics::ForceShm)
    );
  }

  /// A byte that is not UTF-8, as GLib writes under a Latin-1 locale, neither ends the reading nor closes
  /// the pipe: the lines after it are kept, and the helper's later writes do not fail.
  #[tokio::test]
  async fn stderr_survives_bytes_that_are_not_utf8() {
    let ended = run_script(
      r"read -r line; printf 'Gtk-WARNING: \351chec\n' >&2; sleep 0.2; echo 'Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display.' >&2 || exit 9; exit 1",
    )
    .await;
    let Ended::Abnormal(lines) = ended else {
      panic!("{ended:?}");
    };
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0], "Gtk-WARNING: \u{fffd}chec");
    assert_eq!(super::super::recovery(None, &lines), Some(SsoGraphics::DmabufOff));
  }

  /// A line without a newline is cut at its limit and the rest of it dropped, not held in memory.
  #[tokio::test]
  async fn a_long_stderr_line_is_cut() {
    let ring = Arc::new(Mutex::new(VecDeque::new()));
    let long = [vec![b'a'; STDERR_LINE_MAX * 4], b"\nnext".to_vec()].concat();
    keep_stderr(&long[..], Arc::clone(&ring), None).await;
    let lines: Vec<String> = ring.lock().unwrap().iter().cloned().collect();
    let lengths: Vec<usize> = lines.iter().map(String::len).collect();
    assert_eq!(lengths, [STDERR_LINE_MAX, 4]);
    assert!(lines[0].bytes().all(|b| b == b'a'));
    assert_eq!(lines[1], "next");
  }

  /// A launch right after a cancel waits until the cancelled helper, which ignores EOF, was killed and
  /// reaped (2.1).
  #[tokio::test]
  async fn a_launch_waits_for_the_helper_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let first = format!(
      "trap '' TERM; read -r line; echo $$ > {}; exec sleep 30",
      pid_file.display()
    );
    let second = format!(
      r#"read -r line; if kill -0 "$(cat {})" 2>/dev/null; then exit 7; fi; echo '{{"result":"cancelled"}}'; exit 1"#,
      pid_file.display()
    );
    let one = Arc::new(OneHelper::default());
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
      let (cancel, one) = (cancel.clone(), Arc::clone(&one));
      async move { run(sh(&first), &request(), &cancel, &one, false).await }
    });
    let written = |path: &Path| std::fs::read_to_string(path).is_ok_and(|pid| pid.ends_with('\n'));
    while !written(&pid_file) {
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cancel.cancel();
    let start = Instant::now();
    let next = run(sh(&second), &request(), &CancellationToken::new(), &one, false)
      .await
      .0;
    assert!(matches!(next, Ended::Result(SsoResult::Cancelled, _)), "{next:?}");
    assert!(start.elapsed() >= CANCEL_GRACE, "{:?}", start.elapsed());
    assert!(matches!(running.await.unwrap(), (Ended::Cancelled, Some(137))));
  }

  #[tokio::test]
  async fn stdout_is_capped() {
    let ended = run_script("read -r line; head -c 300000 /dev/zero | tr '\\0' a; echo; exit 0").await;
    assert!(matches!(ended, Ended::Abnormal(_)), "{ended:?}");
  }

  #[tokio::test]
  async fn cancel_closes_stdin() {
    let cancel = CancellationToken::new();
    let run = tokio::spawn({
      let cancel = cancel.clone();
      async move {
        let one = OneHelper::default();
        run(
          sh("read -r line; read -r eof; exit 0"),
          &request(),
          &cancel,
          &one,
          false,
        )
        .await
      }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let start = Instant::now();
    cancel.cancel();
    assert!(matches!(run.await.unwrap(), (Ended::Cancelled, Some(0))));
    assert!(start.elapsed() < CANCEL_GRACE, "EOF should have ended it");
  }

  #[tokio::test]
  async fn cancel_kills_a_helper_that_ignores_eof_and_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
      "trap '' TERM; read -r line; sleep 30 & echo $! > {}; wait",
      pid_file.display()
    );
    let cancel = CancellationToken::new();
    let run = tokio::spawn({
      let cancel = cancel.clone();
      async move { run(sh(&script), &request(), &cancel, &OneHelper::default(), false).await }
    });
    while !pid_file.exists() {
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let start = Instant::now();
    cancel.cancel();
    assert!(matches!(run.await.unwrap(), (Ended::Cancelled, Some(137))));
    let elapsed = start.elapsed();
    assert!(
      elapsed >= CANCEL_GRACE && elapsed < CANCEL_GRACE + Duration::from_secs(2),
      "{elapsed:?}"
    );
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let stat = format!("/proc/{}/stat", pid.trim());
    let running = || {
      std::fs::read_to_string(&stat).is_ok_and(|s| s.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
    };
    let deadline = Instant::now() + Duration::from_secs(1);
    while running() && Instant::now() < deadline {
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!running(), "the grandchild in the helper's group survived");
  }

  #[tokio::test]
  async fn graphics_reach_the_environment() {
    let mut command = command(Path::new("sh"), SsoGraphics::DmabufOff);
    command.arg("-c").arg(
      r#"read -r line; [ "$WEBKIT_DISABLE_DMABUF_RENDERER" = 1 ] && echo '{"result":"cancelled"}' && exit 1; exit 9"#,
    );
    let ended = run(
      command,
      &request(),
      &CancellationToken::new(),
      &OneHelper::default(),
      false,
    )
    .await
    .0;
    assert!(matches!(ended, Ended::Result(SsoResult::Cancelled, _)), "{ended:?}");
  }

  #[tokio::test]
  async fn the_exit_code_is_kept() {
    let token = &CancellationToken::new();
    let one = &OneHelper::default();
    let exit = |script: &'static str| async move { run(sh(script), &request(), token, one, false).await.1 };
    assert_eq!(
      exit(r#"read -r line; echo '{"result":"cancelled"}'; exit 1"#).await,
      Some(1)
    );
    assert_eq!(exit("read -r line; exit 0").await, Some(0));
    assert_eq!(exit("read -r line; kill -9 $$").await, Some(137));
    let missing = run(
      Command::new("/nonexistent/gp-client-sso"),
      &request(),
      token,
      one,
      false,
    )
    .await;
    assert!(matches!(missing, (Ended::NotStarted(_), None)), "{missing:?}");
  }
}
