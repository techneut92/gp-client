//! What the window needs of WebView2 beside its events: its version, its environment, a view, and the values that its
//! getters hand over.

use std::cell::Cell;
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

/// WebView2 with its data in `folder`, and a view from [`controller`]. The processes of the sign-in before this one can
/// still hold the folder with other arguments, which end by themselves.
pub fn start(
  folder: &Path,
  language: &str,
  arguments: &str,
  parent: HWND,
  private: bool,
) -> Result<(ICoreWebView2Environment, ICoreWebView2Controller)> {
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
