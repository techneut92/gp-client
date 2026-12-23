//! "Run at system startup" on Windows: a value under the user's own `Run` key, which holds the command that
//! starts the app at sign-in. Off in the task manager stays off: Windows keeps that choice beside the value.

use std::io::{Error, ErrorKind};
use std::path::Path;

use windows_registry::CURRENT_USER;

pub(crate) const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "GP Client";
/// Windows runs no longer command from this key.
const LONGEST: usize = 260;

fn command(exe: &Path, minimized: bool) -> std::io::Result<String> {
  let exe = exe
    .to_str()
    .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "the path of the program is not Unicode"))?;
  let command = format!("\"{exe}\"{}", if minimized { " --hidden" } else { "" });
  if command.encode_utf16().count() > LONGEST {
    return Err(Error::new(
      ErrorKind::InvalidInput,
      "the path of the program is too long to start at sign-in",
    ));
  }
  Ok(command)
}

/// Writes or removes the value under `key` of the user; an unchanged value is not rewritten.
pub(crate) fn apply(key: &str, enabled: bool, minimized: bool) -> std::io::Result<()> {
  // It would start from its build folder at each sign-in.
  if cfg!(debug_assertions) && key == RUN_KEY {
    tracing::info!("a debug build does not change what starts at sign-in");
    return Ok(());
  }
  let key = CURRENT_USER.create(key)?;
  if !enabled {
    return match key.remove_value(VALUE).map_err(Error::from) {
      Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
      _ => Ok(()),
    };
  }
  let command = command(&std::env::current_exe()?, minimized)?;
  if key.get_string(VALUE).is_ok_and(|current| current == command) {
    return Ok(());
  }
  Ok(key.set_string(VALUE, command)?)
}

/// A key of its own for a test, removed at its end.
#[cfg(test)]
pub(crate) struct TestKey(pub String);

#[cfg(test)]
impl TestKey {
  pub fn new() -> Self {
    Self(format!(r"Software\GPClientTest-{}", uuid::Uuid::new_v4()))
  }

  pub fn value(&self) -> Option<String> {
    CURRENT_USER.open(&self.0).ok()?.get_string(VALUE).ok()
  }
}

#[cfg(test)]
impl Drop for TestKey {
  fn drop(&mut self) {
    let _ = CURRENT_USER.remove_tree(&self.0);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_command_is_quoted_and_starts_hidden_only_when_minimized() {
    let exe = Path::new(r"C:\Program Files\GP Client\gp-client.exe");
    assert_eq!(
      command(exe, false).unwrap(),
      r#""C:\Program Files\GP Client\gp-client.exe""#
    );
    assert_eq!(
      command(exe, true).unwrap(),
      r#""C:\Program Files\GP Client\gp-client.exe" --hidden"#
    );
    let exe = |length: usize| "x".repeat(length);
    assert!(command(Path::new(&exe(LONGEST - 2)), false).is_ok());
    assert!(command(Path::new(&exe(LONGEST - 1)), false).is_err());
    assert!(command(Path::new(&exe(LONGEST - 2)), true).is_err());
  }

  #[test]
  fn the_value_follows_the_settings() {
    let key = TestKey::new();
    apply(&key.0, false, false).unwrap();
    assert_eq!(key.value(), None);
    apply(&key.0, true, false).unwrap();
    let shown = key.value().unwrap();
    assert!(shown.starts_with('"') && shown.ends_with(".exe\""), "{shown}");
    apply(&key.0, true, true).unwrap();
    assert_eq!(key.value().unwrap(), format!("{shown} --hidden"));
    apply(&key.0, false, true).unwrap();
    assert_eq!(key.value(), None);
  }

  /// This build is a debug build in every test run, and must leave the real key alone.
  #[cfg(debug_assertions)]
  #[test]
  fn a_debug_build_leaves_the_key_of_the_system_alone() {
    let value = || {
      let key = CURRENT_USER.open(RUN_KEY).ok()?;
      key.get_string(VALUE).ok()
    };
    let before = value();
    apply(RUN_KEY, before.is_none(), true).unwrap();
    assert_eq!(value(), before);
  }
}
