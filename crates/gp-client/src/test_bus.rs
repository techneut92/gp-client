//! Tests on a private session bus: a `dbus-daemon` of their own with no service directories, so
//! nothing on it starts by activation and nothing reaches the desktop. Each such test runs again in a
//! child process whose session bus that is.

use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use zbus::Connection;

/// Set in the child, to the private bus's address.
const BUS_VAR: &str = "GP_CLIENT_TEST_BUS";
pub(crate) const WAIT: Duration = Duration::from_secs(10);

const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

struct PrivateBus {
  child: Child,
  address: String,
  dir: PathBuf,
}

impl PrivateBus {
  fn start() -> Self {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
      "gp-client-bus-{}-{}",
      std::process::id(),
      NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    let config = dir.join("bus.conf");
    std::fs::write(&config, CONFIG.replace("@DIR@", &dir.display().to_string())).expect("the bus configuration");
    let mut child = Command::new("dbus-daemon")
      .arg(format!("--config-file={}", config.display()))
      .args(["--nofork", "--print-address=1"])
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .spawn()
      .unwrap_or_else(|e| panic!("the bus tests need dbus-daemon on PATH (the dbus-daemon package): {e}"));
    let stdout = child.stdout.take().expect("piped");
    let mut bus = Self {
      child,
      address: String::new(),
      dir,
    };
    let (sender, address) = channel();
    thread::spawn(move || {
      let mut line = String::new();
      let _ = BufReader::new(stdout).read_line(&mut line);
      let _ = sender.send(line);
    });
    bus.address = address
      .recv_timeout(WAIT)
      .expect("dbus-daemon prints its address")
      .trim()
      .to_owned();
    assert!(!bus.address.is_empty(), "dbus-daemon printed no address");
    bus
  }
}

impl Drop for PrivateBus {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
    let _ = std::fs::remove_dir_all(&self.dir);
  }
}

/// Runs the test `name` of `module` again in a child process on a private bus and returns false
/// once it passed there; returns true in that child, which runs the test's body.
pub(crate) fn isolated(module: &str, name: &str) -> bool {
  if let Some(bus) = std::env::var_os(BUS_VAR) {
    assert_eq!(
      std::env::var_os("DBUS_SESSION_BUS_ADDRESS"),
      Some(bus),
      "the bus tests run on their private bus only"
    );
    return true;
  }
  let path = module.split_once("::").map_or(module, |(_, path)| path);
  let test = format!("{path}::{name}");
  let bus = PrivateBus::start();
  let log = bus.dir.join("child.log");
  let out = File::create(&log).expect("the child's log");
  let mut child = Command::new(std::env::current_exe().expect("the test binary"))
    .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
    .env(BUS_VAR, &bus.address)
    .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
    .env("DBUS_SYSTEM_BUS_ADDRESS", &bus.address)
    .env_remove("WAYLAND_DISPLAY")
    .env_remove("WAYLAND_SOCKET")
    .env_remove("DISPLAY")
    .stdin(Stdio::null())
    .stdout(out.try_clone().expect("the child's log"))
    .stderr(out)
    .spawn()
    .expect("the test binary starts");
  let deadline = Instant::now() + Duration::from_secs(120);
  let status = loop {
    if let Some(status) = child.try_wait().expect("the child runs") {
      break status;
    }
    if Instant::now() > deadline {
      let _ = child.kill();
      let _ = child.wait();
      panic!(
        "{test} did not end within 2 minutes:\n{}",
        std::fs::read_to_string(&log).unwrap_or_default()
      );
    }
    thread::sleep(Duration::from_millis(20));
  };
  let output = std::fs::read_to_string(&log).unwrap_or_default();
  assert!(
    status.success() && output.contains("1 passed"),
    "{test} failed in its child:\n{output}"
  );
  false
}

fn address() -> String {
  std::env::var(BUS_VAR).expect("a bus test runs in its child")
}

/// A connection to the private bus, built further by `build`.
pub(crate) fn connect(
  build: impl FnOnce(zbus::connection::Builder<'static>) -> zbus::connection::Builder<'static>,
) -> Connection {
  let builder = zbus::connection::Builder::address(address().as_str());
  zbus::block_on(build(builder).build()).expect("on the private bus")
}

/// Polls `check` until it holds, for at most [`WAIT`].
pub(crate) fn until(what: &str, mut check: impl FnMut() -> bool) {
  let deadline = Instant::now() + WAIT;
  while !check() {
    assert!(Instant::now() < deadline, "{what} within {WAIT:?}");
    thread::sleep(Duration::from_millis(10));
  }
}

/// Runs the app's tasks until `check` holds, for at most [`WAIT`]; threads on the bus wake them in
/// real time.
#[cfg(feature = "capture")]
pub(crate) fn settle(
  cx: &mut gpui_kit::TestAppContext,
  what: &str,
  mut check: impl FnMut(&mut gpui_kit::TestAppContext) -> bool,
) {
  let deadline = Instant::now() + WAIT;
  loop {
    cx.run_until_parked();
    if check(cx) {
      return;
    }
    assert!(Instant::now() < deadline, "{what} within {WAIT:?}");
    thread::sleep(Duration::from_millis(10));
  }
}
