//! The one way out of the process: one result line on stdout and its exit code, or exit code 1 without a line
//! when stdin ends.

use std::fs::File;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(windows)]
use std::os::windows::io::AsHandle;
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

/// Keeps stdout for the result line: fd 1 becomes stderr, so nothing the window, its browser engine or the processes
/// they start print reaches the GUI as a result, and stdout ends when the helper does.
pub fn reserve_stdout() {
  #[cfg(unix)]
  let channel = std::io::stdout().as_fd().try_clone_to_owned();
  #[cfg(windows)]
  let channel = std::io::stdout().as_handle().try_clone_to_owned();
  match channel {
    Ok(channel) => {
      let _ = RESULT.set(File::from(channel));
      redirect_stdout_to_stderr();
    }
    Err(err) => finish(internal(format!("stdout could not be reserved: {err}"))),
  }
}

/// On Windows this also changes the standard handle, and with it the stdout of std.
#[expect(unsafe_code, reason = "dup2 has no safe wrapper in std")]
fn redirect_stdout_to_stderr() {
  const STDOUT: i32 = 1;
  const STDERR: i32 = 2;
  // SAFETY: both descriptors are open for the whole process; no Rust value owns fd 1, and `RESULT` holds its own
  // duplicate of the old stdout, which no process that starts from here inherits.
  if unsafe { libc::dup2(STDERR, STDOUT) } < 0 {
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

#[cfg(unix)]
#[expect(
  unsafe_code,
  reason = "_exit ends the process at once from any thread, without exit handlers GTK and WebKit may still use"
)]
fn exit_now(code: i32) -> ! {
  // SAFETY: `_exit` takes no pointers, touches no Rust state and never returns.
  unsafe { libc::_exit(code) }
}

/// `_exit` would first let every loaded library end, in a process whose other threads are gone by then.
#[cfg(windows)]
#[expect(
  unsafe_code,
  reason = "TerminateProcess ends the process at once from any thread, without code a library may still run"
)]
fn exit_now(code: i32) -> ! {
  use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
  // SAFETY: the pseudo handle of this process is always valid, and the call takes no pointers.
  let _ = unsafe { TerminateProcess(GetCurrentProcess(), code.cast_unsigned()) };
  std::process::abort()
}

#[cfg(test)]
mod tests {
  use std::process::{Command, Stdio};

  use gp_sso::contract::RetryReason;

  use super::*;

  const ROLE: &str = "GP_SSO_TEST_ROLE";

  /// No test: a helper for the two below, in a process of its own.
  #[test]
  fn a_helper() {
    let Some(role) = std::env::var_os(ROLE) else {
      return;
    };
    reserve_stdout();
    println!("not a result");
    watch_stdin();
    if role == "waits" {
      note!("waiting");
      loop {
        thread::park();
      }
    }
    finish(match role.to_str().unwrap() {
      "retry" => SsoResult::Retry {
        reason: RetryReason::LoadFailed,
        origins: Vec::new(),
      },
      "cancelled" => SsoResult::Cancelled,
      _ => internal("no such role"),
    })
  }

  fn helper(role: &str) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
      .args(["--exact", "end::tests::a_helper", "--nocapture"])
      .env(ROLE, role)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()
      .unwrap()
  }

  #[test]
  fn a_result_is_the_last_line_of_stdout_and_other_output_goes_to_stderr() {
    for (role, code) in [("cancelled", 1), ("retry", 4), ("failed", 3)] {
      let mut child = helper(role);
      let stdin = child.stdin.take();
      let output = child.wait_with_output().unwrap();
      drop(stdin);
      let (stdout, stderr) = (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
      );
      let result: SsoResult = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
      assert_eq!((result.exit_code(), output.status.code()), (code, Some(code)), "{role}");
      assert!(!stdout.contains("not a result"), "{stdout}");
      assert!(stderr.contains("not a result"), "{stderr}");
    }
  }

  #[test]
  fn the_end_of_stdin_ends_the_helper_without_a_result() {
    let mut child = helper("waits");
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains('{'), "{stdout}");
  }
}
