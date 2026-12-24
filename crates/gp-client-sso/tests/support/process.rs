//! The helper as a process on a Linux test desktop, and the processes that it starts.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
pub use std::process::Child;
use std::process::{Command, Stdio};
use std::time::Instant;

use super::desktop::{Backend, Desktop};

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

/// The helper in the environment of `desktop`.
pub fn command(desktop: Option<&Desktop>) -> Command {
  let line = command_line(desktop);
  let mut command = Command::new(&line[0]);
  command.args(&line[1..]);
  if let Some(desktop) = desktop {
    desktop.apply(&mut command);
  }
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

/// Starts `command` with pipes for its streams, in a process group of its own.
pub fn spawn(command: &mut Command, _desktop: Option<&Desktop>) -> Child {
  command
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .process_group(0)
    .spawn()
    .unwrap()
}

/// Ends `child` and all that it started.
pub fn kill_all(child: &mut Child) {
  let _ = Command::new("kill")
    .args(["-KILL", "--", &format!("-{}", child.id())])
    .stderr(Stdio::null())
    .status();
  let _ = child.wait();
}

/// How many top-level windows the helper that started at `started` has created so far.
pub fn toplevels(desktop: &Desktop, _pid: u32, stderr: &[String], started: Instant) -> usize {
  match desktop.backend {
    Backend::X11 => desktop.x11_maps().iter().filter(|(_, at)| *at >= started).count(),
    Backend::Wayland => stderr.iter().filter(|line| line.contains(".get_toplevel(")).count(),
  }
}

/// When its first top-level window was mapped.
pub fn mapped_at(desktop: &Desktop, _pid: u32, stderr: &[String], started: Instant) -> Option<Instant> {
  match desktop.backend {
    Backend::X11 => desktop
      .x11_maps()
      .into_iter()
      .map(|(_, at)| at)
      .find(|at| *at >= started),
    Backend::Wayland => wayland_mapped(stderr).then(Instant::now),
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
