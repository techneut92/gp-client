//! Scripts and records of `gp-fake-sso`, the stand-in for `gp-client-sso` in flow tests (design 2.1).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use gp_sso::contract::SsoResult;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::LoadError;
use crate::scenario::decode_exact;

/// The script file: one launch per line.
pub const SCRIPT_ENV: &str = "GP_FAKE_SSO_SCRIPT";
/// JSONL file the helper appends its [`SsoRecord`]s to. The helper counts the launches in it, so a
/// script with more than one launch needs it.
pub const RECORD_ENV: &str = "GP_FAKE_SSO_RECORD";

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
  /// Prints the result line and exits with its code, as the real helper does.
  Result(SsoResult),
  /// Prints any JSON line, for endings the contract rejects.
  Stdout(Value),
  Stderr(String),
  Sleep(Duration),
  Ignore(Ignore),
  Exit(i32),
  Hang,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignore {
  /// Stdin EOF no longer ends the helper.
  Eof,
  Sigterm,
}

/// What the helper does per launch: launch `n` runs line `n`, and launches past the last line run the
/// last line again.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
  launches: Vec<Vec<Step>>,
}

impl Script {
  pub fn load(path: impl AsRef<Path>) -> Result<Self, LoadError> {
    let text = std::fs::read_to_string(path.as_ref()).map_err(|err| LoadError {
      line: 0,
      message: format!("{}: {err}", path.as_ref().display()),
    })?;
    Self::parse(&text)
  }

  pub fn parse(text: &str) -> Result<Self, LoadError> {
    let mut launches = Vec::new();
    for (index, raw) in text.lines().enumerate() {
      let line = raw.trim();
      if line.is_empty() || line.starts_with("//") {
        continue;
      }
      launches.push(launch(line).map_err(|message| LoadError {
        line: index + 1,
        message,
      })?);
    }
    if launches.is_empty() {
      return Err(LoadError {
        line: 0,
        message: "a script has at least one launch".to_owned(),
      });
    }
    Ok(Self { launches })
  }

  pub fn launch(&self, index: usize) -> &[Step] {
    &self.launches[index.min(self.launches.len() - 1)]
  }

  /// The number of script lines.
  pub fn launches(&self) -> usize {
    self.launches.len()
  }
}

fn launch(line: &str) -> Result<Vec<Step>, String> {
  let items: Vec<Map<String, Value>> =
    serde_json::from_str(line).map_err(|err| format!("a launch is a JSON array of step objects: {err}"))?;
  let steps = items.iter().map(step).collect::<Result<Vec<_>, _>>()?;
  match steps.iter().position(Step::ends) {
    Some(end) if end + 1 == steps.len() => Ok(steps),
    Some(_) => Err("`result`, `exit` and `hang` end a launch; nothing follows them".to_owned()),
    None => Err("a launch ends with `result`, `exit` or `hang`".to_owned()),
  }
}

impl Step {
  fn ends(&self) -> bool {
    matches!(self, Self::Result(_) | Self::Exit(_) | Self::Hang)
  }
}

fn step(object: &Map<String, Value>) -> Result<Step, String> {
  let [(key, value)] = object.iter().collect::<Vec<_>>()[..] else {
    return Err("a step has exactly one key".to_owned());
  };
  let number = || value.as_u64().ok_or_else(|| format!("`{key}` takes a number"));
  Ok(match key.as_str() {
    "result" => Step::Result(decode_exact(value, "SsoResult")?),
    "stdout" => Step::Stdout(value.clone()),
    "stderr" => Step::Stderr(value.as_str().ok_or("`stderr` takes a string")?.to_owned()),
    "sleepMs" => Step::Sleep(Duration::from_millis(number()?)),
    "ignore" => match value.as_str() {
      Some("eof") => Step::Ignore(Ignore::Eof),
      Some("sigterm") => Step::Ignore(Ignore::Sigterm),
      _ => return Err("`ignore` takes \"eof\" or \"sigterm\"".to_owned()),
    },
    "exit" => Step::Exit(
      number()?
        .try_into()
        .ok()
        .filter(|code| (0..=255).contains(code))
        .ok_or("`exit` takes a code from 0 to 255")?,
    ),
    "hang" if value == &Value::Bool(true) => Step::Hang,
    "hang" => return Err("`hang` takes true".to_owned()),
    other => return Err(format!("unknown step `{other}`")),
  })
}

/// One line of the helper's record file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SsoRecord {
  /// The helper read its request line, or failed to, and starts the script of `launch`.
  Start {
    launch: usize,
    pid: u32,
    pgid: Option<u32>,
    /// The request line as sent, when it was JSON.
    request: Option<Value>,
    /// Why the request fails the contract; the helper then ends with `failed{internal}`.
    request_error: Option<String>,
    /// The `WEBKIT_*`, `LIBGL_*` and `GDK_BACKEND` variables it was started with.
    env: BTreeMap<String, String>,
  },
  /// Stdin reached EOF.
  Eof { launch: usize },
}

pub fn read_records(path: impl AsRef<Path>) -> std::io::Result<Vec<SsoRecord>> {
  let text = match std::fs::read_to_string(path) {
    Ok(text) => text,
    Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
    Err(err) => return Err(err),
  };
  text
    .lines()
    .map(|line| serde_json::from_str(line).map_err(std::io::Error::other))
    .collect()
}

pub fn append_record(path: impl AsRef<Path>, record: &SsoRecord) -> std::io::Result<()> {
  let mut line = serde_json::to_vec(record).map_err(std::io::Error::other)?;
  line.push(b'\n');
  std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(path)?
    .write_all(&line)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn launches_repeat_the_last_line() {
    let script = Script::parse(
      "// two launches\n[{\"result\":{\"result\":\"cancelled\"}}]\n\n[{\"stderr\":\"x\"},{\"hang\":true}]\n",
    )
    .unwrap();
    assert_eq!(script.launch(0), &[Step::Result(SsoResult::Cancelled)]);
    assert_eq!(script.launch(1), &[Step::Stderr("x".to_owned()), Step::Hang]);
    assert_eq!(script.launch(7), script.launch(1));
    assert_eq!(script.launches(), 2);
  }

  #[test]
  fn launches_are_checked() {
    let error = |text: &str| Script::parse(text).expect_err("must not parse").message;
    assert!(error("").contains("at least one"));
    assert!(error("[{\"stdout\":{}}]").contains("ends with"));
    assert!(error("[{\"result\":{\"result\":\"done\"}}]").contains("SsoResult"));
    assert!(
      error("[{\"result\":{\"result\":\"failed\",\"failure\":{\"kind\":{\"code\":\"internal\",\"server\":\"x\"},\"detail\":\"d\"}}}]")
        .contains("unknown key `failure.kind.server`")
    );
    assert!(error("[{\"exit\":0},{\"stderr\":\"late\"}]").contains("nothing follows"));
    assert!(error("[{\"exit\":256}]").contains("0 to 255"));
    assert!(error("[{\"ignore\":\"sigint\"},{\"exit\":0}]").contains("ignore"));
    assert!(error("[{\"exit\":0,\"hang\":true}]").contains("exactly one key"));
    assert!(error("[{\"crash\":true}]").contains("unknown step"));
  }

  #[test]
  fn records_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("records.jsonl");
    assert_eq!(read_records(&path).unwrap(), Vec::new());
    let start = SsoRecord::Start {
      launch: 0,
      pid: 1,
      pgid: Some(1),
      request: Some(serde_json::json!({"v": 1})),
      request_error: None,
      env: BTreeMap::new(),
    };
    append_record(&path, &start).unwrap();
    append_record(&path, &SsoRecord::Eof { launch: 0 }).unwrap();
    assert_eq!(read_records(&path).unwrap(), vec![start, SsoRecord::Eof { launch: 0 }]);
  }
}
