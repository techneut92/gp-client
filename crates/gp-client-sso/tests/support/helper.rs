//! Runs the real helper binary on a test desktop and watches its stderr, stdout and windows.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gp_protocol::SamlMethod;
use gp_sso::contract::{CONTRACT_VERSION, SsoRequest, SsoResult, SsoStrings, UserAgent};

use super::desktop::{Backend, Desktop};

pub const LONG: Duration = Duration::from_secs(40);
/// Another way to start the helper, such as `flatpak run --command=gp-client-sso <app id>`, split on whitespace.
const COMMAND_VAR: &str = "GP_CLIENT_SSO_COMMAND";
/// A word of `GP_CLIENT_SSO_COMMAND` that stands for one `--env=NAME=VALUE` per variable of the test desktop, for a
/// command such as `flatpak-spawn` that does not start the helper in the environment it was given.
const DESKTOP_ENV: &str = "@env";

/// The helper's command line on `desktop`: `GP_CLIENT_SSO_COMMAND` when set, else the binary cargo built.
pub fn command_line(desktop: Option<&Desktop>) -> Vec<String> {
  match std::env::var(COMMAND_VAR) {
    Ok(line) if !line.trim().is_empty() => expand(&line, &desktop.map(Desktop::variables).unwrap_or_default()),
    _ => vec![env!("CARGO_BIN_EXE_gp-client-sso").to_owned()],
  }
}

fn expand(line: &str, variables: &[(&str, OsString)]) -> Vec<String> {
  line
    .split_whitespace()
    .flat_map(|word| {
      if word == DESKTOP_ENV {
        variables
          .iter()
          .map(|(name, value)| format!("--env={name}={}", value.to_string_lossy()))
          .collect()
      } else {
        vec![word.to_owned()]
      }
    })
    .collect()
}

/// Whether the helper runs through another command, which may need the machine's session services.
pub fn wrapped() -> bool {
  command_line(None) != [env!("CARGO_BIN_EXE_gp-client-sso")]
}

pub fn command(desktop: Option<&Desktop>) -> Command {
  let line = command_line(desktop);
  let mut command = Command::new(&line[0]);
  command.args(&line[1..]);
  command
}

#[test]
fn the_desktop_environment_is_passed_where_the_command_asks_for_it() {
  let variables = [
    ("DISPLAY", OsString::from(":301")),
    ("HOME", OsString::from("/tmp/t/home")),
  ];
  assert_eq!(
    expand(
      "flatpak-spawn --sandbox --clear-env  @env --env=GTK_A11Y=none gp-client-sso",
      &variables
    ),
    [
      "flatpak-spawn",
      "--sandbox",
      "--clear-env",
      "--env=DISPLAY=:301",
      "--env=HOME=/tmp/t/home",
      "--env=GTK_A11Y=none",
      "gp-client-sso"
    ]
  );
  assert_eq!(
    expand("flatpak run @env --command=gp-client-sso app", &[]),
    ["flatpak", "run", "--command=gp-client-sso", "app"]
  );
}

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
  stdin: Option<ChildStdin>,
  stdout: Arc<Mutex<Vec<u8>>>,
  stderr: Arc<Mutex<Vec<String>>>,
  backend: Backend,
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
    let mut command = command(Some(desktop));
    desktop.apply(&mut command);
    command.envs(env.iter().copied());
    Self::feed(Self::spawn(command, desktop.backend), &line)
  }

  /// Without a display or bus: for runs that end before GTK starts.
  pub fn bare(args: &[&str], input: &[u8]) -> Self {
    let mut command = command(None);
    command
      .args(args)
      .env_clear()
      .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    Self::feed(Self::spawn(command, Backend::X11), input)
  }

  /// Writes `input` and keeps stdin open. A helper that stops reading early makes the write fail, which is fine.
  fn feed(mut helper: Self, input: &[u8]) -> Self {
    if let Some(stdin) = helper.stdin.as_mut() {
      let _ = stdin.write_all(input);
    }
    helper
  }

  fn spawn(mut command: Command, backend: Backend) -> Self {
    command
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .process_group(0);
    let mut child = command.spawn().unwrap();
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
      stdin: child.stdin.take(),
      child,
      stdout,
      stderr,
      backend,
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
    match self.backend {
      Backend::X11 => desktop.x11_maps().iter().filter(|(_, at)| *at >= self.started).count(),
      Backend::Wayland => {
        let lines = self.stderr.lock().unwrap();
        lines.iter().filter(|line| line.contains(".get_toplevel(")).count()
      }
    }
  }

  /// Whether a top-level window of the helper has been mapped.
  pub fn mapped(&self, desktop: &Desktop) -> bool {
    self.mapped_at(desktop).is_some()
  }

  /// When the first top-level window was mapped, measured from the start.
  pub fn mapped_at(&self, desktop: &Desktop) -> Option<Duration> {
    match self.backend {
      Backend::X11 => desktop
        .x11_maps()
        .into_iter()
        .find(|(_, at)| *at >= self.started)
        .map(|(_, at)| at.duration_since(self.started)),
      Backend::Wayland => wayland_mapped(&self.stderr.lock().unwrap()).then(|| self.started.elapsed()),
    }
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
    let _ = Command::new("kill")
      .args(["-KILL", "--", &format!("-{}", self.child.id())])
      .stderr(Stdio::null())
      .status();
    let _ = self.child.wait();
  }
}

/// An `xdg_toplevel` created and a buffer attached after it, in a `WAYLAND_DEBUG=client` trace. libwayland 1.23
/// and later name objects `wl_buffer#25`, older ones `wl_buffer@25`; `attach(nil, ..)` unmaps.
fn wayland_mapped(lines: &[String]) -> bool {
  lines
    .iter()
    .position(|line| line.contains(".get_toplevel("))
    .is_some_and(|at| lines[at..].iter().any(|line| line.contains(".attach(wl_buffer")))
}

#[test]
fn wayland_traces_of_both_formats_count_as_mapped() {
  let trace = |attach: &str| {
    [
      "[1234.567] {Default Queue}  -> xdg_surface#12.get_toplevel(new id xdg_toplevel#13)".to_owned(),
      format!("[1234.590] {{Default Queue}}  -> wl_surface#3.attach({attach}, 0, 0)"),
    ]
  };
  assert!(wayland_mapped(&trace("wl_buffer#25")));
  assert!(wayland_mapped(&trace("wl_buffer@25")));
  assert!(!wayland_mapped(&trace("nil")));
  assert!(!wayland_mapped(&trace("wl_buffer#25")[1..]));
}

/// The pids of the WebKit web processes started by `pid`, through any sandbox in between.
pub fn web_processes(pid: u32) -> Vec<u32> {
  let mut parents = Vec::new();
  for entry in std::fs::read_dir("/proc").unwrap().flatten() {
    let Some(child) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
      continue;
    };
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{child}/stat")) else {
      continue;
    };
    let Some((name, rest)) = stat.split_once(") ") else {
      continue;
    };
    let comm = name.split_once(" (").map_or("", |(_, comm)| comm).to_owned();
    let parent = rest.split_whitespace().nth(1).and_then(|ppid| ppid.parse::<u32>().ok());
    if let Some(parent) = parent {
      parents.push((child, parent, comm));
    }
  }
  let mut descendants = vec![pid];
  let mut index = 0;
  while index < descendants.len() {
    let current = descendants[index];
    descendants.extend(
      parents
        .iter()
        .filter(|(_, parent, _)| *parent == current)
        .map(|(child, ..)| *child),
    );
    index += 1;
  }
  parents
    .iter()
    .filter(|(child, _, comm)| descendants.contains(child) && comm.starts_with("WebKitWebProces"))
    .map(|(child, ..)| *child)
    .collect()
}

/// Whether `pid` is gone or only a zombie.
pub fn gone(pid: u32) -> bool {
  std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
    stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z'))
  })
}

pub fn kill(pid: u32) {
  let killed = Command::new("kill").args(["-KILL", &pid.to_string()]).status().unwrap();
  assert!(killed.success(), "kill {pid} failed");
}
