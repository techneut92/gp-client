//! Shared by the session tests: each test runs in a process of its own under `dbus-run-session`, on a
//! private bus and a fresh home, against gp-mock-service and gp-fake-sso. The test re-runs its own binary
//! for that, so core's process-wide runtime and files start clean. Browser sign-in registers its link
//! handler with the real xdg-mime, against that home and empty system directories. Every `tracing` event
//! of that process is captured at TRACE, and no test passes with a canary in it or in the process's stdout
//! and stderr, where a desktop session's journal would take them (R3). On Windows the process gets a pipe of
//! its own in place of the bus, and core a folder of its own in place of the home.
#![allow(dead_code, reason = "each test binary uses a part of the harness")]

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use gp_client_core::identity::{AuthMethod, Identity};
use gp_client_core::protocol::Secret;
use gp_client_core::session::snapshot::{ConnSnapshot, CoreEvent, Phase};
use gp_client_core::session::{ChallengeAnswer, Notice};
use gp_client_core::sso::SsoStrings;
use gp_client_core::system::BackendGate;
use gp_client_core::system::test_support::{self, TestAdapters};
use gp_client_core::vault::format;
#[cfg(unix)]
use gp_client_core::{APP_ID, Core};
use gp_client_core::{CoreHandle, CoreOptions, Zeroizing};
use gp_mock_service::fake_sso::{self, SsoRecord};
use gp_mock_service::{Event, Mock, Record, Scenario};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

pub const ROLE_ENV: &str = "GP_CORE_TEST_ROLE";
const DIR_ENV: &str = "GP_CORE_TEST_DIR";
/// The name of the pipe of the test's backend.
#[cfg(windows)]
const PIPE_ENV: &str = "GP_CORE_TEST_PIPE";
/// A sign-in link starts the test `started_by_a_link` of the program that registered it.
#[cfg(windows)]
pub const LINK_ARGUMENTS: &str = r#"--exact started_by_a_link --nocapture "%1""#;
/// How long one wait for core or the mock may take.
pub const WAIT: Duration = Duration::from_secs(20);
const RUN_LIMIT: Duration = Duration::from_secs(240);
/// How long the vault may take, whose key derivation is slow by design, with as many tests beside this one as
/// the machine has threads.
pub const VAULT_WAIT: Duration = Duration::from_secs(120);

pub const PORTAL: &str = "vpn.example.com";
pub const NAME: &str = "work";
/// The master PIN of the vault of a [`Session`].
const VAULT_PIN: &str = "000000";
/// The key file of scenario 5, and its bytes as they travel in a request.
pub const KEY_FILE: &str = "cookie-KEYFILE";
pub const KEY_FILE_B64: &str = "Y29va2llLUtFWUZJTEU=";
/// The login of the proxy in `proxy.jsonl`.
pub const PROXY_USER: &str = "proxy-user-2718";
pub const PROXY_PASSWORD: &str = "proxy-pw-1618";
pub const CANARIES: [&str; 11] = [
  "S3cr3t-PIN-4711",
  "hunter2-pw",
  "mfa-424242",
  "cookie-ABCDEF",
  "cookie-PRELOGON",
  "saml-request-SENTINEL",
  "gateway-pw-3141",
  PROXY_USER,
  PROXY_PASSWORD,
  KEY_FILE,
  KEY_FILE_B64,
];
#[cfg(unix)]
const BACKEND: &str = "io.github.techneut92.GPService";

#[cfg(unix)]
const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <servicedir>@DIR@/services</servicedir>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

/// The app's desktop file for xdg-mime, without the `MimeType` that would make it the handler unasked.
#[cfg(unix)]
const DESKTOP_ENTRY: &str = "[Desktop Entry]\nType=Application\nName=GP Client\nExec=gp-client %u\n";
/// The `gp-client` the desktop files start: xdg-mime reports a handler only when its `Exec` resolves.
#[cfg(unix)]
const APP_STUB: &str = "#!/bin/sh\nexit 0\n";
/// What could make xdg-mime take the desktop's own tools instead of its generic `mimeapps.list` path.
#[cfg(unix)]
const DESKTOP_VARS: [&str; 8] = [
  "DESKTOP_SESSION",
  "KDE_FULL_SESSION",
  "KDE_SESSION_VERSION",
  "GNOME_DESKTOP_SESSION_ID",
  "MATE_DESKTOP_SESSION_ID",
  "LXQT_SESSION_CONFIG",
  "DESKTOP",
  "XDG_MENU_PREFIX",
];

pub fn scenario_path(file: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../gp-mock-service/scenarios")
    .join(file)
}

pub fn role() -> Option<String> {
  std::env::var(ROLE_ENV).ok()
}

/// The test's own directory, inside the child.
pub fn dir() -> PathBuf {
  PathBuf::from(std::env::var(DIR_ENV).expect("not in a session test child"))
}

/// `$XDG_CONFIG_HOME` of the child.
#[cfg(unix)]
pub fn config_home() -> PathBuf {
  dir().join("home/.config")
}

/// `$XDG_DATA_HOME/applications` of the child, where the app's desktop file is installed.
#[cfg(unix)]
pub fn applications() -> PathBuf {
  dir().join("home/.local/share/applications")
}

/// The vault of the child.
fn vault_file() -> PathBuf {
  #[cfg(unix)]
  let config = config_home();
  #[cfg(windows)]
  let config = dir();
  config.join("gp-client/identities.enc")
}

#[cfg(unix)]
pub fn desktop_id() -> String {
  format!("{APP_ID}.desktop")
}

#[cfg(unix)]
fn on_path(program: &str) -> bool {
  std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

pub fn sso_record() -> PathBuf {
  dir().join("sso-record.jsonl")
}

pub fn sso_starts() -> Vec<SsoRecord> {
  fake_sso::read_records(sso_record())
    .unwrap()
    .into_iter()
    .filter(|r| matches!(r, SsoRecord::Start { .. }))
    .collect()
}

/// `gp-fake-sso` in the profile directory above this test binary, as `deps/` or `build/` layouts place it.
fn fake_helper() -> PathBuf {
  let exe = std::env::current_exe().unwrap();
  exe
    .ancestors()
    .skip(1)
    .map(|dir| dir.join(format!("gp-fake-sso{}", std::env::consts::EXE_SUFFIX)))
    .find(|helper| helper.is_file())
    .unwrap_or_else(|| {
      panic!(
        "no gp-fake-sso above {}: build it with the tests, `scripts/cargo-serial test -p gp-mock-service -p gp-client-core`",
        exe.display()
      )
    })
}

/// `gp-mock-service`, the backend a D-Bus activation starts, found as [`fake_helper`].
#[cfg(unix)]
fn mock_binary() -> PathBuf {
  let exe = std::env::current_exe().unwrap();
  exe
    .ancestors()
    .skip(1)
    .map(|dir| dir.join("gp-mock-service"))
    .find(|mock| mock.is_file())
    .unwrap_or_else(|| panic!("no gp-mock-service above {}", exe.display()))
}

static LOG: Mutex<Vec<u8>> = Mutex::new(Vec::new());

struct Capture;

impl Write for Capture {
  fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
    LOG
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .extend_from_slice(buf);
    Ok(buf.len())
  }

  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }
}

/// Everything this process logged so far.
pub fn log() -> String {
  String::from_utf8_lossy(&LOG.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
}

pub fn assert_clean(what: &str, text: &str) {
  for canary in CANARIES {
    if let Some(at) = text.find(canary) {
      let start = text[..at].char_indices().rev().nth(80).map_or(0, |(i, _)| i);
      let end = (at + canary.len() + 80).min(text.len());
      let end = (end..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
      panic!("{what} holds {canary}: ...{}...", &text[start..end]);
    }
  }
}

/// How a test's process starts.
#[derive(Default)]
pub struct Setup<'a> {
  /// A gp-fake-sso script in `scenarios/sso`.
  pub sso: Option<&'a str>,
  /// A gp-fake-sso script of the test's own.
  pub sso_script: Option<&'a str>,
  /// A network namespace of its own with only loopback: the single-instance socket is abstract, so it
  /// is per namespace and never meets the desktop's GP Client.
  pub private_net: bool,
}

/// Runs `body` for the test `name` in its own process on a private bus; `sso` names the gp-fake-sso
/// script in `scenarios/sso`.
pub fn isolated<F, Fut>(name: &str, sso: Option<&str>, body: F)
where
  F: FnOnce() -> Fut,
  Fut: std::future::Future<Output = ()>,
{
  isolated_with(
    name,
    Setup {
      sso,
      ..Setup::default()
    },
    body,
  );
}

pub fn isolated_with<F, Fut>(name: &str, setup: Setup<'_>, body: F)
where
  F: FnOnce() -> Fut,
  Fut: std::future::Future<Output = ()>,
{
  if role().is_some() {
    #[cfg(windows)]
    end_with_the_parent();
    tracing_subscriber::fmt()
      .with_max_level(tracing::Level::TRACE)
      .with_ansi(false)
      .with_writer(|| Capture)
      .init();
    tokio::runtime::Builder::new_multi_thread()
      .worker_threads(2)
      .enable_all()
      .build()
      .unwrap()
      .block_on(body());
    assert_clean("the log", &log());
    return;
  }
  let tmp = tempfile::tempdir().unwrap();
  let root = tmp.path();
  let mut command = own_process(root, setup.private_net);
  command
    .args(["--exact", name, "--nocapture", "--test-threads=1", "--include-ignored"])
    .env(ROLE_ENV, "child")
    .env(DIR_ENV, root)
    .env(fake_sso::RECORD_ENV, root.join("sso-record.jsonl"))
    .env_remove("RUST_LOG")
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
  if let Some(script) = setup.sso {
    command.env(fake_sso::SCRIPT_ENV, scenario_path(&format!("sso/{script}")));
  }
  if let Some(script) = setup.sso_script {
    let path = root.join("sso-script.jsonl");
    std::fs::write(&path, script).unwrap();
    command.env(fake_sso::SCRIPT_ENV, path);
  }
  let child = command
    .spawn()
    .unwrap_or_else(|e| panic!("the session tests need dbus-run-session (the dbus-daemon package): {e}"));
  let (ok, output) = supervise(child, RUN_LIMIT);
  #[cfg(windows)]
  remove_links(&command);
  print!("{output}");
  assert!(ok, "the test process failed");
  assert!(
    output.contains("test result: ok. 1 passed"),
    "the test process did not run {name}"
  );
  assert_clean("the test process's output", &output);
}

/// This binary again, with a backend's pipe of its own. It ends when `stdin` does, and so with this process.
#[cfg(windows)]
fn own_process(_root: &Path, _private_net: bool) -> Command {
  let mut command = Command::new(std::env::current_exe().unwrap());
  command
    .env(PIPE_ENV, format!("gp-client-test.{}", uuid::Uuid::new_v4()))
    .stdin(Stdio::piped());
  command
}

/// Removes the sign-in links of a test, whatever became of its process, and what Windows notes of links that it opened.
#[cfg(windows)]
fn remove_links(command: &Command) {
  let scheme = command
    .get_envs()
    .find_map(|(name, value)| value.filter(|_| name == PIPE_ENV));
  let scheme = scheme.and_then(|scheme| scheme.to_str()).expect("the name of the pipe");
  let _ = windows_registry::CURRENT_USER.remove_tree(format!(r"Software\Classes\{scheme}"));
  let notes = r"Software\Microsoft\Windows\CurrentVersion\ApplicationAssociationToasts";
  if let Ok(notes) = windows_registry::CURRENT_USER.options().write().open(notes) {
    let _ = notes.remove_value(format!("{scheme}_{scheme}"));
  }
}

/// Windows ends no process with the one that started it.
#[cfg(windows)]
fn end_with_the_parent() {
  std::thread::spawn(|| {
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    std::process::exit(1);
  });
}

/// This binary again, on a private bus and with a fresh home below `root`.
#[cfg(unix)]
fn own_process(root: &Path, private_net: bool) -> Command {
  assert!(
    on_path("xdg-mime"),
    "the session tests need xdg-mime (the xdg-utils package)"
  );
  let home = root.join("home");
  let bin = root.join("bin");
  let (system_config, system_data) = (root.join("system/config"), root.join("system/data"));
  for d in [
    &home,
    &bin,
    &root.join("services"),
    &home.join(".config"),
    &home.join(".local/share/applications"),
    &home.join(".cache"),
    &system_config,
    &system_data,
  ] {
    std::fs::create_dir_all(d).unwrap();
  }
  let config = root.join("bus.conf");
  std::fs::write(&config, BUS_CONFIG.replace("@DIR@", &root.display().to_string())).unwrap();
  std::fs::write(home.join(".local/share/applications").join(desktop_id()), DESKTOP_ENTRY).unwrap();
  let app = bin.join("gp-client");
  std::fs::write(&app, APP_STUB).unwrap();
  std::fs::set_permissions(&app, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
  let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
  let mut command = if private_net {
    let mut command = Command::new("unshare");
    command.args([
      "-rn",
      "sh",
      "-c",
      r#"ip link set lo up && exec "$@""#,
      "sh",
      "dbus-run-session",
    ]);
    command
  } else {
    Command::new("dbus-run-session")
  };
  command
    .arg(format!("--config-file={}", config.display()))
    .arg("--")
    .arg(std::env::current_exe().unwrap())
    .env("HOME", &home)
    .env("XDG_CONFIG_HOME", home.join(".config"))
    .env("XDG_DATA_HOME", home.join(".local/share"))
    .env("XDG_CACHE_HOME", home.join(".cache"))
    .env("XDG_STATE_HOME", home.join(".local/state"))
    .env("XDG_CONFIG_DIRS", &system_config)
    .env("XDG_DATA_DIRS", &system_data)
    .env("XDG_CURRENT_DESKTOP", "GP-TEST")
    .env("PATH", path)
    .env_remove("WAYLAND_DISPLAY")
    .env_remove("DISPLAY")
    .env_remove("DBUS_SESSION_BUS_ADDRESS")
    .stdin(Stdio::null())
    .process_group(0);
  for var in DESKTOP_VARS {
    command.env_remove(var);
  }
  command
}

/// Waits for the child with a deadline, then kills its whole group; returns its success and output.
fn supervise(mut child: Child, limit: Duration) -> (bool, String) {
  let read = |pipe: Option<Box<dyn Read + Send>>| {
    std::thread::spawn(move || {
      let mut text = String::new();
      if let Some(mut pipe) = pipe {
        let _ = pipe.read_to_string(&mut text);
      }
      text
    })
  };
  let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
  let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
  let deadline = Instant::now() + limit;
  let status = loop {
    if let Some(status) = child.try_wait().unwrap() {
      break Some(status);
    }
    if Instant::now() > deadline {
      break None;
    }
    std::thread::sleep(Duration::from_millis(50));
  };
  kill(&mut child);
  let status = status.or_else(|| child.wait().ok());
  let output = format!(
    "{}{}",
    stdout.join().unwrap_or_default(),
    stderr.join().unwrap_or_default()
  );
  match status {
    Some(status) => (status.success(), output),
    None => (false, format!("{output}\ntimed out after {limit:?}")),
  }
}

/// Kills a process that [`own_process`] or a test started in a group of its own, with that group. On Windows
/// what it started ends by itself, at the end of its stdin.
pub fn kill(child: &mut Child) {
  #[cfg(unix)]
  let _ = Command::new("kill")
    .args(["-KILL", "--", &format!("-{}", child.id())])
    .stderr(Stdio::null())
    .status();
  #[cfg(windows)]
  let _ = child.kill();
}

pub fn strings() -> SsoStrings {
  let text = |s: &str| s.to_owned();
  SsoStrings {
    window_title: text("Sign in"),
    address_loading: text("Loading"),
    status_loading: text("Loading"),
    status_restarting: text("Restarting"),
    status_failed: text("Failed"),
    status_rejected: text("Rejected"),
    status_tls_handshake: text("TLS"),
    status_tls_identity: text("TLS identity"),
    status_cert_bypassed: text("Bypassed"),
    tls_reason_expired: text("Expired"),
    tls_reason_not_yet_valid: text("Not yet valid"),
    tls_reason_untrusted: text("Untrusted"),
    tls_reason_hostname: text("Hostname"),
    tls_reason_invalid: text("Invalid"),
    tls_reason_handshake: text("Handshake"),
    try_again: text("Try again"),
    cancel: text("Cancel"),
  }
}

/// The identity every scenario signs in with.
pub fn identity(method: AuthMethod) -> Identity {
  let mut identity = Identity {
    name: NAME.into(),
    portal: PORTAL.into(),
    username: "alice".into(),
    password: Secret::new("hunter2-pw"),
    ..Identity::default()
  };
  identity.set_auth_method(method);
  identity
}

/// One child's core and mock, and everything core published.
pub struct Session {
  /// `None` when the mock runs in another process, or not at all.
  mock: Option<Mock>,
  pub core: CoreHandle,
  pub conn: watch::Receiver<ConnSnapshot>,
  pub seen: Arc<Mutex<Vec<ConnSnapshot>>>,
  pub notices: Arc<Mutex<Vec<Notice>>>,
  /// Core events the notice reader missed; [`Session::notices`] refuses to answer then.
  missed: Arc<AtomicU64>,
  pub events: broadcast::Receiver<CoreEvent>,
}

fn owned(vars: &[(&str, String)]) -> Vec<(String, String)> {
  vars.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

pub async fn start_mock(file: &str, vars: &[(&str, String)]) -> Mock {
  let text = std::fs::read_to_string(scenario_path(file)).unwrap();
  // The scenarios name a smart card as the app on Linux does.
  #[cfg(windows)]
  let text = text.replace(r#""kind":"pkcs11","uri":"#, r#""kind":"smartCard","container":"#);
  serve(Scenario::parse(&text, &owned(vars)).unwrap()).await
}

/// Lets `identity` name the certificate of a smart card that is there, and returns how a request names it.
pub fn use_card(identity: &mut Identity) -> String {
  identity.cert_id = "01".into();
  #[cfg(unix)]
  {
    identity.cert_manufacturer = "piv_II".into();
  }
  #[cfg(windows)]
  cards().insert(&certificate("Alice", 2024), "01");
  identity.cert_uri().unwrap()
}

/// One that signed itself, in DER, valid from the start of `year`.
#[cfg(windows)]
pub fn certificate(name: &str, year: i32) -> Vec<u8> {
  let mut params = rcgen::CertificateParams::default();
  params.distinguished_name = rcgen::DistinguishedName::new();
  params.distinguished_name.push(rcgen::DnType::CommonName, name);
  params.not_before = rcgen::date_time_ymd(year, 1, 1);
  params.not_after = rcgen::date_time_ymd(2090, 1, 1);
  let key = rcgen::KeyPair::generate().unwrap();
  params.self_signed(&key).unwrap().der().to_vec()
}

async fn serve(scenario: Scenario) -> Mock {
  #[cfg(unix)]
  let bus = gp_mock_service::Bus::Session;
  #[cfg(windows)]
  let bus = gp_mock_service::Bus::Pipe(pipe_name());
  Mock::start(scenario, bus, None).await.unwrap()
}

/// The pipe of the test's backend, inside the child, which is the scheme of its sign-in links too.
#[cfg(windows)]
pub fn pipe_name() -> String {
  std::env::var(PIPE_ENV).expect("not in a session test child")
}

/// What Windows lists in this process, for a test to fill. No test reads the certificates of the user.
#[cfg(windows)]
pub fn cards() -> test_support::TestCards {
  static CARDS: std::sync::LazyLock<test_support::TestCards> = std::sync::LazyLock::new(Default::default);
  CARDS.clone()
}

/// The network adapters of others in this process. Core looks at them when a test asked for them before it started.
pub fn other_adapters() -> TestAdapters {
  OTHER_ADAPTERS.get_or_init(TestAdapters::default).clone()
}

static OTHER_ADAPTERS: OnceLock<TestAdapters> = OnceLock::new();

pub fn start_core(helper: PathBuf) -> CoreHandle {
  let adapters = OTHER_ADAPTERS.get().cloned();
  #[cfg(unix)]
  let core = {
    let bus = gp_client_core::Bus::Session;
    let options = CoreOptions { bus, helper };
    match adapters {
      Some(adapters) => test_support::start_with_adapters(&config_home(), options, adapters),
      None => Core::start(options),
    }
  };
  // For `real_service.rs`: one that Windows runs under the name of its pipe, or one in a console.
  #[cfg(windows)]
  let (name, trust) = match std::env::var("GP_SERVICE_PIPE") {
    Ok(name) if name.starts_with("io.github.") => (name, gp_client_core::Trust::Service),
    Ok(name) => (name, gp_client_core::Trust::Administrators),
    Err(_) => (pipe_name(), gp_client_core::Trust::SameUser),
  };
  #[cfg(windows)]
  let core = test_support::start_with_links(
    &dir(),
    CoreOptions {
      bus: gp_client_core::Bus::Pipe { name, trust },
      helper,
    },
    &pipe_name(),
    LINK_ARGUMENTS,
    cards(),
    adapters,
  );
  core.unwrap()
}

/// Loads the vault with `engine` chosen for its only identity, as 2.1.0 stored it.
pub async fn store_engine(s: &Session, engine: &str) {
  let path = vault_file();
  let file = std::fs::read(&path).unwrap();
  let salt = format::salt_of(&file).unwrap();
  let key = format::derive_key(VAULT_PIN, &salt);
  let mut stored: Value = serde_json::from_slice(&format::open(&key, &file).unwrap()).unwrap();
  stored[0]["tunnel_engine"] = json!(engine);
  let text = serde_json::to_vec(&stored).unwrap();
  std::fs::write(&path, format::seal(&key, &salt, &text)).unwrap();
  let unlocked = s.core.unlock(Zeroizing::new(VAULT_PIN.into())).await.unwrap();
  assert_eq!(unlocked, Ok(()));
}

impl Session {
  pub async fn start(file: &str, vars: &[(&str, String)]) -> Self {
    let mock = start_mock(file, vars).await;
    Self::with_mock(Some(mock)).await
  }

  /// A scenario of the test's own, in the mock's JSONL.
  pub async fn start_text(text: &str) -> Self {
    let mock = serve(Scenario::parse(text, &[]).unwrap()).await;
    Self::with_mock(Some(mock)).await
  }

  /// [`Session::start_text`] with a core of the test's own, which `start` gets the sign-in helper for.
  #[cfg(windows)]
  pub async fn start_text_on(text: &str, start: impl FnOnce(PathBuf) -> CoreHandle) -> Self {
    let mock = serve(Scenario::parse(text, &[]).unwrap()).await;
    Self::on(start, Some(mock)).await
  }

  /// A backend with a scenario of its own, in the place of the one that was stopped.
  #[cfg(windows)]
  pub async fn start_mock(&mut self, text: &str) {
    self.stop_mock().await;
    self.mock = Some(serve(Scenario::parse(text, &[]).unwrap()).await);
  }

  /// Stops the mock: the backend leaves the bus.
  pub async fn stop_mock(&mut self) {
    if let Some(mock) = self.mock.take() {
      mock.stop().await;
    }
  }

  /// Core alone: the mock runs in the parent process, or there is none.
  pub async fn with_mock_elsewhere() -> Self {
    Self::with_mock(None).await
  }

  pub fn mock(&self) -> &Mock {
    self.mock.as_ref().expect("this session has no mock of its own")
  }

  async fn with_mock(mock: Option<Mock>) -> Self {
    Self::on(start_core, mock).await
  }

  async fn on(start: impl FnOnce(PathBuf) -> CoreHandle, mock: Option<Mock>) -> Self {
    gp_client_core::sso::set_strings("en", strings());
    let core = start(fake_helper());
    let events = core.events();
    let conn = core.conn();
    let seen = Arc::new(Mutex::new(vec![conn.borrow().clone()]));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let missed = Arc::new(AtomicU64::new(0));
    tokio::spawn({
      let mut conn = conn.clone();
      let seen = Arc::clone(&seen);
      async move {
        while conn.changed().await.is_ok() {
          let snapshot = conn.borrow_and_update().clone();
          seen.lock().unwrap_or_else(PoisonError::into_inner).push(snapshot);
        }
      }
    });
    tokio::spawn({
      let mut events = core.events();
      let notices = Arc::clone(&notices);
      let missed_events = Arc::clone(&missed);
      async move {
        loop {
          match events.recv().await {
            Ok(CoreEvent::Notify(notice)) => notices.lock().unwrap_or_else(PoisonError::into_inner).push(notice),
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(missed)) => {
              missed_events.fetch_add(missed, Ordering::SeqCst);
            }
            Err(broadcast::error::RecvError::Closed) => break,
          }
        }
      }
    });
    tokio::time::timeout(VAULT_WAIT, core.create_vault(Zeroizing::new(VAULT_PIN.into()), false))
      .await
      .expect("vault not created in time")
      .unwrap()
      .unwrap();
    Self {
      mock,
      core,
      conn,
      seen,
      notices,
      missed,
      events,
    }
  }

  /// Adds or replaces the identity [`NAME`].
  pub async fn save(&self, identity: Identity) {
    let exists = self.core.identity(&identity.name).await.unwrap().is_ok();
    let previous = exists.then(|| identity.name.clone());
    self.core.save_identity(previous, identity).await.unwrap().unwrap();
  }

  pub async fn stored(&self) -> Identity {
    self.core.identity(NAME).await.unwrap().unwrap()
  }

  /// Waits until the stored identity satisfies `wanted`.
  pub async fn stored_until(&self, what: &str, wanted: impl Fn(&Identity) -> bool) -> Identity {
    let deadline = Instant::now() + WAIT;
    loop {
      let identity = self.stored().await;
      if wanted(&identity) {
        return identity;
      }
      assert!(Instant::now() < deadline, "the stored identity never got {what}");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  pub async fn until(&mut self, what: &str, wanted: impl FnMut(&ConnSnapshot) -> bool) -> ConnSnapshot {
    let found = tokio::time::timeout(WAIT, self.conn.wait_for(wanted))
      .await
      .ok()
      .and_then(Result::ok)
      .map(|snapshot| ConnSnapshot::clone(&snapshot));
    found.unwrap_or_else(|| panic!("no snapshot with {what} in time; last: {:?}", *self.conn.borrow()))
  }

  pub async fn connected(&mut self) -> ConnSnapshot {
    self.until("phase connected", |c| c.phase == Phase::Connected).await
  }

  /// Waits for the attempt to end as `reason` matches.
  pub async fn ended(
    &mut self,
    what: &str,
    reason: impl Fn(&gp_client_core::protocol::DisconnectReason) -> bool,
  ) -> ConnSnapshot {
    self
      .until(what, |c| {
        c.phase == Phase::Idle && c.ended.as_ref().is_some_and(&reason)
      })
      .await
  }

  pub async fn ended_by_user(&mut self) -> ConnSnapshot {
    self
      .ended("ended = user", |r| {
        *r == gp_client_core::protocol::DisconnectReason::User
      })
      .await
  }

  pub async fn connect_and_wait(&mut self) -> ConnSnapshot {
    self.core.connect(NAME);
    self.connected().await
  }

  pub async fn disconnect_and_wait(&mut self) {
    self.core.disconnect();
    self.ended_by_user().await;
  }

  pub fn answer(&self, answer: ChallengeAnswer) {
    self.core.answer(answer);
  }

  pub fn seen(&self) -> Vec<ConnSnapshot> {
    self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
  }

  pub fn notices(&self) -> Vec<Notice> {
    let missed = self.missed.load(Ordering::SeqCst);
    assert_eq!(missed, 0, "the notice reader missed {missed} core events");
    self.notices.lock().unwrap_or_else(PoisonError::into_inner).clone()
  }

  /// Waits until `count` notices match `wanted`, then returns every notice so far. The reader stores
  /// them on a task of its own, so a notice core sent before the snapshot a test waited for can still
  /// be on its way.
  pub async fn notices_until(&self, count: usize, wanted: impl Fn(&Notice) -> bool) -> Vec<Notice> {
    let deadline = Instant::now() + WAIT;
    loop {
      let notices = self.notices();
      if notices.iter().filter(|n| wanted(n)).count() >= count {
        return notices;
      }
      assert!(
        Instant::now() < deadline,
        "not {count} such notices in time; got {notices:?}"
      );
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  pub async fn notice(&self, what: &str, wanted: impl Fn(&Notice) -> bool) -> Notice {
    let deadline = Instant::now() + WAIT;
    loop {
      if let Some(notice) = self.notices().into_iter().find(|n| wanted(n)) {
        return notice;
      }
      assert!(Instant::now() < deadline, "no notice {what}; got {:?}", self.notices());
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  pub async fn open_url(&mut self) -> String {
    loop {
      match tokio::time::timeout(WAIT, self.events.recv()).await {
        Ok(Ok(CoreEvent::OpenUrl(url))) => return url,
        Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
        _ => panic!("no OpenUrl in time"),
      }
    }
  }

  pub async fn call(&self, member: &str) -> Record {
    let wanted = format!("GPService2.{member}");
    self
      .mock()
      .wait_for(
        WAIT,
        |r| matches!(&r.event, Event::Call { member, .. } if *member == wanted),
      )
      .await
      .unwrap_or_else(|| panic!("no {wanted} call in time"))
  }

  /// Waits until `member` was called `count` times.
  pub async fn called(&self, member: &str, count: usize) {
    let deadline = Instant::now() + WAIT;
    while self.calls(member).len() < count {
      assert!(
        Instant::now() < deadline,
        "GPService2.{member} was not called {count} times"
      );
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  pub fn calls(&self, member: &str) -> Vec<Record> {
    let wanted = format!("GPService2.{member}");
    self
      .mock()
      .records()
      .into_iter()
      .filter(|r| matches!(&r.event, Event::Call { member, .. } if *member == wanted))
      .collect()
  }

  /// Every call came from one connection (R25), the scenario ran to its end, and nothing broke it.
  pub async fn finish(self) {
    let finished = self.mock().wait_for(WAIT, |r| r.event == Event::Finished).await;
    let records = self.mock().records();
    let violations: Vec<&Record> = records.iter().filter(|r| r.event.is_violation()).collect();
    assert!(violations.is_empty(), "violations: {violations:#?}");
    assert!(finished.is_some(), "the scenario did not finish: {records:#?}");
    assert_one_sender(&records);
    if let Some(mock) = self.mock {
      mock.stop().await;
    }
  }
}

/// On Windows a connection is one to one backend: it ends with that, and until the versions fit a new one
/// asks again.
#[cfg(windows)]
pub fn assert_one_sender(records: &[Record]) {
  for backend in records.split(|r| matches!(r.event, Event::Ready { .. })) {
    let hello = |r: &&Record| matches!(&r.event, Event::Call { member, .. } if member == "GPService2.Hello");
    let calls: Vec<Record> = backend.iter().filter(|r| !hello(r)).cloned().collect();
    one_sender(&calls);
  }
}

#[cfg(unix)]
pub fn assert_one_sender(records: &[Record]) {
  one_sender(records);
}

fn one_sender(records: &[Record]) {
  let senders: std::collections::BTreeSet<&str> = records
    .iter()
    .filter_map(|r| match &r.event {
      Event::Call {
        sender: Some(sender), ..
      } => Some(sender.as_str()),
      _ => None,
    })
    .collect();
  assert!(senders.len() <= 1, "calls from more than one connection: {senders:?}");
}

pub async fn gate_is(s: &Session, gate: BackendGate) {
  let mut app = s.core.app();
  tokio::time::timeout(WAIT, app.wait_for(|a| a.system.gate == Some(gate)))
    .await
    .unwrap_or_else(|_| {
      panic!(
        "the gate never became {gate:?}: {:?}",
        s.core.app().borrow().system.gate
      )
    })
    .unwrap();
}

pub async fn recheck(s: &Session) -> BackendGate {
  tokio::time::timeout(WAIT, s.core.check_backend())
    .await
    .expect("no re-check answer in time")
    .unwrap()
}

pub fn signal_bodies(records: &[Record]) -> Vec<String> {
  records
    .iter()
    .filter_map(|r| match &r.event {
      Event::Signal { body, .. } => Some(body.clone()),
      _ => None,
    })
    .collect()
}

/// A raw HTTP request to the loopback page; `Err` once it stopped listening.
pub async fn http(url: &str, method: &str) -> std::io::Result<String> {
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  let rest = url.strip_prefix("http://").unwrap();
  let (addr, path) = rest.split_once('/').unwrap();
  let mut stream = tokio::net::TcpStream::connect(addr).await?;
  stream
    .write_all(format!("{method} /{path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
    .await?;
  let mut response = String::new();
  stream.read_to_string(&mut response).await?;
  Ok(response)
}

/// Polls until the loopback server refuses connections.
pub async fn stopped(url: &str) {
  let deadline = Instant::now() + WAIT;
  while http(url, "HEAD").await.is_ok() {
    assert!(Instant::now() < deadline, "the loopback server kept listening");
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

// ---- scenario lines for tests that need their own

/// The session object of a `connected` state: 8 hours, warning 10 minutes before.
pub fn session_info() -> Value {
  json!({"expiresAt": "${now+28800}", "lifetimeWarning": {"priorSecs": 600, "message": ""}, "canExtend": false, "extension": {"kind": "none"}})
}

pub fn connected_state(session: Value, sign_in: &str) -> Value {
  json!({"kind": "connected", "info": {
    "portal": PORTAL, "gateway": {"name": "EU-West", "address": "gw1.example.com"},
    "gateways": [{"name": "EU-West", "address": "gw1.example.com"}], "establishedAt": "${nowMs}",
    "session": session,
    "tunnel": {"interface": "tun0", "ipv4": {"address": "10.8.0.12", "prefixLength": 32}, "gatewayIp": "192.0.2.10",
      "dns": ["10.0.0.53"], "searchDomains": [], "splitDns": [], "includedRoutes": ["10.0.0.0/8"], "excludedRoutes": [],
      "mtu": 1400, "truncated": false},
    "transport": "esp", "skipped": [], "signIn": sign_in
  }})
}

pub fn emit(attempt: u64, state: Value) -> String {
  json!({"emit": {"attempt": attempt, "state": state}, "afterMs": 50}).to_string()
}

pub fn expect(member: &str) -> String {
  json!({"expect": format!("GPService2.{member}")}).to_string()
}

pub fn reply(ok: Value, after_ms: u64) -> String {
  json!({"reply": {"ok": ok}, "afterMs": after_ms}).to_string()
}

pub fn reply_error(error: &str, after_ms: u64) -> String {
  json!({"reply": {"error": error}, "afterMs": after_ms}).to_string()
}

/// The reply to `Probe` with a SAML prompt whose request carries `sentinel`.
pub fn saml_prompt(sentinel: &str) -> String {
  reply(
    json!({"kind": "prompt", "prompt": {"kind": "saml", "samlMethod": "REDIRECT", "supportsBrowser": true,
      "samlRequest": format!("https://idp.example.com/sso?SAMLRequest={sentinel}")}}),
    0,
  )
}

pub fn password_prompt() -> String {
  reply(
    json!({"kind": "prompt", "prompt": {"kind": "password", "usernameLabel": "Username", "passwordLabel": "Password"}}),
    0,
  )
}

/// `Probe` answered with the password prompt, then `ConnectAuth` answered with `attempt` after `after_ms`.
pub fn password_connect(attempt: u64, after_ms: u64) -> String {
  [
    expect("Probe"),
    password_prompt(),
    expect("ConnectAuth"),
    reply(json!(attempt), after_ms),
  ]
  .join("\n")
}

/// `Disconnect` and the backend's way down to `Disconnected { user }`.
pub fn user_disconnect(attempt: u64) -> String {
  [
    expect("Disconnect"),
    emit(attempt, json!({"kind": "disconnecting", "cancelling": false})),
    emit(attempt, json!({"kind": "disconnected", "reason": {"kind": "user"}})),
  ]
  .join("\n")
}

// ---- a D-Bus activatable backend

/// Makes the backend activatable on the test's bus: each start runs gp-mock-service with `scenario` and
/// appends its records to [`activated_records`]. Called again, it changes the scenario of later starts.
#[cfg(unix)]
pub async fn activatable(scenario: &str) {
  activatable_as(scenario, false).await;
}

/// As [`activatable`], but each start is killed as soon as it owns the name, as a backend that crashes
/// during its start; its records up to `ready` are kept, and a call it got may or may not be answered.
#[cfg(unix)]
pub async fn activatable_dying(scenario: &str) {
  activatable_as(scenario, true).await;
}

#[cfg(unix)]
async fn activatable_as(scenario: &str, dying: bool) {
  let root = dir();
  let scenario_file = root.join("activated.jsonl");
  std::fs::write(&scenario_file, scenario).unwrap();
  let (mock, records) = (mock_binary(), root.join("activated-records.jsonl"));
  let run = if dying {
    format!(
      "fifo=\"$(mktemp -u '{root}/ready.XXXXXX')\"\nmkfifo \"$fifo\"\n'{mock}' '{scenario}' > \"$fifo\" &\npid=$!\nwhile IFS= read -r line; do\n  printf '%s\\n' \"$line\" >> '{records}'\n  case \"$line\" in *'\"kind\":\"ready\"'*) break ;; esac\ndone < \"$fifo\"\nexec 2>/dev/null\nkill -KILL \"$pid\"\nrm -f \"$fifo\"\n",
      root = root.display(),
      mock = mock.display(),
      scenario = scenario_file.display(),
      records = records.display()
    )
  } else {
    format!(
      "exec '{}' '{}' >> '{}'\n",
      mock.display(),
      scenario_file.display(),
      records.display()
    )
  };
  let wrapper = root.join("bin/gp-mock-activated");
  std::fs::write(
    &wrapper,
    format!("#!/bin/sh\nexport DBUS_SESSION_BUS_ADDRESS=\"$DBUS_STARTER_ADDRESS\"\n{run}"),
  )
  .unwrap();
  std::fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
  std::fs::write(
    root.join(format!("services/{BACKEND}.service")),
    format!("[D-BUS Service]\nName={BACKEND}\nExec={}\n", wrapper.display()),
  )
  .unwrap();
  let conn = zbus::Connection::session().await.unwrap();
  let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
  dbus.reload_config().await.unwrap();
  let deadline = Instant::now() + WAIT;
  while !dbus
    .list_activatable_names()
    .await
    .unwrap()
    .iter()
    .any(|n| n.as_str() == BACKEND)
  {
    assert!(Instant::now() < deadline, "the backend never became activatable");
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

/// The records of every activated backend, in order; `at_ms` starts again with each.
#[cfg(unix)]
pub fn activated_records() -> Vec<Record> {
  std::fs::read_to_string(dir().join("activated-records.jsonl"))
    .unwrap_or_default()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect()
}

#[cfg(unix)]
pub fn activations() -> usize {
  backend_starts(&activated_records())
}

#[cfg(unix)]
pub fn backend_starts(records: &[Record]) -> usize {
  records
    .iter()
    .filter(|r| matches!(r.event, Event::Ready { .. }))
    .count()
}

#[cfg(unix)]
pub async fn until_activated(what: &str, wanted: impl Fn(&[Record]) -> bool) -> Vec<Record> {
  let deadline = Instant::now() + WAIT;
  loop {
    let records = activated_records();
    if wanted(&records) {
      return records;
    }
    assert!(
      Instant::now() < deadline,
      "the activated backend never showed {what}: {records:#?}"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

/// Starts the activatable backend from a connection of the test's own, as another client would.
#[cfg(unix)]
pub async fn start_backend() {
  let conn = zbus::Connection::session().await.unwrap();
  let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
  dbus
    .start_service_by_name(zbus::names::WellKnownName::try_from(BACKEND).unwrap(), 0)
    .await
    .unwrap();
}

/// Waits `settle`, then as long again, and returns the number of starts, which did not change between.
#[cfg(unix)]
pub async fn activations_settled(settle: Duration) -> usize {
  tokio::time::sleep(settle).await;
  let settled = activations();
  tokio::time::sleep(settle).await;
  assert_eq!(activations(), settled, "the backend was started again without a call");
  settled
}

/// Kills the backend that owns the name, as its idle exit or a crash would end it, and waits until the
/// name is free.
#[cfg(unix)]
pub async fn kill_backend() {
  let conn = zbus::Connection::session().await.unwrap();
  let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
  let name = zbus::names::BusName::try_from(BACKEND).unwrap();
  let pid = dbus.get_connection_unix_process_id(name.clone()).await.unwrap();
  let killed = Command::new("kill").args(["-KILL", &pid.to_string()]).status().unwrap();
  assert!(killed.success());
  let deadline = Instant::now() + WAIT;
  while dbus.name_has_owner(name.clone()).await.unwrap() {
    assert!(Instant::now() < deadline, "the backend kept its name");
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

/// No activated backend saw a violation, and every call came from one connection (R25).
#[cfg(unix)]
pub fn assert_activated_clean() {
  let records = activated_records();
  let violations: Vec<&Record> = records.iter().filter(|r| r.event.is_violation()).collect();
  assert!(violations.is_empty(), "violations: {violations:#?}");
  assert_one_sender(&records);
}
