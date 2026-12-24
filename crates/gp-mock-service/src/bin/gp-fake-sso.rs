//! Stand-in for `gp-client-sso`: reads the request line, records it, then runs the script line of this
//! launch from `GP_FAKE_SSO_SCRIPT`. A request that fails the contract ends with `failed{internal}`, as
//! in the real helper. See the README of gp-mock-service.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gp_mock_service::fake_sso::{self, Ignore, Script, SsoRecord, Step};
use gp_protocol::{Failure, FailureKind};
use gp_sso::contract::{CONTRACT_VERSION, MAX_REQUEST_LEN, SsoRequest, SsoResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Not a contract exit code, so the GUI treats a broken test setup as an abnormal end.
const SETUP_ERROR: u8 = 125;
/// How often a sleeping or hanging helper checks that its parent still runs.
const PARENT_CHECK: Duration = Duration::from_millis(200);

fn main() -> ExitCode {
  match run() {
    Ok(never) => match never {},
    Err(message) => {
      eprintln!("gp-fake-sso: {message}");
      ExitCode::from(SETUP_ERROR)
    }
  }
}

fn run() -> Result<Infallible, String> {
  let parent = Parent::current();
  let script_path = std::env::var_os(fake_sso::SCRIPT_ENV).ok_or(format!("{} is not set", fake_sso::SCRIPT_ENV))?;
  let script = Script::load(&script_path).map_err(|err| format!("{}: {err}", script_path.to_string_lossy()))?;
  let record = std::env::var_os(fake_sso::RECORD_ENV).map(PathBuf::from);
  let (request, request_error) = read_request();
  let launch = match &record {
    Some(path) => fake_sso::read_records(path)
      .map_err(|err| format!("{}: {err}", path.display()))?
      .iter()
      .filter(|record| matches!(record, SsoRecord::Start { .. }))
      .count(),
    None if script.launches() == 1 => 0,
    None => {
      return Err(format!(
        "{} has {} launches; set {} so each launch runs its own line",
        script_path.to_string_lossy(),
        script.launches(),
        fake_sso::RECORD_ENV
      ));
    }
  };
  let invalid = request_error.clone();
  let pid = std::process::id();
  let env: BTreeMap<String, String> = std::env::vars()
    .filter(|(name, _)| name.starts_with("WEBKIT_") || name.starts_with("LIBGL_") || name == "GDK_BACKEND")
    .collect();
  let start = SsoRecord::Start {
    launch,
    pid,
    pgid: process_group(),
    request,
    request_error,
    env,
  };
  append(record.as_ref(), &start)?;
  if let Some(detail) = invalid {
    finish(&SsoResult::Failed {
      failure: Failure {
        kind: FailureKind::Internal,
        detail,
        server: None,
        unsupported: None,
      },
    })?;
  }

  let ignore_eof = Arc::new(AtomicBool::new(false));
  watch_stdin(record.clone(), launch, Arc::clone(&ignore_eof));
  let mut _sigterm = None;
  for step in script.launch(launch) {
    match step {
      Step::Result(result) => finish(result)?,
      Step::Stdout(value) => print(value)?,
      Step::Stderr(text) => eprintln!("{text}"),
      Step::Sleep(duration) => sleep(parent, *duration),
      Step::Ignore(Ignore::Eof) => ignore_eof.store(true, Ordering::SeqCst),
      Step::Ignore(Ignore::Sigterm) => _sigterm = Some(ignore_sigterm()?),
      Step::Exit(code) => std::process::exit(*code),
      Step::Hang => loop {
        sleep(parent, PARENT_CHECK);
      },
    }
  }
  Err("the script ended without `result`, `exit` or `hang`".to_owned())
}

/// The request as sent, and why it fails the contract, if it does.
fn read_request() -> (Option<Value>, Option<String>) {
  let mut line = Vec::new();
  let limit = u64::try_from(MAX_REQUEST_LEN + 1).unwrap_or(u64::MAX);
  let read = std::io::stdin().lock().take(limit).read_until(b'\n', &mut line);
  let error = |message: String| (None, Some(message));
  match read {
    Err(err) => return error(format!("reading stdin: {err}")),
    Ok(_) if line.last() != Some(&b'\n') && line.len() > MAX_REQUEST_LEN => {
      return error("the request line is over 1 MiB".to_owned());
    }
    Ok(_) if line.last() != Some(&b'\n') => return error("stdin ended before a complete request line".to_owned()),
    Ok(_) => {}
  }
  let raw = match serde_json::from_slice::<Value>(&line) {
    Ok(raw) => raw,
    Err(err) => return error(format!("the request is not JSON: {err}")),
  };
  let problem = match SsoRequest::deserialize(&raw) {
    Ok(request) if request.v == CONTRACT_VERSION => None,
    Ok(request) => Some(format!("contract version {} is not {CONTRACT_VERSION}", request.v)),
    Err(err) => Some(format!("not an SsoRequest: {err}")),
  };
  (Some(raw), problem)
}

fn finish(result: &SsoResult) -> Result<Infallible, String> {
  print(result)?;
  std::process::exit(result.exit_code())
}

fn print(value: &impl Serialize) -> Result<(), String> {
  let mut out = std::io::stdout().lock();
  serde_json::to_writer(&mut out, value)
    .map_err(std::io::Error::other)
    .and_then(|()| writeln!(out))
    .and_then(|()| out.flush())
    .map_err(|err| format!("stdout: {err}"))
}

/// Reads stdin to its end; at EOF the helper exits 1 without a result, as the real one does, unless a
/// step said to ignore it.
fn watch_stdin(record: Option<PathBuf>, launch: usize, ignore: Arc<AtomicBool>) {
  std::thread::spawn(move || {
    let mut buffer = [0; 4096];
    let mut stdin = std::io::stdin();
    while matches!(stdin.read(&mut buffer), Ok(read) if read > 0) {}
    #[cfg(windows)]
    let _ = STDIN_ENDED.set(Instant::now());
    let _ = append(record.as_ref(), &SsoRecord::Eof { launch });
    if !ignore.load(Ordering::SeqCst) {
      std::process::exit(1);
    }
  });
}

/// Sleeps in slices. Once the parent is gone the helper exits 1, as the real one does at the stdin EOF
/// that brings, so a helper that ignores EOF never outlives the process that started it.
fn sleep(parent: Parent, duration: Duration) {
  let deadline = Instant::now() + duration;
  loop {
    if parent.gone() {
      std::process::exit(1);
    }
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
      return;
    }
    std::thread::sleep(left.min(PARENT_CHECK));
  }
}

/// The process that started the helper.
#[cfg(unix)]
#[derive(Clone, Copy)]
struct Parent(u32);

#[cfg(unix)]
impl Parent {
  fn current() -> Self {
    Self(std::os::unix::process::parent_id())
  }

  fn gone(self) -> bool {
    std::os::unix::process::parent_id() != self.0
  }
}

/// Windows does not tell a process that its parent has gone. The end of its stdin does, but that is also how
/// a parent that still runs asks it to end, so it lasts a while after that.
#[cfg(windows)]
#[derive(Clone, Copy)]
struct Parent;

#[cfg(windows)]
static STDIN_ENDED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

#[cfg(windows)]
impl Parent {
  fn current() -> Self {
    Self
  }

  fn gone(self) -> bool {
    STDIN_ENDED
      .get()
      .is_some_and(|ended| ended.elapsed() > Duration::from_secs(30))
  }
}

/// Windows has no SIGTERM to ignore.
#[cfg(windows)]
fn ignore_sigterm() -> Result<(), String> {
  Ok(())
}

/// A handler that swallows SIGTERM stays installed while the returned values live.
#[cfg(unix)]
fn ignore_sigterm() -> Result<(tokio::runtime::Runtime, tokio::signal::unix::Signal), String> {
  let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_io()
    .build()
    .map_err(|err| format!("runtime: {err}"))?;
  let signal = {
    let _entered = runtime.enter();
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
      .map_err(|err| format!("SIGTERM: {err}"))?
  };
  Ok((runtime, signal))
}

fn process_group() -> Option<u32> {
  let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
  let (_, fields) = stat.rsplit_once(')')?;
  fields.split_whitespace().nth(2)?.parse().ok()
}

fn append(record: Option<&PathBuf>, entry: &SsoRecord) -> Result<(), String> {
  match record {
    Some(path) => fake_sso::append_record(path, entry).map_err(|err| format!("{}: {err}", path.display())),
    None => Ok(()),
  }
}
