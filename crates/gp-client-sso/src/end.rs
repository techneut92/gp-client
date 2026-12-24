//! The one way out of the process: one result line on stdout and its exit code, or exit code 1 without a line
//! when stdin ends.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use std::{fmt, thread};

use gp_protocol::{Failure, FailureKind};
use gp_sso::contract::SsoResult;

static ENDING: AtomicBool = AtomicBool::new(false);
static STARTED: OnceLock<Instant> = OnceLock::new();
static RESULT: OnceLock<File> = OnceLock::new();

/// A diagnostic line on stderr. Callers pass hosts and lengths, never URLs, cookies or page content. A stderr nobody
/// reads any more never ends the helper.
macro_rules! note {
  ($($arg:tt)*) => { $crate::end::write_note(format_args!($($arg)*)) };
}
pub(crate) use note;

pub fn start_clock() {
  STARTED.get_or_init(Instant::now);
}

pub fn write_note(args: fmt::Arguments<'_>) {
  let elapsed = STARTED.get().map_or(0, |started| started.elapsed().as_millis());
  let _ = writeln!(std::io::stderr().lock(), "gp-client-sso [{elapsed:>6} ms] {args}");
}

pub fn failed(kind: FailureKind, detail: impl Into<String>, server: Option<String>) -> SsoResult {
  SsoResult::Failed {
    failure: Failure {
      kind,
      detail: detail.into(),
      server,
      unsupported: None,
    },
  }
}

pub fn internal(detail: impl Into<String>) -> SsoResult {
  failed(FailureKind::Internal, detail, None)
}

/// Writes `result` as the one stdout line and exits with its code.
pub fn finish(result: SsoResult) -> ! {
  claim();
  let code = result.exit_code();
  match &result {
    SsoResult::Success {
      data,
      origins,
      session_cookies,
    } => {
      note!(
        "result success from the {:?}, {} origins, {} session cookies (exit {code})",
        data.source,
        origins.len(),
        session_cookies.len()
      );
    }
    SsoResult::Cancelled => note!("result cancelled (exit {code})"),
    SsoResult::Rejected { status, .. } => note!("result rejected with status {status:?} (exit {code})"),
    SsoResult::Failed { failure } => note!("result failed: {:?}: {} (exit {code})", failure.kind, failure.detail),
    SsoResult::Retry { reason, .. } => note!("result retry: {reason:?} (exit {code})"),
  }
  match serde_json::to_vec(&result) {
    Ok(mut line) => {
      line.push(b'\n');
      let written = match RESULT.get() {
        Some(mut channel) => channel.write_all(&line),
        None => {
          let mut stdout = std::io::stdout().lock();
          stdout.write_all(&line).and_then(|()| stdout.flush())
        }
      };
      if let Err(err) = written {
        note!("the result could not be written: {err}");
      }
    }
    Err(err) => note!("the result could not be encoded: {err}"),
  }
  exit_now(code)
}

/// Keeps stdout for the result line: fd 1 becomes stderr, so nothing GTK, WebKit or the processes they start print
/// reaches the GUI as a result, and stdout ends when the helper does.
pub fn reserve_stdout() {
  match std::io::stdout().as_fd().try_clone_to_owned() {
    Ok(channel) => {
      let _ = RESULT.set(File::from(channel));
      redirect_stdout_to_stderr();
    }
    Err(err) => finish(internal(format!("stdout could not be reserved: {err}"))),
  }
}

#[expect(unsafe_code, reason = "dup2 has no safe wrapper in std")]
fn redirect_stdout_to_stderr() {
  // SAFETY: both descriptors are open for the whole process; no Rust value owns fd 1, and `RESULT` holds its own
  // close-on-exec duplicate of the old stdout.
  if unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
    note!(
      "stdout could not be pointed at stderr: {}",
      std::io::Error::last_os_error()
    );
  }
}

/// Reads stdin until it ends: the GUI closed it to cancel, or the GUI is gone. Then exits 1 without a result.
pub fn watch_stdin() {
  let spawned = thread::Builder::new().name("stdin".into()).spawn(|| {
    let mut stdin = std::io::stdin().lock();
    let mut buf = [0; 512];
    loop {
      match stdin.read(&mut buf) {
        Ok(0) => break,
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
        Err(_) => break,
      }
    }
    claim();
    exit_now(1)
  });
  if let Err(err) = spawned {
    finish(internal(format!("the stdin watcher could not start: {err}")));
  }
}

/// Only the first caller goes on; any later one waits for the process to end.
fn claim() {
  if ENDING.swap(true, Ordering::SeqCst) {
    loop {
      thread::park();
    }
  }
}

#[expect(
  unsafe_code,
  reason = "_exit ends the process at once from any thread, without exit handlers GTK and WebKit may still use"
)]
fn exit_now(code: i32) -> ! {
  // SAFETY: `_exit` takes no pointers, touches no Rust state and never returns.
  unsafe { libc::_exit(code) }
}
