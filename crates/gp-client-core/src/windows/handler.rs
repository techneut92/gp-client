//! The `globalprotectcallback:` links on Windows, which a sign-in in the browser ends with. GP Client has them
//! only while a sign-in waits for one, and only when no other program opens them: a registration of the user goes
//! before that of the machine, so it would take them away from the official client.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;
use std::ptr::null;

use windows_registry::{CURRENT_USER, Key};
use windows_sys::Win32::Foundation::ERROR_NO_ASSOCIATION;
use windows_sys::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID, AssocQueryStringW};

use crate::session::snapshot::HandlerStatus;

const COMMAND: &str = r"shell\open\command";
/// Tells our registration from that of another program.
const NAME: &str = "URL:GP Client sign-in";

/// The links, and how one starts this program.
#[derive(Debug, Clone)]
pub(crate) struct Links {
  pub scheme: String,
  /// What follows the program in the command; `%1` is the link.
  pub arguments: String,
}

impl Links {
  pub fn of_a_sign_in() -> Self {
    Self {
      scheme: "globalprotectcallback".to_owned(),
      arguments: r#""%1""#.to_owned(),
    }
  }

  fn key(&self) -> String {
    format!(r"Software\Classes\{}", self.scheme)
  }

  /// Registers the links; `false` when another program has them.
  fn take(&self) -> Result<bool> {
    // What a GP Client that was killed left behind.
    self.let_go()?;
    if has_a_program(&self.scheme) {
      return Ok(false);
    }
    let command = command(&std::env::current_exe()?, &self.arguments)?;
    let key = create(CURRENT_USER, &self.key())?;
    key.set_string("", NAME)?;
    key.set_string("URL Protocol", "")?;
    create(&key, COMMAND)?.set_string("", command)?;
    Ok(true)
  }

  /// Removes the registration when it is ours.
  fn let_go(&self) -> Result<()> {
    match CURRENT_USER.open(self.key()) {
      Ok(key) if key.get_string("").is_ok_and(|name| name == NAME) => Ok(CURRENT_USER.remove_tree(self.key())?),
      _ => Ok(()),
    }
  }
}

/// A key that is gone at the next sign-in to Windows, whatever became of this program.
fn create(parent: &Key, path: &str) -> windows_registry::Result<Key> {
  parent.options().read().write().create().volatile().open(path)
}

fn command(exe: &Path, arguments: &str) -> Result<String> {
  let exe = exe
    .to_str()
    .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "the path of the program is not Unicode"))?;
  Ok(format!("\"{exe}\" {arguments}"))
}

/// Whether a program is registered for the links of `scheme`, for all users or this one, or chosen by the user. One that
/// is registered in part, or is gone from the disk, counts too.
#[expect(unsafe_code, reason = "AssocQueryStringW")]
fn has_a_program(scheme: &str) -> bool {
  const NONE: i32 = (0x8007_0000 | ERROR_NO_ASSOCIATION).cast_signed();
  let scheme: Vec<u16> = scheme.encode_utf16().chain(Some(0)).collect();
  let mut class = [0; 260];
  let mut length = class.len() as u32;
  // SAFETY: `scheme` ends in a zero, `class` and `length` are live locals, and `length` is the room in `class`.
  let status = unsafe {
    AssocQueryStringW(
      ASSOCF_IS_PROTOCOL,
      ASSOCSTR_PROGID,
      scheme.as_ptr(),
      null(),
      class.as_mut_ptr(),
      &raw mut length,
    )
  };
  status != NONE
}

/// Of these only `links` counts on Windows.
#[expect(dead_code, reason = "the caller fills them for both systems")]
pub(crate) struct HandlerEnv<'a> {
  pub flatpak: bool,
  pub current_desktop: &'a str,
  pub config_dir: Option<&'a Path>,
  /// `None` registers nothing: the user pastes the link.
  pub links: Option<&'a Links>,
}

/// Lets go of the links at the end of the wait.
pub(crate) struct WhileWaiting<'a>(pub Option<&'a Links>);

impl Drop for WhileWaiting<'_> {
  fn drop(&mut self) {
    if let Some(Err(e)) = self.0.map(Links::let_go) {
      tracing::warn!("the sign-in links stay registered: {e}");
    }
  }
}

/// Makes GP Client the program of the links. Without a registration the user can still paste the link, so a failure is
/// only logged.
pub(crate) async fn register(env: &HandlerEnv<'_>) -> HandlerStatus {
  match env.links.map_or(Ok(true), Links::take) {
    Ok(true) => HandlerStatus::Registered,
    Ok(false) => {
      tracing::info!("the sign-in links stay with the other program that has them");
      HandlerStatus::OtherProgram
    }
    Err(e) => {
      tracing::warn!("the sign-in links are not registered: {e}");
      HandlerStatus::Registered
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A scheme of a test's own, whose key goes at its end.
  struct Test(Links);

  impl Test {
    fn new() -> Self {
      Self(Links {
        scheme: format!("gp-client-test.{}", uuid::Uuid::new_v4()),
        ..Links::of_a_sign_in()
      })
    }

    /// Registers the links as a program at `exe` that names them `name`.
    fn registered_by(&self, name: &str, exe: &Path) {
      let key = create(CURRENT_USER, &self.0.key()).unwrap();
      key.set_string("", name).unwrap();
      key.set_string("URL Protocol", "").unwrap();
      let command = command(exe, r#""%1""#).unwrap();
      create(&key, COMMAND).unwrap().set_string("", command).unwrap();
    }

    fn command(&self) -> Option<String> {
      let key = CURRENT_USER.open(format!(r"{}\{COMMAND}", self.0.key())).ok()?;
      key.get_string("").ok()
    }

    fn exists(&self) -> bool {
      CURRENT_USER.open(self.0.key()).is_ok()
    }
  }

  impl Drop for Test {
    fn drop(&mut self) {
      let _ = CURRENT_USER.remove_tree(self.0.key());
    }
  }

  fn ours() -> String {
    command(&std::env::current_exe().unwrap(), r#""%1""#).unwrap()
  }

  #[test]
  fn links_that_nobody_has_are_ours_for_the_wait() {
    let test = Test::new();
    assert!(!has_a_program(&test.0.scheme));
    {
      let _waiting = WhileWaiting(Some(&test.0));
      assert!(test.0.take().unwrap());
      assert_eq!(test.command(), Some(ours()));
      assert!(has_a_program(&test.0.scheme));
    }
    assert!(!test.exists());
    assert!(!has_a_program(&test.0.scheme));
  }

  /// Also when its program is gone from the disk.
  #[test]
  fn links_of_another_program_stay_as_they_are() {
    for exe in [std::env::current_exe().unwrap(), r"C:\gone\other.exe".into()] {
      let test = Test::new();
      test.registered_by("URL:Another program", &exe);
      let before = test.command();
      {
        let _waiting = WhileWaiting(Some(&test.0));
        assert!(!test.0.take().unwrap());
        assert_eq!(test.command(), before);
      }
      assert_eq!(test.command(), before);
    }
  }

  #[test]
  fn links_that_another_program_registered_in_part_are_not_completed() {
    let test = Test::new();
    create(CURRENT_USER, &test.0.key()).unwrap();
    assert!(!test.0.take().unwrap());
    test.0.let_go().unwrap();
    assert!(test.exists());
    assert_eq!(test.command(), None);
  }

  #[test]
  fn what_a_killed_gp_client_left_is_replaced() {
    let test = Test::new();
    test.registered_by(NAME, Path::new(r"C:\gone\gp-client.exe"));
    assert!(test.0.take().unwrap());
    assert_eq!(test.command(), Some(ours()));
    test.0.let_go().unwrap();
    assert!(!test.exists());
  }
}
