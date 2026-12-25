//! What the window needs of WebView2 beside its events: its version, its environment, a view, and the values that its
//! getters hand over.

use std::cell::Cell;
use std::io::ErrorKind;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
  CreateCoreWebView2EnvironmentWithOptions, GetAvailableCoreWebView2BrowserVersionString, ICoreWebView2Controller,
  ICoreWebView2Environment, ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions,
};
use webview2_com::{
  CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
  CreateCoreWebView2EnvironmentCompletedHandler, take_pwstr,
};
use windows::Win32::Foundation::{ERROR_BUSY, ERROR_INVALID_STATE, ERROR_TIMEOUT, HWND};
use windows::core::{Error, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Result};

use super::frame;

/// How long WebView2 may take for one step before the sign-in fails: its processes start here.
const START_BOUND: Duration = Duration::from_secs(30);
/// How long the processes of an earlier sign-in may take to give the data folder free.
const FOLDER_BOUND: Duration = Duration::from_secs(10);
/// The logins that a server or a proxy can ask for, each of which takes a name and a password. WebView2 also knows NTLM
/// and Negotiate, which it answers with the account of Windows without a question, or lets Windows ask for the smart card.
const LOGINS: [&str; 2] = ["basic", "digest"];

/// A call of WebView2.
macro_rules! com {
  ($call:expr) => {{
    #[expect(unsafe_code, reason = "every method of a COM interface is an unsafe function")]
    // SAFETY: each interface pointer holds a reference and stays on the thread of the window, which made it. Text goes
    // in as a string that lives until the call returns, and a result goes to a local of the type that the method names.
    let result = unsafe { $call };
    result
  }};
}
pub(super) use com;

/// What a getter hands over, or the default when it fails.
pub fn value<T: Default>(get: impl FnOnce(*mut T) -> Result<()>) -> T {
  let mut value = T::default();
  match get(&raw mut value) {
    Ok(()) => value,
    Err(_) => T::default(),
  }
}

/// Text that a getter hands over, or none when it fails.
pub fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
  let mut value = PWSTR::null();
  match get(&raw mut value) {
    Ok(()) => take_pwstr(value),
    Err(_) => String::new(),
  }
}

/// The version of the WebView2 on this computer.
pub fn version() -> Option<String> {
  let version = com!(text(|out| GetAvailableCoreWebView2BrowserVersionString(
    PCWSTR::null(),
    out
  )));
  (!version.is_empty()).then_some(version)
}

/// Runs the message loop until what `start` began has called back with its result.
pub fn wait<T: 'static>(limit: Duration, start: impl FnOnce(Box<dyn FnOnce(T)>) -> Result<()>) -> Result<T> {
  let slot = Rc::new(Cell::new(None));
  let answer = Rc::clone(&slot);
  start(Box::new(move |result| answer.set(Some(result))))?;
  frame::pump_until(limit, || slot.take()).ok_or_else(|| HRESULT::from_win32(ERROR_TIMEOUT.0).into())
}

/// Whether `challenge`, as a server sent it, is for a login of [`LOGINS`]. Windows opens a dialog of its own for another
/// one.
pub fn wants_a_password(challenge: &str) -> bool {
  let kind = challenge.split_ascii_whitespace().next().unwrap_or_default();
  LOGINS.iter().any(|login| login.eq_ignore_ascii_case(kind))
}

/// Leaves WebView2 no other login than [`LOGINS`]. It has no function or argument for this, only a setting in the file that
/// its processes read when they start and write again with what else they keep there.
fn limit_logins(folder: &Path) -> Result<()> {
  let folder = folder.join("EBWebView");
  let file = folder.join("Local State");
  let mut state = match std::fs::read(&file) {
    // WebView2 begins again with a file that it cannot read, so that is no loss here.
    Ok(text) => serde_json::from_slice(&text).unwrap_or_default(),
    Err(err) if err.kind() == ErrorKind::NotFound => serde_json::Map::new(),
    Err(err) => return Err(err.into()),
  };
  let logins = serde_json::Value::from(LOGINS.join(","));
  let auth = state.entry("auth").or_insert_with(|| serde_json::json!({}));
  if auth["schemes"] == logins {
    return Ok(());
  }
  auth["schemes"] = logins;
  std::fs::create_dir_all(&folder)?;
  let new = folder.join("Local State.new");
  std::fs::write(&new, serde_json::Value::from(state).to_string())?;
  Ok(std::fs::rename(new, file)?)
}

/// WebView2 with its data in `folder`, and a view from [`controller`]. The processes of the sign-in before this one can
/// still hold the folder with other arguments, which end by themselves.
pub fn start(
  folder: &Path,
  language: &str,
  arguments: &str,
  parent: HWND,
  private: bool,
) -> Result<(ICoreWebView2Environment, ICoreWebView2Controller)> {
  limit_logins(folder)?;
  let options = CoreWebView2EnvironmentOptions::default();
  com!(options.set_additional_browser_arguments(arguments.to_owned()));
  com!(options.set_language(language.to_owned()));
  let options: ICoreWebView2EnvironmentOptions = options.into();
  let folder = HSTRING::from(folder);
  let started = Instant::now();
  loop {
    let environment = wait(START_BOUND, |done| {
      let handler =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result: Result<()>, environment| {
          done(result.map(|()| environment));
          Ok(())
        }));
      com!(CreateCoreWebView2EnvironmentWithOptions(
        PCWSTR::null(),
        &folder,
        &options,
        &handler
      ))
    });
    let made = environment
      .and_then(|environment| environment)
      .and_then(|environment| environment.ok_or_else(missing))
      .and_then(|environment| Ok((environment.clone(), controller(&environment, parent, private)?)));
    let held = |code| {
      [ERROR_INVALID_STATE, ERROR_BUSY]
        .map(|held| HRESULT::from_win32(held.0))
        .contains(&code)
    };
    match made {
      Err(err) if held(err.code()) && started.elapsed() < FOLDER_BOUND => {
        frame::pump_until(Duration::from_millis(100), || None::<()>);
      }
      made => return made,
    }
  }
}

fn missing() -> Error {
  HRESULT::from_win32(ERROR_INVALID_STATE.0).into()
}

/// A view in `parent`. A private one keeps its cookies, its cache and the data of sites in memory.
pub fn controller(
  environment: &ICoreWebView2Environment,
  parent: HWND,
  private: bool,
) -> Result<ICoreWebView2Controller> {
  let environment: ICoreWebView2Environment10 = environment.cast()?;
  let options = com!(environment.CreateCoreWebView2ControllerOptions())?;
  com!(options.SetIsInPrivateModeEnabled(private))?;
  let created = wait(START_BOUND, |done| {
    let handler =
      CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result: Result<()>, controller| {
        done(result.map(|()| controller));
        Ok(())
      }));
    com!(environment.CreateCoreWebView2ControllerWithOptions(parent, &options, &handler))
  });
  created??.ok_or_else(missing)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_a_password_is_asked_for() {
    for challenge in ["Basic realm=\"IdP\"", "basic", "Digest realm=\"IdP\", nonce=\"1\""] {
      assert!(wants_a_password(challenge), "{challenge}");
    }
    for challenge in ["NTLM", "Negotiate", "Negotiate YII=", "Kerberos", "BasicX", ""] {
      assert!(!wants_a_password(challenge), "{challenge}");
    }
  }

  /// The file also holds the key of the cookies.
  #[test]
  fn the_logins_are_limited_and_the_rest_of_the_file_stays() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("EBWebView/Local State");
    let after = |before: Option<&str>| {
      if let Some(before) = before {
        std::fs::write(&file, before).unwrap();
      }
      limit_logins(folder.path()).unwrap();
      serde_json::from_slice::<serde_json::Value>(&std::fs::read(&file).unwrap()).unwrap()
    };
    let limited = serde_json::json!({ "auth": { "schemes": "basic,digest" } });
    assert_eq!(after(None), limited);
    assert_eq!(after(Some("no JSON")), limited);
    assert_eq!(
      after(Some(
        r#"{"os_crypt":{"encrypted_key":"a"},"auth":{"schemes":"ntlm","x":1.5},"n":13411111111111111}"#
      )),
      serde_json::json!({
        "os_crypt": { "encrypted_key": "a" },
        "auth": { "schemes": "basic,digest", "x": 1.5 },
        "n": 13_411_111_111_111_111_u64,
      })
    );
    assert_eq!(std::fs::read_dir(folder.path().join("EBWebView")).unwrap().count(), 1);
  }
}
