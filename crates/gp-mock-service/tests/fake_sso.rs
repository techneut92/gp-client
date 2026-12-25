mod pipe;

use std::io::Write;
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use gp_mock_service::fake_sso::{self, SsoRecord};
use gp_protocol::FailureKind;
use gp_sso::contract::{RetryReason, SsoRequest, SsoResult};
use pipe::{Lines, WAIT};
use serde_json::{Value, json};

fn request() -> String {
  let strings: serde_json::Map<String, Value> = [
    "windowTitle",
    "addressLoading",
    "statusLoading",
    "statusRestarting",
    "statusFailed",
    "statusRejected",
    "statusTlsHandshake",
    "statusTlsIdentity",
    "statusCertBypassed",
    "tlsReasonExpired",
    "tlsReasonNotYetValid",
    "tlsReasonUntrusted",
    "tlsReasonHostname",
    "tlsReasonInvalid",
    "tlsReasonHandshake",
    "tryAgain",
    "cancel",
  ]
  .into_iter()
  .map(|key| (key.to_owned(), Value::String(key.to_owned())))
  .collect();
  let request = json!({
    "v": 1,
    "server": "https://vpn.example.com",
    "gateway": false,
    "samlMethod": "REDIRECT",
    "samlRequest": "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL",
    "userAgent": {"prefix": "PAN GlobalProtect", "projectedDefault": null},
    "ignoreTlsErrors": false,
    "forgetOrigins": [],
    "attempt": 1,
    "dataDir": "/tmp/data",
    "cacheDir": "/tmp/data",
    "caFiles": [],
    "lang": "en",
    "strings": strings,
  });
  serde_json::from_value::<SsoRequest>(request.clone()).expect("the test request fits the contract");
  format!("{request}\n")
}

fn script(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios/sso").join(name)
}

struct Launch {
  child: Child,
  stdin: Option<ChildStdin>,
  stdout: Lines,
  stderr: Lines,
}

impl Launch {
  fn start(script: &Path, record: &Path, line: &str, env: &[(&str, &str)]) -> Self {
    Self::spawn(script, Some(record), line, env)
  }

  fn spawn(script: &Path, record: Option<&Path>, line: &str, env: &[(&str, &str)]) -> Self {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gp-fake-sso"));
    command
      .env(fake_sso::SCRIPT_ENV, script)
      .env_remove(fake_sso::RECORD_ENV);
    if let Some(record) = record {
      command.env(fake_sso::RECORD_ENV, record);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
      .env_remove("WEBKIT_DISABLE_DMABUF_RENDERER")
      .envs(env.iter().copied())
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()
      .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(line.as_bytes()).unwrap();
    let stdout = Lines::new("the stdout of gp-fake-sso", child.stdout.take().unwrap());
    let stderr = Lines::new("the stderr of gp-fake-sso", child.stderr.take().unwrap());
    Self {
      child,
      stdin: Some(stdin),
      stdout,
      stderr,
    }
  }

  fn stdout_line(&self) -> String {
    self.stdout.line()
  }

  fn stderr_line(&self) -> String {
    self.stderr.line()
  }

  fn wait(&mut self) -> ExitStatus {
    let deadline = Instant::now() + WAIT;
    loop {
      if let Some(status) = self.child.try_wait().unwrap() {
        return status;
      }
      assert!(Instant::now() <= deadline, "gp-fake-sso did not end");
      std::thread::sleep(Duration::from_millis(20));
    }
  }

  fn result(&mut self) -> (SsoResult, i32) {
    let result: SsoResult = serde_json::from_str(&self.stdout_line()).unwrap();
    let code = self.wait().code().expect("an exit code");
    assert_eq!(code, result.exit_code());
    (result, code)
  }
}

/// A test that fails half-way leaves no helper behind, also one that ignores EOF and SIGTERM.
impl Drop for Launch {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

#[test]
fn success_prints_the_result_with_its_exit_code_and_records_the_launch() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let mut launch = Launch::start(
    &script("success.jsonl"),
    &record,
    &request(),
    &[("WEBKIT_DISABLE_DMABUF_RENDERER", "1")],
  );
  let (result, code) = launch.result();
  assert!(matches!(result, SsoResult::Success { .. }), "{result:?}");
  assert_eq!(code, 0);
  let pid = launch.child.id();
  let records = fake_sso::read_records(&record).unwrap();
  let [
    SsoRecord::Start {
      launch,
      pid: recorded_pid,
      pgid,
      request,
      request_error,
      env,
    },
  ] = &records[..]
  else {
    panic!("one start record expected: {records:?}");
  };
  assert_eq!((*launch, *recorded_pid, *pgid), (0, pid, cfg!(unix).then_some(pid)));
  assert_eq!(request.as_ref().unwrap()["samlMethod"], "REDIRECT");
  assert_eq!(request_error, &None);
  assert_eq!(env.get("WEBKIT_DISABLE_DMABUF_RENDERER").map(String::as_str), Some("1"));
}

#[test]
fn each_launch_runs_its_own_line_and_the_last_line_repeats() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let script = script("retry-then-success.jsonl");
  let (first, _) = Launch::start(&script, &record, &request(), &[]).result();
  assert!(
    matches!(
      first,
      SsoResult::Retry {
        reason: RetryReason::TemporarilyUnavailable,
        ..
      }
    ),
    "{first:?}"
  );
  for _ in 0..2 {
    let (next, code) = Launch::start(&script, &record, &request(), &[]).result();
    assert!(matches!(next, SsoResult::Success { .. }), "{next:?}");
    assert_eq!(code, 0);
  }
  let launches: Vec<usize> = fake_sso::read_records(&record)
    .unwrap()
    .into_iter()
    .filter_map(|record| match record {
      SsoRecord::Start { launch, .. } => Some(launch),
      SsoRecord::Eof { .. } => None,
    })
    .collect();
  assert_eq!(launches, [0, 1, 2]);
}

#[test]
fn stdin_eof_ends_a_waiting_helper_without_a_result() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let mut launch = Launch::start(&script("wait-for-eof.jsonl"), &record, &request(), &[]);
  drop(launch.stdin.take());
  assert_eq!(launch.wait().code(), Some(1));
  assert_eq!(launch.stdout_line(), "");
  let records = fake_sso::read_records(&record).unwrap();
  assert!(
    matches!(records[..], [SsoRecord::Start { .. }, SsoRecord::Eof { launch: 0 }]),
    "{records:?}"
  );
}

#[cfg(unix)]
#[test]
fn a_helper_that_ignores_eof_and_sigterm_ends_only_by_sigkill() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let mut launch = Launch::start(&script("hang-ignoring-eof-and-sigterm.jsonl"), &record, &request(), &[]);
  assert!(launch.stderr_line().contains("ignoring EOF and SIGTERM"));
  drop(launch.stdin.take());
  let pid = launch.child.id().to_string();
  assert!(Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
  std::thread::sleep(Duration::from_millis(300));
  assert!(
    launch.child.try_wait().unwrap().is_none(),
    "the helper ended before SIGKILL"
  );
  assert!(
    Command::new("kill")
      .args(["-KILL", "--", &format!("-{pid}")])
      .status()
      .unwrap()
      .success()
  );
  assert_eq!(launch.wait().signal(), Some(9));
  let records = fake_sso::read_records(&record).unwrap();
  assert!(
    matches!(records[..], [SsoRecord::Start { .. }, SsoRecord::Eof { launch: 0 }]),
    "{records:?}"
  );
}

/// The parent of a running process; `None` once it has ended, also as a zombie.
#[cfg(unix)]
fn parent_of(pid: u32) -> Option<u32> {
  let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
  let (_, fields) = stat.rsplit_once(')')?;
  let mut fields = fields.split_whitespace();
  let state = fields.next()?;
  let parent = fields.next()?.parse().ok()?;
  (state != "Z" && state != "X").then_some(parent)
}

/// Kills a process group when dropped.
#[cfg(unix)]
struct Group(u32);

#[cfg(unix)]
impl Drop for Group {
  fn drop(&mut self) {
    let _ = Command::new("kill")
      .args(["-KILL", "--", &format!("-{}", self.0)])
      .stderr(Stdio::null())
      .status();
  }
}

/// A test that dies before its `killpg` takes the helper's parent with it: a helper that ignores EOF and
/// SIGTERM must still end then, while its stdin stays open.
#[cfg(unix)]
#[test]
fn a_helper_that_ignores_eof_and_sigterm_ends_with_its_parent() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  // `sh` starts the helper on its own stdin and stderr and waits; the `:` keeps it from exec'ing it.
  let mut parent = Command::new("sh")
    .args(["-c", "\"$0\"; :", env!("CARGO_BIN_EXE_gp-fake-sso")])
    .env(fake_sso::SCRIPT_ENV, script("hang-ignoring-eof-and-sigterm.jsonl"))
    .env(fake_sso::RECORD_ENV, &record)
    .process_group(0)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  let _group = Group(parent.id());
  let mut stdin = parent.stdin.take().unwrap();
  stdin.write_all(request().as_bytes()).unwrap();
  let line = Lines::new("the stderr of sh", parent.stderr.take().unwrap()).line();
  assert!(line.contains("ignoring EOF and SIGTERM"), "{line}");
  let records = fake_sso::read_records(&record).unwrap();
  let [SsoRecord::Start { pid, .. }] = &records[..] else {
    panic!("one start record expected: {records:?}");
  };
  assert_eq!(parent_of(*pid), Some(parent.id()), "sh did not start the helper");
  parent.kill().unwrap();
  parent.wait().unwrap();
  let deadline = Instant::now() + Duration::from_secs(5);
  while parent_of(*pid).is_some() {
    assert!(Instant::now() <= deadline, "the helper outlived its parent");
    std::thread::sleep(Duration::from_millis(20));
  }
  drop(stdin);
}

#[cfg(unix)]
#[test]
fn a_dropped_launch_ends_a_helper_that_ignores_eof_and_sigterm() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let launch = Launch::start(&script("hang-ignoring-eof-and-sigterm.jsonl"), &record, &request(), &[]);
  assert!(launch.stderr_line().contains("ignoring EOF and SIGTERM"));
  let process = PathBuf::from(format!("/proc/{}", launch.child.id()));
  assert!(process.exists());
  drop(launch);
  assert!(!process.exists(), "the helper outlived its launch");
}

/// A helper that hangs before it prints fails the read that waits for its result instead of blocking
/// the suite, and the launch still ends it.
#[test]
fn a_helper_that_prints_no_result_fails_the_read_in_time() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let launch = Launch::start(&script("hang-ignoring-eof-and-sigterm.jsonl"), &record, &request(), &[]);
  let started = Instant::now();
  let read = std::panic::catch_unwind(AssertUnwindSafe(|| {
    launch.stdout.line_within(Duration::from_millis(300))
  }));
  let message = read.expect_err("a hanging helper printed a result");
  let message = message.downcast_ref::<String>().map_or("", String::as_str);
  assert_eq!(message, "the stdout of gp-fake-sso had no line within 300ms");
  assert!(started.elapsed() < WAIT, "the read outlived its deadline");
  #[cfg(unix)]
  {
    let process = PathBuf::from(format!("/proc/{}", launch.child.id()));
    drop(launch);
    assert!(!process.exists(), "the helper outlived its launch");
  }
}

#[test]
fn a_request_that_fails_the_contract_ends_with_an_internal_failure() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let line = request().replace("\"v\":1", "\"v\":2");
  let (result, code) = Launch::start(&script("success.jsonl"), &record, &line, &[]).result();
  let SsoResult::Failed { failure } = result else {
    panic!("expected failed, got {result:?}");
  };
  assert_eq!((failure.kind, code), (FailureKind::Internal, 3));
  let records = fake_sso::read_records(&record).unwrap();
  let [SsoRecord::Start { request_error, .. }] = &records[..] else {
    panic!("one start record expected: {records:?}");
  };
  assert_eq!(request_error.as_deref(), Some("contract version 2 is not 1"));
}

#[test]
fn the_error_71_launch_dies_like_gtk_on_a_wayland_protocol_error() {
  let dir = tempfile::tempdir().unwrap();
  let record = dir.path().join("record.jsonl");
  let mut launch = Launch::start(&script("error-71-then-success.jsonl"), &record, &request(), &[]);
  assert_eq!(launch.wait().code(), Some(1));
  let stderr: String = std::iter::from_fn(|| Some(launch.stderr_line()).filter(|line| !line.is_empty())).collect();
  assert!(
    stderr.contains("Error 71 (Protocol error) dispatching to Wayland display"),
    "{stderr}"
  );
  assert_eq!(launch.stdout_line(), "");
}

#[test]
fn a_script_with_several_launches_needs_the_record_file() {
  let mut launch = Launch::spawn(&script("retry-then-success.jsonl"), None, &request(), &[]);
  assert_eq!(launch.wait().code(), Some(125));
  let stderr = launch.stderr_line();
  assert!(
    stderr.contains("has 2 launches") && stderr.contains(fake_sso::RECORD_ENV),
    "{stderr}"
  );
  assert_eq!(launch.stdout_line(), "");
  let (result, code) = Launch::spawn(&script("success.jsonl"), None, &request(), &[]).result();
  assert!(matches!(result, SsoResult::Success { .. }), "{result:?}");
  assert_eq!(code, 0);
}
