//! Runs the real helper binary on a test desktop and watches its stderr, stdout and windows.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gp_protocol::SamlMethod;
use gp_sso::contract::{CONTRACT_VERSION, SsoRequest, SsoResult, SsoStrings, UserAgent};

use super::desktop::Desktop;
use super::process::{self, Child};

pub const LONG: Duration = Duration::from_secs(40);

pub fn strings() -> SsoStrings {
  SsoStrings {
    window_title: "Sign in".into(),
    address_loading: "Loading sign-in page".into(),
    status_loading: "Loading sign-in".into(),
    status_restarting: "Restarting sign-in".into(),
    status_failed: "The sign-in page could not be loaded".into(),
    status_rejected: "The identity provider did not complete the sign-in".into(),
    status_tls_handshake: "Secure connection failed.".into(),
    status_tls_identity: "Cannot verify this server's identity.".into(),
    status_cert_bypassed: "Certificate verification is bypassed in this window.".into(),
    tls_reason_expired: "The certificate has expired.".into(),
    tls_reason_not_yet_valid: "The certificate is not valid yet.".into(),
    tls_reason_untrusted: "The certificate was issued by an untrusted authority.".into(),
    tls_reason_hostname: "The certificate does not match this server's hostname.".into(),
    tls_reason_invalid: "The server's certificate could not be verified.".into(),
    tls_reason_handshake: "The server could not establish a compatible TLS connection.".into(),
    try_again: "Try again".into(),
    cancel: "Cancel".into(),
  }
}

pub fn request(method: SamlMethod, saml_request: impl Into<String>, data_dir: &Path) -> SsoRequest {
  SsoRequest {
    v: CONTRACT_VERSION,
    server: "https://vpn.example.com".into(),
    gateway: false,
    saml_method: method,
    saml_request: saml_request.into(),
    user_agent: UserAgent {
      prefix: "PAN GlobalProtect/6.3.3-650 (Microsoft Windows 11 Pro, 64-bit)".into(),
      projected_default: None,
    },
    ignore_tls_errors: false,
    forget_origins: Vec::new(),
    attempt: 1,
    data_dir: data_dir.into(),
    cache_dir: data_dir.into(),
    ca_files: Vec::new(),
    lang: "en".into(),
    strings: strings(),
    session_cookies: Vec::new(),
    proxy: None,
  }
}

pub struct Helper {
  child: Child,
  stdin: Option<Box<dyn Write>>,
  stdout: Arc<Mutex<Vec<u8>>>,
  stderr: Arc<Mutex<Vec<String>>>,
  started: Instant,
}

pub struct Ended {
  pub code: Option<i32>,
  pub stdout: String,
  /// From the start to the exit.
  pub elapsed: Duration,
  pub exited: Instant,
  pub stderr: String,
}

impl Ended {
  /// The one result line, checked against the exit code.
  pub fn result(&self) -> SsoResult {
    let lines: Vec<&str> = self.stdout.lines().collect();
    assert_eq!(
      lines.len(),
      1,
      "stdout is not one line: {:?}\n{}",
      self.stdout,
      self.stderr
    );
    let result: SsoResult = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
      self.code,
      Some(result.exit_code()),
      "exit code and result differ\n{}",
      self.stderr
    );
    result
  }
}

impl Helper {
  pub fn start(desktop: &Desktop, request: &SsoRequest) -> Self {
    Self::start_with(desktop, request, &[])
  }

  /// `start` with `env` added to the desktop's environment, as a GUI started with it would pass it on.
  pub fn start_with(desktop: &Desktop, request: &SsoRequest, env: &[(&str, &str)]) -> Self {
    let mut line = serde_json::to_vec(request).unwrap();
    line.push(b'\n');
    let mut command = process::command(Some(desktop));
    command.envs(env.iter().copied());
    Self::feed(Self::spawn(&mut command, Some(desktop)), &line)
  }

  /// Without a display or bus: for runs that end before GTK starts.
  pub fn bare(args: &[&str], input: &[u8]) -> Self {
    let mut command = process::command(None);
    command
      .args(args)
      .env_clear()
      .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    Self::feed(Self::spawn(&mut command, None), input)
  }

  /// Writes `input` and keeps stdin open. A helper that stops reading early makes the write fail, which is fine.
  fn feed(mut helper: Self, input: &[u8]) -> Self {
    if let Some(stdin) = helper.stdin.as_mut() {
      let _ = stdin.write_all(input);
    }
    helper
  }

  fn spawn(command: &mut Command, desktop: Option<&Desktop>) -> Self {
    let mut child = process::spawn(command, desktop);
    let stdout: Arc<Mutex<Vec<u8>>> = Arc::default();
    let stderr: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut out = child.stdout.take().unwrap();
    let sink = Arc::clone(&stdout);
    std::thread::spawn(move || {
      let mut buf = [0; 4096];
      while let Ok(read) = out.read(&mut buf) {
        if read == 0 {
          break;
        }
        sink.lock().unwrap().extend_from_slice(&buf[..read]);
      }
    });
    let err = child.stderr.take().unwrap();
    let sink = Arc::clone(&stderr);
    std::thread::spawn(move || {
      for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
        sink.lock().unwrap().push(String::from_utf8_lossy(&line).into_owned());
      }
    });
    Self {
      stdin: child.stdin.take().map(|stdin| Box::new(stdin) as Box<dyn Write>),
      child,
      stdout,
      stderr,
      started: Instant::now(),
    }
  }

  pub fn pid(&self) -> u32 {
    self.child.id()
  }

  pub fn close_stdin(&mut self) {
    self.stdin = None;
  }

  pub fn running(&mut self) -> bool {
    self.child.try_wait().unwrap().is_none()
  }

  /// The helper's own diagnostics, without protocol traces.
  pub fn stderr(&self) -> String {
    let lines = self.stderr.lock().unwrap();
    lines
      .iter()
      .filter(|line| !line.starts_with('['))
      .cloned()
      .collect::<Vec<_>>()
      .join("\n")
  }

  pub fn saw(&self, needle: &str) -> bool {
    self.stderr.lock().unwrap().iter().any(|line| line.contains(needle))
  }

  /// Waits for a stderr line containing `needle`, failing the test after `timeout`.
  pub fn expect_note(&mut self, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !self.saw(needle) {
      assert!(
        Instant::now() < deadline && self.running(),
        "no {needle:?} on stderr\n{}",
        self.stderr()
      );
      std::thread::sleep(Duration::from_millis(25));
    }
  }

  /// How many top-level windows the helper has created so far.
  pub fn toplevels(&self, desktop: &Desktop) -> usize {
    process::toplevels(desktop, self.pid(), &self.stderr.lock().unwrap(), self.started)
  }

  /// Whether a top-level window of the helper has been mapped.
  pub fn mapped(&self, desktop: &Desktop) -> bool {
    self.mapped_at(desktop).is_some()
  }

  /// When the first top-level window was mapped, measured from the start.
  pub fn mapped_at(&self, desktop: &Desktop) -> Option<Duration> {
    process::mapped_at(desktop, self.pid(), &self.stderr.lock().unwrap(), self.started)
      .map(|at| at.duration_since(self.started))
  }

  pub fn expect_mapped(&mut self, desktop: &Desktop, timeout: Duration) -> Duration {
    let deadline = Instant::now() + timeout;
    loop {
      if let Some(at) = self.mapped_at(desktop) {
        return at;
      }
      assert!(
        Instant::now() < deadline && self.running(),
        "no window was mapped\n{}",
        self.stderr()
      );
      std::thread::sleep(Duration::from_millis(25));
    }
  }

  pub fn wait(&mut self, timeout: Duration) -> Ended {
    let deadline = Instant::now() + timeout;
    let status = loop {
      if let Some(status) = self.child.try_wait().unwrap() {
        break status;
      }
      if Instant::now() >= deadline {
        panic!("the helper did not end within {timeout:?}\n{}", self.stderr());
      }
      std::thread::sleep(Duration::from_millis(10));
    };
    let exited = Instant::now();
    let elapsed = exited.duration_since(self.started);
    // The stdout reader finishes once the pipe closes, which is at the helper's exit.
    let drained = Instant::now() + Duration::from_secs(5);
    while Arc::strong_count(&self.stdout) > 1 && Instant::now() < drained {
      std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(50));
    Ended {
      code: status.code(),
      stdout: String::from_utf8_lossy(&self.stdout.lock().unwrap()).into_owned(),
      elapsed,
      exited,
      stderr: self.stderr(),
    }
  }
}

impl Drop for Helper {
  fn drop(&mut self) {
    process::kill_all(&mut self.child);
  }
}
