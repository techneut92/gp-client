//! What the backend install and the Flatpak self-update scripts share: a checked download into a
//! temporary directory, the way a script reaches its shell, and the reading of its exit.

use std::io;
use std::process::Output;

/// Every shell this app starts on the host, by its path, so no `sh` earlier on `PATH` runs instead.
pub(crate) const SHELL: &str = "/bin/sh";
/// A running gpservice kept its attempt or tunnel (`gpservice --stop-idle`, design 4.1).
pub(crate) const RESTART_PENDING: i32 = 3;
/// The download did not match `SHA256SUMS`; nothing was installed.
pub(crate) const CHECKSUM_MISMATCH: i32 = 4;
/// The checksum list every release publishes beside its assets (R19).
pub(crate) const SUMS: &str = "SHA256SUMS";
/// HTTPS only, redirects included; gives up on a server that does not connect within 10 s or sends
/// under 1 KiB/s for 30 s. `-q`, which counts only as the first argument, ignores every curlrc, so an
/// `insecure` line in the user's own cannot turn off the certificate check, the one proof of where the
/// download and `SHA256SUMS` come from; only the proxy settings the script exports apply.
const CURL: &str = "curl -q --proto =https -fsSL --connect-timeout 10 --speed-limit 1024 --speed-time 30 --retry 2";
/// What a script says when the host has no curl to download with.
pub(crate) const NO_CURL: &str = "curl is not installed on this system";
/// The download a manual step shows, HTTPS only as the script's.
pub(crate) const MANUAL_CURL: &str = "curl --proto =https -fLO";

macro_rules! proxies {
  () => {
    "http_proxy https_proxy HTTPS_PROXY all_proxy ALL_PROXY no_proxy NO_PROXY"
  };
}

/// What curl reads for a proxy; pkexec clears the environment and a host command gets the session's.
const PROXY: &str = proxies!();
/// Starts every script: exports each proxy setting from its line of stdin, then closes stdin, so no
/// command in the script reads what is left of it.
pub(crate) const PROLOGUE: &str = concat!(
  "for name in ",
  proxies!(),
  r#"; do IFS= read -r value || value=; [ -z "$value" ] || export "$name=$value"; done; unset name value
exec </dev/null
"#
);
const DETAIL_MAX: usize = 160;

/// Single-quoted for `sh`.
pub(crate) fn quote(word: &str) -> String {
  format!("'{}'", word.replace('\'', r"'\''"))
}

/// Downloads `file` and `SHA256SUMS` from `base` into a fresh directory, the shell's working directory
/// for what follows, and exits [`CHECKSUM_MISMATCH`] unless `file` is listed with its hash. Nobody else
/// can write the files, whatever umask the caller left, so the checked file is the installed one. A
/// step that fails exits 1, so no tool's own exit code reads as one of ours; a host without curl says
/// so with [`NO_CURL`].
pub(crate) fn verified_download(base: &str, file: &str) -> String {
  let name = quote(file);
  let url = quote(&format!("{base}/{file}"));
  let sums = quote(&format!("{base}/{SUMS}"));
  let no_curl = quote(NO_CURL);
  format!(
    r#"command -v curl >/dev/null 2>&1 || {{ echo {no_curl} >&2; exit 1; }}
umask 022
set -u
dir=$(mktemp -d) || exit 1
trap 'rm -rf "$dir"' EXIT
chmod 755 "$dir" && cd "$dir" || exit 1
{CURL} -o {name} {url} || exit 1
{CURL} -o {SUMS} {sums} || exit 1
want=$(awk -v f={name} '$2 == f || $2 == "*" f {{ print $1; exit }}' {SUMS})
got=$(sha256sum {name}) || exit 1
if [ -z "$want" ] || [ "${{got%% *}}" != "$want" ]; then echo 'checksum mismatch:' {name} >&2; exit {CHECKSUM_MISMATCH}; fi
"#
  )
}

/// How `script` runs behind `prefix` (pkexec, or nothing): its commands as the `sh -c` argument, where
/// the process list and a polkit dialog show them, and this process's proxy settings on stdin, one line
/// each, so credentials in them show in neither. A value with a line break is no proxy and is left out.
pub(crate) fn invocation(prefix: &[&str], script: &str, var: impl Fn(&str) -> Option<String>) -> (Vec<String>, String) {
  let argv = prefix
    .iter()
    .chain(&[SHELL, "-c"])
    .map(|&word| word.to_owned())
    .chain([format!("{PROLOGUE}{script}"), "sh".to_owned()])
    .collect();
  let input = PROXY
    .split_whitespace()
    .map(|name| var(name).filter(|value| !value.contains('\n')).unwrap_or_default() + "\n")
    .collect();
  (argv, input)
}

/// How a host command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Exit {
  /// `None` when it did not start or a signal ended it.
  pub code: Option<i32>,
  /// The last non-empty stderr line, else the exit status; at most 160 characters.
  pub detail: String,
}

impl Exit {
  pub(crate) fn of(result: io::Result<Output>) -> Self {
    match result {
      Ok(output) => {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr.lines().map(str::trim).rfind(|line| !line.is_empty());
        Self {
          code: output.status.code(),
          detail: clip(&last.map_or_else(|| output.status.to_string(), str::to_owned)),
        }
      }
      Err(e) => Self::failed(&format!("could not start: {e}")),
    }
  }

  pub(crate) fn failed(detail: &str) -> Self {
    Self {
      code: None,
      detail: clip(detail),
    }
  }
}

fn clip(text: &str) -> String {
  text.chars().take(DETAIL_MAX).collect()
}

/// Runs `script` as the host gets it, [`invocation`] with `https_proxy` set to `proxy`, through
/// `scripts/test-install.sh`: every case without `case`, else that one case. Gives the exit code and
/// what the harness printed.
#[cfg(all(test, unix))]
pub(crate) fn harness(script: &str, proxy: Option<&str>, case: Option<&str>) -> (Option<i32>, String) {
  use std::io::Write;

  let dir = tempfile::tempdir().unwrap();
  let file = dir.path().join("script.sh");
  let (argv, input) = invocation(&[], script, |name| {
    proxy.filter(|_| name == "https_proxy").map(str::to_owned)
  });
  std::fs::write(&file, &argv[2]).unwrap();
  let mut child = std::process::Command::new(SHELL)
    .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/test-install.sh"))
    .arg(&file)
    .args(case)
    .stdin(std::process::Stdio::piped())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .spawn()
    .unwrap();
  child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
  let output = child.wait_with_output().unwrap();
  let printed = format!(
    "{}{}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  (output.status.code(), printed)
}

#[cfg(all(test, unix))]
mod tests {
  use std::os::unix::process::ExitStatusExt;
  use std::process::ExitStatus;

  use super::*;

  #[test]
  fn quoting_survives_the_shell() {
    let word = "it's $(not) `run`; \"x\"";
    let output = std::process::Command::new(SHELL)
      .args(["-c", &format!("printf %s {}", quote(word))])
      .output()
      .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), word);
  }

  /// The commands are the `sh -c` argument, which a polkit dialog shows, and no proxy value is in
  /// argv. The proxy reaches a shell that starts with an empty environment, as under pkexec, through
  /// stdin, and a command that reads stdin gets nothing of it.
  #[test]
  fn the_commands_go_in_argv_and_the_proxy_on_stdin() {
    use std::io::Write;

    let proxy = "http://user:it's@proxy.example:3128";
    let script = "cat\nprintf '%s|%s' \"$https_proxy\" \"${all_proxy-unset}\"\n";
    let (argv, input) = invocation(&["/usr/bin/pkexec"], script, |name| match name {
      "https_proxy" => Some(proxy.to_owned()),
      "all_proxy" => Some("http://a.example\nexport HTTPS_PROXY=http://b.example".to_owned()),
      _ => None,
    });
    assert_eq!(argv[..3], ["/usr/bin/pkexec", SHELL, "-c"]);
    assert_eq!(argv[3], format!("{PROLOGUE}{script}"));
    assert_eq!(argv[4], "sh");
    assert!(!argv.iter().any(|word| word.contains("example")), "{argv:?}");

    let mut child = std::process::Command::new(&argv[1])
      .args(&argv[2..])
      .env_clear()
      .stdin(std::process::Stdio::piped())
      .stdout(std::process::Stdio::piped())
      .spawn()
      .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{proxy}|unset"));
  }

  #[test]
  fn the_detail_is_the_last_stderr_line_clipped() {
    let output = |code: i32, stderr: &str| Output {
      status: ExitStatus::from_raw(code << 8),
      stdout: b"ignored\n".to_vec(),
      stderr: stderr.as_bytes().to_vec(),
    };
    let long = "e".repeat(200);
    let cases = [
      (
        output(1, "first\n  Error: no space left  \n\n"),
        Some(1),
        "Error: no space left".to_owned(),
      ),
      (output(1, &format!("x\n{long}\n")), Some(1), "e".repeat(160)),
      (output(2, ""), Some(2), "exit status: 2".to_owned()),
    ];
    for (output, code, detail) in cases {
      assert_eq!(Exit::of(Ok(output)), Exit { code, detail });
    }
    let failed = Exit::of(Err(io::Error::from(io::ErrorKind::NotFound)));
    assert_eq!(failed.code, None);
    assert!(failed.detail.starts_with("could not start"), "{}", failed.detail);
  }
}
