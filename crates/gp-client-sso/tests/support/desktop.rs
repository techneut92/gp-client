//! A headless desktop per test: its own Xvfb or headless Wayland compositor and session bus, and a home of its own.
//! Nothing reaches the display, bus or files of the user running the tests. Wayland runs on weston, as design 7.7 has
//! it, except for a test that types keys: weston offers no virtual keyboard, so that one runs on sway, where `wtype`
//! types into the window. On X11 keys go through XTEST.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
  AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, KEY_PRESS_EVENT,
  KEY_RELEASE_EVENT, PropMode, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  @SERVICES@
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
  Tab,
  Return,
}

impl Key {
  const fn keysym(self) -> u32 {
    match self {
      Self::Tab => 0xff09,
      Self::Return => 0xff0d,
    }
  }

  const fn name(self) -> &'static str {
    match self {
      Self::Tab => "Tab",
      Self::Return => "Return",
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
  X11,
  Wayland,
}

/// A request a client sends to the window manager through the root window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WmRequest {
  /// `_NET_ACTIVE_WINDOW`: raise a window that is already shown.
  Activate,
  /// `_NET_WM_STATE` adding `_NET_WM_STATE_FULLSCREEN`.
  Fullscreen,
}

/// For a case that does not depend on the backend.
pub const ANY: Backend = Backend::X11;

/// Both backends of design 7.7, X11 first: a machine without a Wayland compositor still runs the X11 group, and then
/// fails the test instead of skipping Wayland.
pub fn backends() -> Vec<Backend> {
  vec![Backend::X11, Backend::Wayland]
}

/// The headless Wayland compositors the tests run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compositor {
  /// `weston --backend=headless`, as design 7.7 has it.
  Weston,
  /// Headless sway, whose virtual keyboard protocol lets `wtype` type keys; weston has none.
  Sway,
}

impl Compositor {
  const fn program(self) -> &'static str {
    match self {
      Self::Weston => "weston",
      Self::Sway => "sway",
    }
  }
}

/// A child process that is stopped when this value goes, also when a panic unwinds past it.
struct Running(Child);

impl Drop for Running {
  fn drop(&mut self) {
    stop(&mut self.0);
  }
}

pub struct Desktop {
  pub backend: Backend,
  /// The Wayland compositor; `None` on X11.
  compositor: Option<Compositor>,
  _server: Running,
  _bus: Running,
  bus_address: String,
  display: String,
  root: tempfile::TempDir,
  maps: Arc<Mutex<Vec<(u32, Instant)>>>,
  wm_requests: Arc<Mutex<Vec<(WmRequest, Instant)>>>,
  /// Keeps the window that advertises `_NET_ACTIVE_WINDOW` alive.
  manager: Option<RustConnection>,
}

impl Desktop {
  /// A desktop for a test that types no keys: Xvfb, or weston.
  pub fn new(backend: Backend) -> Self {
    Self::start(backend, Compositor::Weston, Compositor::Weston.program().as_ref())
  }

  /// A desktop for a test that types keys with `press`: Xvfb, or sway with `wtype`.
  pub fn with_keyboard(backend: Backend) -> Self {
    if backend == Backend::Wayland {
      assert!(
        on_path("wtype"),
        "a Wayland test that types keys needs wtype on PATH (dnf install wtype)"
      );
    }
    Self::start(backend, Compositor::Sway, Compositor::Sway.program().as_ref())
  }

  /// A Wayland desktop on another build of `compositor`, for tests of the desktop itself.
  pub fn wayland_on(compositor: Compositor, program: &Path) -> Self {
    Self::start(Backend::Wayland, compositor, program.as_os_str())
  }

  fn start(backend: Backend, compositor: Compositor, program: &OsStr) -> Self {
    let root = tempfile::tempdir().unwrap();
    for dir in ["home", "run", "config", "data", "cache"] {
      std::fs::create_dir(root.path().join(dir)).unwrap();
    }
    std::fs::set_permissions(root.path().join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (bus, bus_address) = start_bus(root.path());
    let (maps, wm_requests) = (Arc::default(), Arc::default());
    let (server, display) = match backend {
      Backend::X11 => start_xvfb(),
      Backend::Wayland => start_compositor(compositor, program, root.path()),
    };
    if super::process::wrapped() {
      share_display(&bus_address, backend, &display);
    }
    let desktop = Self {
      backend,
      compositor: (backend == Backend::Wayland).then_some(compositor),
      _server: server,
      _bus: bus,
      bus_address,
      display,
      root,
      maps,
      wm_requests,
      manager: None,
    };
    if backend == Backend::X11 {
      desktop.watch_maps();
    }
    desktop
  }

  pub fn display(&self) -> &str {
    &self.display
  }

  pub fn home(&self) -> PathBuf {
    self.root.path().join("home")
  }

  /// A scratch directory inside the desktop's home.
  pub fn dir(&self, name: &str) -> PathBuf {
    let dir = self.home().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
  }

  pub fn config_dir(&self) -> PathBuf {
    self.root.path().join("config")
  }

  pub fn data_home(&self) -> PathBuf {
    self.root.path().join("data")
  }

  /// A clean environment: only this desktop's display, bus and directories.
  pub fn apply(&self, command: &mut Command) {
    command
      .env_clear()
      .env("PATH", std::env::var_os("PATH").unwrap_or_default())
      .envs(self.variables());
  }

  /// The variables that put a program on this desktop, `PATH` aside.
  pub fn variables(&self) -> Vec<(&'static str, OsString)> {
    let root = self.root.path();
    let mut variables = vec![
      ("LANG", OsString::from("C.UTF-8")),
      ("HOME", root.join("home").into()),
      ("XDG_RUNTIME_DIR", root.join("run").into()),
      ("XDG_CONFIG_HOME", root.join("config").into()),
      ("XDG_DATA_HOME", root.join("data").into()),
      ("XDG_CACHE_HOME", root.join("cache").into()),
      ("DBUS_SESSION_BUS_ADDRESS", self.bus_address.clone().into()),
    ];
    match self.backend {
      Backend::X11 => variables.extend([("DISPLAY", self.display.clone().into()), ("GDK_BACKEND", "x11".into())]),
      Backend::Wayland => variables.extend([
        ("WAYLAND_DISPLAY", self.display.clone().into()),
        ("GDK_BACKEND", "wayland".into()),
        ("WAYLAND_DEBUG", "client".into()),
      ]),
    }
    variables
  }

  /// The X11 top-level windows mapped so far, with the time of their first map.
  pub fn x11_maps(&self) -> Vec<(u32, Instant)> {
    self.maps.lock().unwrap().clone()
  }

  /// When the window manager was sent `kind` so far.
  pub fn wm_requests(&self, kind: WmRequest) -> Vec<Instant> {
    let requests = self.wm_requests.lock().unwrap();
    requests
      .iter()
      .filter(|(sent, _)| *sent == kind)
      .map(|(_, at)| *at)
      .collect()
  }

  /// Advertises `_NET_ACTIVE_WINDOW` as a window manager does, so GTK raises a shown window with a request the
  /// desktop records instead of focusing it directly. Call it before the helper starts.
  pub fn advertise_activation(&mut self) {
    let (conn, root) = self.connect();
    let check = conn.generate_id().unwrap();
    conn
      .create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        check,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new(),
      )
      .unwrap();
    let supporting = atom(&conn, "_NET_SUPPORTING_WM_CHECK");
    for window in [root, check] {
      conn
        .change_property32(PropMode::REPLACE, window, supporting, AtomEnum::WINDOW, &[check])
        .unwrap();
    }
    let supported = atom(&conn, "_NET_SUPPORTED");
    let active = atom(&conn, "_NET_ACTIVE_WINDOW");
    conn
      .change_property32(PropMode::REPLACE, root, supported, AtomEnum::ATOM, &[active])
      .unwrap();
    conn.get_input_focus().unwrap().reply().unwrap();
    self.manager = Some(conn);
  }

  /// Types the keys into the mapped window, one after another.
  pub fn press(&self, keys: &[Key]) {
    match self.compositor {
      None => self.press_x11(keys),
      Some(Compositor::Sway) => self.press_wayland(keys),
      Some(Compositor::Weston) => {
        panic!("weston takes no keys: start a desktop that types with Desktop::with_keyboard")
      }
    }
  }

  /// The compositor focuses a new window; the virtual keyboard waits until the window has bound it.
  fn press_wayland(&self, keys: &[Key]) {
    let mut wtype = Command::new("wtype");
    wtype
      .env_clear()
      .env("PATH", std::env::var_os("PATH").unwrap_or_default())
      .env("XDG_RUNTIME_DIR", self.root.path().join("run"))
      .env("WAYLAND_DISPLAY", &self.display)
      .args(["-s", "500"]);
    for key in keys {
      wtype.args(["-k", key.name(), "-s", "260"]);
    }
    let typed = wtype.status().unwrap();
    assert!(typed.success(), "wtype failed: {typed}");
  }

  fn press_x11(&self, keys: &[Key]) {
    let (conn, root) = self.connect();
    let window = self.x11_maps().last().expect("no window is mapped").0;
    conn
      .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
      .unwrap();
    conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    for key in keys {
      let code = keycode(&conn, key.keysym());
      for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
        conn
          .xtest_fake_input(kind, code, x11rb::CURRENT_TIME, root, 0, 0, 0)
          .unwrap();
        conn.flush().unwrap();
        std::thread::sleep(Duration::from_millis(60));
      }
      std::thread::sleep(Duration::from_millis(200));
    }
    conn.get_input_focus().unwrap().reply().unwrap();
  }

  fn connect(&self) -> (RustConnection, u32) {
    let (conn, screen) = x11rb::connect(Some(&self.display)).unwrap();
    let root = conn.setup().roots[screen].root;
    (conn, root)
  }

  /// Records every map of a top-level window from now on, however briefly it stays, and every window manager request.
  fn watch_maps(&self) {
    let (conn, root) = self.connect();
    let events = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    conn.change_window_attributes(root, &events).unwrap().check().unwrap();
    let active = atom(&conn, "_NET_ACTIVE_WINDOW");
    let state = atom(&conn, "_NET_WM_STATE");
    let fullscreen = atom(&conn, "_NET_WM_STATE_FULLSCREEN");
    let (maps, requests) = (Arc::clone(&self.maps), Arc::clone(&self.wm_requests));
    std::thread::spawn(move || {
      while let Ok(event) = conn.wait_for_event() {
        let request = match event {
          Event::MapNotify(map) if !map.override_redirect => {
            maps.lock().unwrap().push((map.window, Instant::now()));
            continue;
          }
          Event::ClientMessage(message) if message.type_ == active => WmRequest::Activate,
          Event::ClientMessage(message) if message.type_ == state => match message.data.as_data32() {
            [1, first, second, ..] if first == fullscreen || second == fullscreen => WmRequest::Fullscreen,
            _ => continue,
          },
          _ => continue,
        };
        requests.lock().unwrap().push((request, Instant::now()));
      }
    });
  }
}

impl Drop for Desktop {
  /// The fields go after this, in their order: the display server and the bus stop before `root` is removed.
  fn drop(&mut self) {
    self.manager = None;
  }
}

/// Stops `child` with SIGTERM, so an X server removes its lock and socket, and with SIGKILL when it does not end.
fn stop(child: &mut Child) {
  let _ = Command::new("kill")
    .args(["-TERM", &child.id().to_string()])
    .stderr(Stdio::null())
    .status();
  let deadline = Instant::now() + Duration::from_secs(3);
  while Instant::now() < deadline {
    if !matches!(child.try_wait(), Ok(None)) {
      return;
    }
    std::thread::sleep(Duration::from_millis(20));
  }
  let _ = child.kill();
  let _ = child.wait();
}

fn atom(conn: &RustConnection, name: &str) -> u32 {
  conn.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom
}

fn keycode(conn: &RustConnection, keysym: u32) -> u8 {
  let setup = conn.setup();
  let (first, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
  let mapping = conn.get_keyboard_mapping(first, count).unwrap().reply().unwrap();
  let per = usize::from(mapping.keysyms_per_keycode);
  let index = mapping
    .keysyms
    .chunks(per)
    .position(|syms| syms.first() == Some(&keysym))
    .unwrap_or_else(|| panic!("no keycode for keysym {keysym:#x}"));
  first + u8::try_from(index).unwrap()
}

fn start_xvfb() -> (Running, String) {
  let base = 300 + std::process::id() % 300;
  for number in base..base + 100 {
    if display_taken(number) {
      continue;
    }
    let display = format!(":{number}");
    let mut xvfb = Running(
      Command::new("Xvfb")
        .args([&display, "-screen", "0", "1280x1024x24", "-nolisten", "tcp", "-noreset"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|err| panic!("the helper tests need Xvfb on PATH: {err}")),
    );
    let lock = format!("/tmp/.X{number}-lock");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
      if xvfb.0.try_wait().unwrap().is_some() {
        break;
      }
      let ours = std::fs::read_to_string(&lock).is_ok_and(|pid| pid.trim() == xvfb.0.id().to_string());
      if ours && x11rb::connect(Some(&display)).is_ok() {
        return (xvfb, display);
      }
      std::thread::sleep(Duration::from_millis(50));
    }
  }
  panic!("no free X display for Xvfb");
}

/// Whether a running X server holds display `number`. Xvfb takes over a lock whose server is gone by itself.
fn display_taken(number: u32) -> bool {
  match std::fs::read_to_string(format!("/tmp/.X{number}-lock")) {
    Ok(pid) => pid
      .trim()
      .parse::<u32>()
      .map_or(true, |pid| Path::new(&format!("/proc/{pid}")).exists()),
    Err(_) => Path::new(&format!("/tmp/.X11-unix/X{number}")).exists(),
  }
}

/// A headless compositor without input devices: weston, or sway, whose only keyboard is the one `wtype` adds.
fn start_compositor(compositor: Compositor, program: &OsStr, root: &Path) -> (Running, String) {
  let runtime = root.join("run");
  let mut command = Command::new(program);
  command
    .env_clear()
    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
    .env("HOME", root.join("home"))
    .env("XDG_RUNTIME_DIR", &runtime)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
  match compositor {
    Compositor::Weston => command.args([
      "--backend=headless",
      "--renderer=pixman",
      "--no-config",
      "--idle-time=0",
      "--width=1280",
      "--height=1024",
    ]),
    Compositor::Sway => {
      let config = root.join("sway.conf");
      std::fs::write(&config, "xwayland disable\nswaybg_command -\n").unwrap();
      command
        .arg("--config")
        .arg(&config)
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
    }
  };
  let name = compositor.program();
  let mut running = Running(
    command
      .spawn()
      .unwrap_or_else(|err| panic!("the Wayland group of the helper tests needs {name} on PATH: {err}")),
  );
  let deadline = Instant::now() + Duration::from_secs(10);
  loop {
    if let Some(socket) = wayland_socket(&runtime) {
      return (running, socket);
    }
    if let Some(status) = running.0.try_wait().unwrap() {
      panic!("{name} ended before it created its socket: {status}");
    }
    assert!(Instant::now() < deadline, "{name} did not create its socket");
    std::thread::sleep(Duration::from_millis(50));
  }
}

fn wayland_socket(runtime: &Path) -> Option<String> {
  std::fs::read_dir(runtime)
    .ok()?
    .flatten()
    .filter_map(|entry| entry.file_name().into_string().ok())
    .find(|name| name.starts_with("wayland-") && !name.ends_with(".lock"))
}

fn start_bus(root: &Path) -> (Running, String) {
  let dir = root.join("bus");
  std::fs::create_dir(&dir).unwrap();
  let config = dir.join("bus.conf");
  // A helper started through another command, such as `flatpak run`, may need the machine's session services. They
  // start with the bus's environment, which holds no display but this desktop's (`share_display`).
  let services = if super::process::wrapped() {
    "<standard_session_servicedirs/>"
  } else {
    ""
  };
  let config_text = BUS_CONFIG
    .replace("@DIR@", &dir.display().to_string())
    .replace("@SERVICES@", services);
  std::fs::write(&config, config_text).unwrap();
  let mut bus = Running(
    Command::new("dbus-daemon")
      .arg(format!("--config-file={}", config.display()))
      .args(["--nofork", "--print-address=1"])
      .env_clear()
      .env("PATH", std::env::var_os("PATH").unwrap_or_default())
      .env("HOME", root.join("home"))
      .env("XDG_RUNTIME_DIR", root.join("run"))
      .stdout(Stdio::piped())
      .spawn()
      .unwrap_or_else(|err| panic!("the helper tests need dbus-daemon on PATH: {err}")),
  );
  let mut address = String::new();
  std::io::BufRead::read_line(&mut std::io::BufReader::new(bus.0.stdout.take().unwrap()), &mut address).unwrap();
  assert!(!address.trim().is_empty(), "dbus-daemon printed no address");
  (bus, address.trim().to_owned())
}

/// Gives the services the bus starts this desktop's display. The Flatpak portal starts a sub-sandbox's `flatpak run` in
/// its own environment, so its display flag shares only the display the portal knows.
fn share_display(bus_address: &str, backend: Backend, display: &str) {
  let name = match backend {
    Backend::X11 => "DISPLAY",
    Backend::Wayland => "WAYLAND_DISPLAY",
  };
  let status = Command::new("dbus-update-activation-environment")
    .arg(format!("{name}={display}"))
    .env_clear()
    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
    .env("DBUS_SESSION_BUS_ADDRESS", bus_address)
    .status()
    .unwrap_or_else(|err| panic!("a wrapped helper needs dbus-update-activation-environment on PATH: {err}"));
  assert!(
    status.success(),
    "dbus-update-activation-environment {name}={display}: {status}"
  );
}

fn on_path(program: &str) -> bool {
  std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// The pids of running processes that have `argument` on their command line.
fn processes_with(argument: &str) -> Vec<u32> {
  std::fs::read_dir("/proc")
    .unwrap()
    .flatten()
    .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
    .filter(|pid| {
      std::fs::read(format!("/proc/{pid}/cmdline"))
        .is_ok_and(|cmdline| cmdline.split(|byte| *byte == 0).any(|arg| arg == argument.as_bytes()))
    })
    .collect()
}

#[test]
fn a_desktop_that_fails_to_start_stops_what_it_started() {
  for compositor in [Compositor::Weston, Compositor::Sway] {
    let scripts = tempfile::tempdir().unwrap();
    let marker = scripts.path().join("runtime");
    let program = scripts.path().join(compositor.program());
    std::fs::write(
      &program,
      format!(
        "#!/bin/sh\nprintf %s \"$XDG_RUNTIME_DIR\" > '{}'\nexit 1\n",
        marker.display()
      ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = Instant::now();
    let failed = std::panic::catch_unwind(|| Desktop::wayland_on(compositor, &program));
    let took = started.elapsed();
    assert!(
      failed.is_err(),
      "a desktop started on a {compositor:?} that exits at once"
    );
    let runtime = std::fs::read_to_string(&marker).unwrap();
    let config = Path::new(&runtime).with_file_name("bus").join("bus.conf");
    let left = processes_with(&format!("--config-file={}", config.display()));
    for pid in &left {
      let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
    }
    assert!(
      left.is_empty(),
      "the session bus {left:?} outlived the desktop that failed to start on {compositor:?}"
    );
    assert!(
      took < Duration::from_secs(5),
      "a {compositor:?} that had exited was waited on for {took:?}"
    );
  }
}
