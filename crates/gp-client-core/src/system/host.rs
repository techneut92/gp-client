//! The host (design 1.16): its package manager and OS name come from one probe that runs on the host
//! natively and inside the Flatpak alike, and how this app is installed from its own path or its
//! Flatpak instance, and for a native package from its package manager.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use super::channel::BUNDLE_BRANCH;
use super::script::SHELL;
use super::{FlatpakInstall, FlatpakOrigin, FlatpakScope, InstallKind, RunningAs, install};
use crate::{APP_ID, paths};

const FLATPAK_INFO: &str = "/.flatpak-info";
/// The repositories of Flathub, its beta included.
const FLATHUB: &str = "https://dl.flathub.org/";
/// The remotes Flathub's setup adds, its beta included; a mirror keeps the name.
const FLATHUB_REMOTES: [&str; 2] = ["flathub", "flathub-beta"];
/// Prints the host's os-release, after an [`OSTREE`] line on an image-based host.
pub(crate) const PROBE: &str =
  "[ -e /run/ostree-booted ] && echo GP_CLIENT_OSTREE=1; cat /etc/os-release 2>/dev/null || cat /usr/lib/os-release";
const OSTREE: &str = "GP_CLIENT_OSTREE";

/// Where the system task runs commands and reads its facts.
pub(crate) trait Host: Send + Sync {
  /// `/.flatpak-info`; `None` outside the Flatpak.
  fn flatpak_info(&self) -> Option<String>;
  fn exe(&self) -> Option<PathBuf>;
  /// The name of the system where no probe is needed to read it.
  fn os_name(&self) -> Option<String> {
    None
  }
  /// Runs `argv` on the host with `input` on its stdin, else none, and waits for it. Blocking.
  fn run(&self, argv: &[String], input: Option<&str>) -> io::Result<Output>;
  /// Starts `argv` on the host without waiting.
  fn spawn(&self, argv: &[String]) -> io::Result<()>;
  /// Runs the installer at `path` and gives its exit code. Blocking, for as long as its user takes.
  #[cfg(windows)]
  fn run_installer(&self, path: &Path) -> io::Result<i32> {
    // Every process of Windows has a code.
    Command::new(path).status().map(|status| status.code().unwrap_or(-1))
  }
  /// Runs `program` with `arguments` as an administrator and gives its exit code. Blocking, the question to the user
  /// included.
  #[cfg(windows)]
  fn run_elevated(&self, program: &Path, arguments: &str) -> io::Result<i32> {
    crate::elevated::run(program, arguments)
  }
}

/// Commands go through `flatpak-spawn --host` inside the Flatpak.
pub(crate) struct RealHost {
  flatpak: bool,
}

impl RealHost {
  pub(crate) fn here() -> Self {
    Self {
      flatpak: paths::is_flatpak(),
    }
  }

  fn command(&self, argv: &[String]) -> io::Result<Command> {
    // Every command is one of a Linux host.
    if cfg!(windows) {
      return Err(io::ErrorKind::Unsupported.into());
    }
    let argv = on_host(self.flatpak, argv);
    let (program, args) = argv
      .split_first()
      .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    Ok(command)
  }
}

impl Host for RealHost {
  fn flatpak_info(&self) -> Option<String> {
    if !self.flatpak {
      return None;
    }
    std::fs::read_to_string(FLATPAK_INFO)
      .inspect_err(|e| tracing::warn!("{FLATPAK_INFO} not read: {e}"))
      .ok()
  }

  fn exe(&self) -> Option<PathBuf> {
    std::env::current_exe().ok()
  }

  #[cfg(windows)]
  fn os_name(&self) -> Option<String> {
    crate::edition::name()
  }

  fn run(&self, argv: &[String], input: Option<&str>) -> io::Result<Output> {
    let mut command = self.command(argv)?;
    let Some(input) = input else {
      return command.output();
    };
    let mut child = command
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()?;
    let stdin = child.stdin.take();
    std::thread::scope(|scope| {
      scope.spawn(move || {
        if let Some(mut stdin) = stdin
          && let Err(e) = stdin.write_all(input.as_bytes())
        {
          tracing::info!("host command input not written: {e}");
        }
      });
      child.wait_with_output()
    })
  }

  fn spawn(&self, argv: &[String]) -> io::Result<()> {
    self
      .command(argv)?
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .spawn()
      .map(drop)
  }
}

fn on_host(flatpak: bool, argv: &[String]) -> Vec<String> {
  let prefix = if flatpak {
    ["flatpak-spawn", "--host"].as_slice()
  } else {
    &[]
  };
  prefix
    .iter()
    .map(|&word| word.to_owned())
    .chain(argv.iter().cloned())
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Detected {
  pub install_kind: Option<InstallKind>,
  pub os_name: Option<String>,
  pub running_as: RunningAs,
}

impl Default for Detected {
  fn default() -> Self {
    Self {
      install_kind: None,
      os_name: None,
      running_as: RunningAs::Other,
    }
  }
}

/// Blocking: one host command, and one more for where this app came from: inside the Flatpak its
/// origin, and for a native package on a host where a repository carries GP Client, that repository.
pub(crate) fn detect(host: &dyn Host) -> Detected {
  if let Some(name) = host.os_name() {
    #[cfg(windows)]
    return Detected {
      os_name: Some(name),
      install_kind: Some(InstallKind::Windows),
      running_as: windows(host.exe(), std::env::var_os("ProgramFiles").map(PathBuf::from)),
    };
    #[cfg(unix)]
    return Detected {
      os_name: Some(name),
      ..Detected::default()
    };
  }
  let probe = host.run(&[SHELL.to_owned(), String::from("-c"), PROBE.to_owned()], None);
  let release = match probe {
    Ok(output) if output.status.success() => parse_os_release(&String::from_utf8_lossy(&output.stdout)),
    Ok(output) => {
      tracing::warn!("host probe failed: {}", String::from_utf8_lossy(&output.stderr).trim());
      HashMap::new()
    }
    Err(e) => {
      tracing::warn!("host probe not run: {e}");
      HashMap::new()
    }
  };
  let install_kind = install_kind(&release);
  Detected {
    install_kind,
    os_name: release.get("PRETTY_NAME").filter(|name| !name.is_empty()).cloned(),
    running_as: running_as(host, install_kind),
  }
}

fn parse_os_release(text: &str) -> HashMap<String, String> {
  text
    .lines()
    .map(str::trim)
    .filter(|line| !line.starts_with('#'))
    .filter_map(|line| line.split_once('='))
    .map(|(key, value)| (key.trim().to_owned(), unquote(value.trim()).to_owned()))
    .collect()
}

fn unquote(value: &str) -> &str {
  ['"', '\'']
    .into_iter()
    .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
    .unwrap_or(value)
}

/// As 1.6.1 (rust-core 4.9): an image-based host first, then `ID` and `ID_LIKE`.
fn install_kind(release: &HashMap<String, String>) -> Option<InstallKind> {
  if release.contains_key(OSTREE) {
    return Some(InstallKind::RpmOstree);
  }
  let id = release.get("ID").map_or("", String::as_str);
  let like = release.get("ID_LIKE").map_or("", String::as_str);
  let is = |names: &[&str]| {
    names
      .iter()
      .any(|name| id == *name || like.split_whitespace().any(|word| word == *name))
  };
  let families: [(&[&str], InstallKind); 5] = [
    (&["fedora", "rhel", "centos"], InstallKind::Dnf),
    (&["debian", "ubuntu"], InstallKind::Apt),
    (&["arch"], InstallKind::Pacman),
    (&["alpine"], InstallKind::Apk),
    (&["suse", "opensuse"], InstallKind::Zypper),
  ];
  families.into_iter().find(|(names, _)| is(names)).map(|(_, kind)| kind)
}

fn running_as(host: &dyn Host, kind: Option<InstallKind>) -> RunningAs {
  let Some(info) = host.flatpak_info() else {
    let mut running_as = host.exe().map_or(RunningAs::Other, |exe| native(&exe));
    if let RunningAs::Package { from_repository } = &mut running_as
      && let Some(kind) = kind
    {
      *from_repository = install::app_from_repository(kind, |argv| output(host, argv));
    }
    return running_as;
  };
  let mut install = parse_flatpak_info(&info);
  install.origin = origin(host, &install);
  RunningAs::Flatpak(install)
}

/// The installer has one folder below `programs`. It would not replace a copy that somebody made elsewhere.
#[cfg(windows)]
fn windows(exe: Option<PathBuf>, programs: Option<PathBuf>) -> RunningAs {
  let Some(folder) = exe.as_deref().and_then(Path::parent) else {
    return RunningAs::Other;
  };
  let installed = programs.map(|programs| programs.join("GP Client"));
  if installed.is_some_and(|installed| folder.as_os_str().eq_ignore_ascii_case(installed)) {
    RunningAs::Installer
  } else if (folder.ends_with("debug") || folder.ends_with("release")) && folder.iter().any(|name| name == "target") {
    RunningAs::Source
  } else {
    RunningAs::Other
  }
}

/// A package's source is left to its package manager.
fn native(exe: &Path) -> RunningAs {
  let path = exe.to_string_lossy();
  if path.contains("/target/debug/") || path.contains("/target/release/") {
    RunningAs::Source
  } else if exe.starts_with("/usr") {
    RunningAs::Package { from_repository: false }
  } else {
    RunningAs::Other
  }
}

/// The installation from `[Instance] app-path`, the branch from `[Instance] branch` and the runtime
/// from `[Application] runtime`; the origin is left unknown.
fn parse_flatpak_info(text: &str) -> FlatpakInstall {
  let mut group = "";
  let mut install = FlatpakInstall {
    origin: FlatpakOrigin::Unknown,
    scope: None,
    branch: None,
    runtime: None,
  };
  for line in text.lines().map(str::trim) {
    if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
      group = name;
      continue;
    }
    let Some((key, value)) = line.split_once('=') else {
      continue;
    };
    let value = value.trim();
    match (group, key.trim()) {
      ("Application", "runtime") => install.runtime = Some(runtime_name(value)),
      ("Instance", "app-path") => install.scope = scope_of(value),
      ("Instance", "branch") if !value.is_empty() => install.branch = Some(value.to_owned()),
      _ => {}
    }
  }
  install
}

fn scope_of(app_path: &str) -> Option<FlatpakScope> {
  if app_path.starts_with("/var/lib/flatpak/") {
    Some(FlatpakScope::System)
  } else if app_path.contains("/.local/share/flatpak/") {
    Some(FlatpakScope::User)
  } else {
    None
  }
}

/// `runtime/org.gnome.Platform/x86_64/51` reads "GNOME Platform 51", as 1.6.1 showed it.
fn runtime_name(reference: &str) -> String {
  let reference = reference.strip_prefix("runtime/").unwrap_or(reference);
  let mut parts = reference.split('/');
  let id = parts.next().unwrap_or(reference);
  let branch = parts.nth(1).unwrap_or("");
  let name = match id {
    "org.gnome.Platform" => "GNOME Platform",
    "org.kde.Platform" => "KDE Platform",
    "org.freedesktop.Platform" => "Freedesktop",
    other => other,
  };
  if branch.is_empty() {
    name.to_owned()
  } else {
    format!("{name} {branch}")
  }
}

/// The remote the installed branch of `install` came from and that remote's URL. An origin query that
/// fails is [`FlatpakOrigin::Unknown`], so the self-update never runs on a guess, and a remote whose URL
/// could not be listed is no bundle. Blocking.
pub(crate) fn origin(host: &dyn Host, install: &FlatpakInstall) -> FlatpakOrigin {
  let app = install
    .branch
    .as_ref()
    .map_or_else(|| APP_ID.to_owned(), |branch| format!("{APP_ID}//{branch}"));
  let Some(remote) = flatpak(host, "info", install.scope, &["--show-origin", app.as_str()]) else {
    return FlatpakOrigin::Unknown;
  };
  let remotes = flatpak(
    host,
    "remotes",
    install.scope,
    &["--show-disabled", "--columns=name,url"],
  );
  let remote = remote.trim();
  let url = remotes.as_deref().and_then(|listing| remote_url(listing, remote));
  origin_of(remote, url, install.branch.as_deref())
}

/// The output of `flatpak <command>` in the installation of `scope`; `None` when it fails.
fn flatpak(host: &dyn Host, command: &str, scope: Option<FlatpakScope>, args: &[&str]) -> Option<String> {
  let argv: Vec<&str> = ["flatpak", command]
    .into_iter()
    .chain(scope.map(FlatpakScope::flag))
    .chain(args.iter().copied())
    .collect();
  output(host, &argv)
}

/// The output of `argv` on the host; `None` when it fails.
fn output(host: &dyn Host, argv: &[&str]) -> Option<String> {
  let name = argv.iter().take(2).copied().collect::<Vec<_>>().join(" ");
  let argv: Vec<String> = argv.iter().map(|&word| word.to_owned()).collect();
  match host.run(&argv, None) {
    Ok(output) if output.status.success() => Some(String::from_utf8_lossy(&output.stdout).into_owned()),
    Ok(output) => {
      let stderr = String::from_utf8_lossy(&output.stderr);
      tracing::warn!("{name} failed: {}", stderr.trim());
      None
    }
    Err(e) => {
      tracing::warn!("{name} not run: {e}");
      None
    }
  }
}

/// The URL `flatpak remotes --columns=name,url` lists for `remote`, empty for a remote without one;
/// `None` when it does not list `remote`.
fn remote_url<'a>(listing: &'a str, remote: &str) -> Option<&'a str> {
  listing.lines().find_map(|line| {
    let (name, url) = line.split_once('\t').unwrap_or((line, ""));
    (name.trim() == remote).then(|| url.trim())
  })
}

/// R20. Flathub by the remote's name, as design 1.16 has it, whatever its URL: a mirror, or Flathub's
/// old address, keeps the name `flathub`. Also by Flathub's address under another name: an install from
/// a `.flatpakref` that keeps no `flathub` remote gets `<app id>-origin`. A bundle only by the remote
/// flatpak adds for a bundle built without a repository URL, `<app id>-origin` or `<app id><n>-origin`
/// with no URL, on the branch the release bundles carry, so the self-update replaces this installation
/// instead of adding a branch.
fn origin_of(remote: &str, url: Option<&str>, branch: Option<&str>) -> FlatpakOrigin {
  let bundle_remote = remote
    .strip_prefix(APP_ID)
    .and_then(|rest| rest.strip_suffix("-origin"))
    .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()));
  match url {
    _ if FLATHUB_REMOTES.contains(&remote) => FlatpakOrigin::Flathub,
    Some(url) if url.starts_with(FLATHUB) => FlatpakOrigin::Flathub,
    Some("") if bundle_remote && branch == Some(BUNDLE_BRANCH) => FlatpakOrigin::Bundle,
    _ => FlatpakOrigin::Unknown,
  }
}

/// A host for tests that answers each command as told and records them (design 7.2).
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fake {
  #[cfg(unix)]
  use std::os::unix::process::ExitStatusExt;
  #[cfg(windows)]
  use std::os::windows::process::ExitStatusExt;
  use std::sync::{Mutex, PoisonError};

  use super::*;

  pub struct Answer {
    code: i32,
    stdout: String,
    stderr: String,
  }

  impl Answer {
    pub fn ok(stdout: &str) -> Self {
      Self {
        code: 0,
        stdout: stdout.into(),
        stderr: String::new(),
      }
    }

    pub fn exit(code: i32, stderr: &str) -> Self {
      Self {
        code,
        stdout: String::new(),
        stderr: stderr.into(),
      }
    }
  }

  #[derive(Debug, Clone, PartialEq, Eq)]
  pub struct Call {
    pub argv: Vec<String>,
    pub input: Option<String>,
  }

  /// Gets the program and its arguments, and gives the exit code.
  #[cfg(windows)]
  pub type Elevated = Box<dyn Fn(&Path, &str) -> io::Result<i32> + Send + Sync>;

  /// Answers each command with the latest answer whose words start it, the last of them as a prefix; a
  /// command without one does not start.
  #[derive(Default)]
  pub struct FakeHost {
    pub flatpak_info: Option<String>,
    pub exe: Option<PathBuf>,
    /// Of a Windows, which has no probe.
    pub os_name: Option<String>,
    /// What a program does that runs as an administrator.
    #[cfg(windows)]
    pub elevated: Option<Elevated>,
    pub answers: Mutex<Vec<(Vec<String>, Answer)>>,
    pub calls: Mutex<Vec<Call>>,
  }

  impl FakeHost {
    pub fn answer(&self, start: &[&str], answer: Answer) {
      let start = start.iter().map(|&word| word.to_owned()).collect();
      self
        .answers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((start, answer));
    }

    pub fn calls(&self) -> Vec<Call> {
      self.calls.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn record(&self, argv: &[String], input: Option<&str>) {
      self.calls.lock().unwrap_or_else(PoisonError::into_inner).push(Call {
        argv: argv.to_vec(),
        input: input.map(str::to_owned),
      });
    }
  }

  fn starts(argv: &[String], start: &[String]) -> bool {
    let Some((last, words)) = start.split_last() else {
      return true;
    };
    argv.len() >= start.len() && argv.starts_with(words) && argv[words.len()].starts_with(last.as_str())
  }

  impl Host for FakeHost {
    fn flatpak_info(&self) -> Option<String> {
      self.flatpak_info.clone()
    }

    fn exe(&self) -> Option<PathBuf> {
      self.exe.clone()
    }

    fn os_name(&self) -> Option<String> {
      self.os_name.clone()
    }

    fn run(&self, argv: &[String], input: Option<&str>) -> io::Result<Output> {
      self.record(argv, input);
      let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
      let (_, answer) = answers
        .iter()
        .rfind(|(start, _)| starts(argv, start))
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
      Ok(Output {
        #[cfg(unix)]
        status: std::process::ExitStatus::from_raw(answer.code << 8),
        #[cfg(windows)]
        status: std::process::ExitStatus::from_raw(answer.code.cast_unsigned()),
        stdout: answer.stdout.clone().into_bytes(),
        stderr: answer.stderr.clone().into_bytes(),
      })
    }

    fn spawn(&self, argv: &[String]) -> io::Result<()> {
      self.record(argv, None);
      Ok(())
    }

    #[cfg(windows)]
    fn run_elevated(&self, program: &Path, arguments: &str) -> io::Result<i32> {
      let run = self.elevated.as_ref().ok_or(io::ErrorKind::Unsupported)?;
      run(program, arguments)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::fake::{Answer, FakeHost};
  use super::*;

  fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|&word| word.to_owned()).collect()
  }

  #[test]
  fn inside_the_flatpak_commands_run_on_the_host() {
    let argv = words(&["/usr/bin/pkexec", "/bin/sh", "-s"]);
    assert_eq!(on_host(false, &argv), argv);
    assert_eq!(
      on_host(true, &argv),
      words(&["flatpak-spawn", "--host", "/usr/bin/pkexec", "/bin/sh", "-s"])
    );
  }

  #[cfg(unix)]
  #[test]
  fn a_host_command_gets_its_input_on_stdin() {
    let host = RealHost { flatpak: false };
    let output = host
      .run(&words(&[SHELL, "-c", "cat; echo done >&2"]), Some("script\n"))
      .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "script\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "done\n");
    let output = host.run(&words(&[SHELL, "-c", "cat"]), None).unwrap();
    assert_eq!(output.stdout, b"");
  }

  /// Windows has no shell to ask: the app takes the name from the registry.
  #[cfg(windows)]
  #[test]
  fn the_real_host_names_this_windows() {
    let detected = detect(&RealHost { flatpak: false });
    assert!(detected.os_name.is_some());
    assert_eq!(
      (detected.os_name, detected.install_kind),
      (crate::edition::name(), Some(InstallKind::Windows))
    );
  }

  #[cfg(windows)]
  #[test]
  fn only_the_app_in_the_folder_of_the_installer_comes_from_it() {
    for (exe, running_as) in [
      (r"C:\Program Files\GP Client\gp-client.exe", RunningAs::Installer),
      (r"c:\program files\gp client\gp-client.exe", RunningAs::Installer),
      (
        r"C:\target\x86_64-pc-windows-msvc\release\gp-client.exe",
        RunningAs::Source,
      ),
      (r"C:\src\gp-client\target\release\gp-client.exe", RunningAs::Source),
      (r"C:\src\gp-client\target\debug\gp-client.exe", RunningAs::Source),
      (r"C:\release\gp-client.exe", RunningAs::Other),
    ] {
      let programs = Some(PathBuf::from(r"C:\Program Files"));
      assert_eq!(windows(Some(exe.into()), programs), running_as, "{exe}");
    }
  }

  #[test]
  fn the_install_kind_follows_1_6_1() {
    let cases = [
      ("GP_CLIENT_OSTREE=1\nID=fedora\n", Some(InstallKind::RpmOstree)),
      ("ID=fedora\nVARIANT_ID=workstation\n", Some(InstallKind::Dnf)),
      ("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n", Some(InstallKind::Dnf)),
      ("ID=linuxmint\nID_LIKE='ubuntu debian'\n", Some(InstallKind::Apt)),
      ("ID=debian\n", Some(InstallKind::Apt)),
      ("ID=endeavouros\nID_LIKE=arch\n", Some(InstallKind::Pacman)),
      (
        "ID=opensuse-tumbleweed\nID_LIKE=\"opensuse suse\"\n",
        Some(InstallKind::Zypper),
      ),
      ("ID=alpine\n", Some(InstallKind::Apk)),
      ("ID=nixos\n", None),
      ("# ID=fedora\n", None),
      ("", None),
    ];
    for (text, kind) in cases {
      assert_eq!(install_kind(&parse_os_release(text)), kind, "{text:?}");
    }
  }

  #[test]
  fn the_flatpak_instance_names_its_installation_branch_and_runtime() {
    let info = |path: &str, runtime: &str| {
      format!("[Application]\nruntime={runtime}\n\n[Instance]\napp-path={path}\nbranch=master\narch=x86_64\n")
    };
    let cases = [
      (
        info(
          "/var/lib/flatpak/app/io.github.techneut92.GPClient/x86_64/master/0a1b/files",
          "runtime/org.gnome.Platform/x86_64/51",
        ),
        Some(FlatpakScope::System),
        Some("master"),
        Some("GNOME Platform 51"),
      ),
      (
        info(
          "/var/home/u/.local/share/flatpak/app/io.github.techneut92.GPClient/x86_64/master/0a1b/files",
          "org.kde.Platform/aarch64/6.9",
        ),
        Some(FlatpakScope::User),
        Some("master"),
        Some("KDE Platform 6.9"),
      ),
      (
        info(
          "/srv/flatpak/app/io.github.techneut92.GPClient/x86_64/master/0a1b/files",
          "org.example.Base",
        ),
        None,
        Some("master"),
        Some("org.example.Base"),
      ),
      (
        "[Application]\nbranch=stable\n[Instance]\nruntime=runtime/org.gnome.Platform/x86_64/51\nbranch=\n".to_owned(),
        None,
        None,
        None,
      ),
    ];
    for (text, scope, branch, runtime) in cases {
      let expected = FlatpakInstall {
        origin: FlatpakOrigin::Unknown,
        scope,
        branch: branch.map(str::to_owned),
        runtime: runtime.map(str::to_owned),
      };
      assert_eq!(parse_flatpak_info(&text), expected, "{text}");
    }
  }

  /// `flatpak remotes --columns=name,url` as flatpak 1.18 prints it: a remote without a URL, such as
  /// a bundle's, has no second column.
  const REMOTES: &str = "flathub\thttps://dl.flathub.org/repo/\nflathub-beta\thttps://dl.flathub.org/beta-repo/\n\
    io.github.techneut92.GPClient-origin\nio.github.techneut92.GPClient1-origin\n\
    io.github.techneut92.GPClient2-origin\thttps://dl.flathub.org/repo/\ngpclient-origin\n";

  #[test]
  fn a_remote_url_comes_from_the_remote_listing() {
    for (remote, url) in [
      ("flathub", Some("https://dl.flathub.org/repo/")),
      ("io.github.techneut92.GPClient-origin", Some("")),
      (
        "io.github.techneut92.GPClient2-origin",
        Some("https://dl.flathub.org/repo/"),
      ),
      ("fedora", None),
      ("flathub-", None),
    ] {
      assert_eq!(remote_url(REMOTES, remote), url, "{remote}");
    }
  }

  /// R20: Flathub by the remote's name whatever its URL, a mirror's or Flathub's old one, or by
  /// Flathub's URL; a bundle only by the remote flatpak adds for a bundle without a repository on the
  /// branch of the release bundles; anything else never updates itself.
  #[test]
  fn the_origin_tells_a_flathub_install_from_a_bundle() {
    let flathub = Some("https://dl.flathub.org/repo/");
    let mirror = Some("https://mirror.sjtu.edu.cn/flathub");
    let none = Some("");
    let master = Some("master");
    let stable = Some("stable");
    for (remote, url, branch, origin) in [
      ("flathub", flathub, stable, FlatpakOrigin::Flathub),
      (
        "flathub-beta",
        Some("https://dl.flathub.org/beta-repo/"),
        Some("beta"),
        FlatpakOrigin::Flathub,
      ),
      ("flathub", mirror, stable, FlatpakOrigin::Flathub),
      (
        "flathub-beta",
        Some("https://mirrors.ustc.edu.cn/flathub-beta"),
        Some("beta"),
        FlatpakOrigin::Flathub,
      ),
      (
        "flathub",
        Some("https://flathub.org/repo/"),
        stable,
        FlatpakOrigin::Flathub,
      ),
      (
        "flathub",
        Some("http://dl.flathub.org/repo/"),
        master,
        FlatpakOrigin::Flathub,
      ),
      ("flathub", None, master, FlatpakOrigin::Flathub),
      ("flathub", none, master, FlatpakOrigin::Flathub),
      ("flathub-mirror", mirror, stable, FlatpakOrigin::Unknown),
      ("Flathub", mirror, stable, FlatpakOrigin::Unknown),
      (
        "io.github.techneut92.GPClient-origin",
        flathub,
        Some("stable"),
        FlatpakOrigin::Flathub,
      ),
      (
        "io.github.techneut92.GPClient-origin",
        none,
        master,
        FlatpakOrigin::Bundle,
      ),
      (
        "io.github.techneut92.GPClient1-origin",
        none,
        master,
        FlatpakOrigin::Bundle,
      ),
      (
        "io.github.techneut92.GPClient-origin",
        none,
        Some("stable"),
        FlatpakOrigin::Unknown,
      ),
      (
        "io.github.techneut92.GPClient-origin",
        none,
        None,
        FlatpakOrigin::Unknown,
      ),
      (
        "io.github.techneut92.GPClient-origin",
        None,
        master,
        FlatpakOrigin::Unknown,
      ),
      (
        "io.github.techneut92.GPClient-origin",
        Some("https://example.com/repo/"),
        master,
        FlatpakOrigin::Unknown,
      ),
      (
        "io.github.techneut92.GPClient-2-origin",
        none,
        master,
        FlatpakOrigin::Unknown,
      ),
      (
        "io.github.techneut92.GPClient.Locale-origin",
        none,
        master,
        FlatpakOrigin::Unknown,
      ),
      ("gpclient-origin", none, master, FlatpakOrigin::Unknown),
      (
        "io.github.techneut92.GPClient-origin",
        Some("http://dl.flathub.org/repo/"),
        stable,
        FlatpakOrigin::Unknown,
      ),
      (
        "fedora",
        Some("oci+https://registry.fedoraproject.org"),
        master,
        FlatpakOrigin::Unknown,
      ),
      ("", none, master, FlatpakOrigin::Unknown),
    ] {
      assert_eq!(origin_of(remote, url, branch), origin, "{remote:?} {url:?} {branch:?}");
    }
  }

  #[test]
  fn a_native_build_is_told_by_its_path() {
    for (exe, running_as) in [
      ("/usr/bin/gp-client", RunningAs::Package { from_repository: false }),
      ("/home/u/gp-client/target/release/gp-client", RunningAs::Source),
      (
        "/home/u/gp-client/target/debug/deps/gp_client_core-0a1b",
        RunningAs::Source,
      ),
      ("/opt/gp-client/gp-client", RunningAs::Other),
      ("/usrlocal/gp-client", RunningAs::Other),
    ] {
      assert_eq!(native(Path::new(exe)), running_as, "{exe}");
    }
  }

  #[test]
  fn detection_asks_the_host_once_and_the_flatpak_origin_of_the_running_branch() {
    let host = FakeHost {
      flatpak_info: Some(
        "[Application]\nruntime=runtime/org.gnome.Platform/x86_64/51\n[Instance]\napp-path=/home/u/.local/share/flatpak/app/x/files\nbranch=master\n"
          .into(),
      ),
      ..FakeHost::default()
    };
    host.answer(
      &[SHELL, "-c", PROBE],
      Answer::ok("GP_CLIENT_OSTREE=1\nNAME=\"Fedora Linux\"\nPRETTY_NAME=\"Fedora Linux 44 (Silverblue)\"\n"),
    );
    host.answer(
      &["flatpak", "info", "--user", "--show-origin"],
      Answer::ok("io.github.techneut92.GPClient-origin\n"),
    );
    host.answer(&["flatpak", "remotes", "--user"], Answer::ok(REMOTES));
    let detected = detect(&host);
    let install = FlatpakInstall {
      origin: FlatpakOrigin::Bundle,
      scope: Some(FlatpakScope::User),
      branch: Some("master".into()),
      runtime: Some("GNOME Platform 51".into()),
    };
    assert_eq!(
      detected,
      Detected {
        install_kind: Some(InstallKind::RpmOstree),
        os_name: Some("Fedora Linux 44 (Silverblue)".into()),
        running_as: RunningAs::Flatpak(install.clone()),
      }
    );
    let argv: Vec<Vec<String>> = host.calls().into_iter().map(|call| call.argv).collect();
    assert_eq!(
      argv[1..],
      [
        words(&[
          "flatpak",
          "info",
          "--user",
          "--show-origin",
          "io.github.techneut92.GPClient//master"
        ]),
        words(&["flatpak", "remotes", "--user", "--show-disabled", "--columns=name,url"]),
      ]
    );

    host.answer(&["flatpak", "remotes"], Answer::exit(1, "error: no such installation"));
    assert_eq!(
      origin(&host, &install),
      FlatpakOrigin::Unknown,
      "a remote without a known URL is no bundle"
    );
    host.answer(&["flatpak", "info"], Answer::ok("flathub\n"));
    assert_eq!(
      origin(&host, &install),
      FlatpakOrigin::Flathub,
      "the name is enough for Flathub"
    );
    host.answer(
      &["flatpak", "info"],
      Answer::exit(1, "error: Failed to connect to the session helper"),
    );
    assert!(
      matches!(
        detect(&host).running_as,
        RunningAs::Flatpak(FlatpakInstall {
          origin: FlatpakOrigin::Unknown,
          ..
        })
      ),
      "a failed origin query is no bundle"
    );

    let offline = FakeHost {
      exe: Some(PathBuf::from("/usr/bin/gp-client")),
      ..FakeHost::default()
    };
    assert_eq!(
      detect(&offline),
      Detected {
        running_as: RunningAs::Package { from_repository: false },
        ..Detected::default()
      }
    );
  }

  /// A native package from COPR updates through dnf or rpm-ostree, one from the release asset does
  /// not; elsewhere no repository carries GP Client and nothing is asked.
  #[test]
  fn a_native_package_asks_its_package_manager_where_it_came_from() {
    let native = |os_release: &str| {
      let host = FakeHost {
        exe: Some(PathBuf::from("/usr/bin/gp-client")),
        ..FakeHost::default()
      };
      host.answer(&[SHELL, "-c", PROBE], Answer::ok(os_release));
      host
    };
    let package = |from_repository| RunningAs::Package { from_repository };
    let fedora = "ID=fedora\n";
    let copr = Answer::ok("copr:copr.fedorainfracloud.org:techneut92:gp-client\n");
    for (answer, expected) in [
      (Some(copr), package(true)),
      (Some(Answer::ok("@commandline\n")), package(false)),
      (Some(Answer::exit(2, "Unknown argument")), package(false)),
      (None, package(false)),
    ] {
      let host = native(fedora);
      if let Some(answer) = answer {
        host.answer(&["dnf", "repoquery"], answer);
      }
      assert_eq!(detect(&host).running_as, expected);
      let query = words(&[
        "dnf",
        "repoquery",
        "--disablerepo=*",
        "--installed",
        "--queryformat",
        "%{from_repo}\n",
        "gp-client",
      ]);
      assert!(host.calls().iter().any(|call| call.argv == query));
    }

    let status = |packages: &str, local: &str| {
      format!(
        r#"{{"deployments":[{{"booted":true,"requested-packages":[{packages}],"requested-local-packages":[{local}]}}]}}"#
      )
    };
    for (answer, expected) in [
      (status(r#""gp-client""#, ""), package(true)),
      (status("", r#""gp-client-2.0.0-1.x86_64""#), package(false)),
    ] {
      let host = native("GP_CLIENT_OSTREE=1\nID=fedora\n");
      host.answer(&["rpm-ostree", "status", "--json"], Answer::ok(&answer));
      assert_eq!(detect(&host).running_as, expected, "{answer}");
    }

    for os_release in ["ID=debian\n", "ID=arch\n", "ID=nixos\n"] {
      let host = native(os_release);
      assert_eq!(detect(&host).running_as, package(false), "{os_release}");
      assert_eq!(host.calls().len(), 1, "{os_release}: only the probe ran");
    }
  }
}
