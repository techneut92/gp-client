//! Starts a program with the rights of an administrator.

use std::io::{Error, ErrorKind, Result};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Com::{
  COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
  SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::single_instance::wide;

/// Runs `program` with `arguments` and without a window, once the user agreed, and gives its exit code. Blocking. The
/// user's refusal is `ERROR_CANCELLED`.
pub(crate) fn run(program: &Path, arguments: &str) -> Result<i32> {
  // The shell wants COM in a mode that a thread keeps, so it gets a thread of its own.
  let started = std::thread::scope(|scope| scope.spawn(|| start(program, arguments)).join());
  exit_code(&started.unwrap_or_else(|_| Err(Error::other("the start of the program panicked")))?)
}

#[expect(unsafe_code, reason = "COM and the shell")]
fn start(program: &Path, arguments: &str) -> Result<OwnedHandle> {
  let program: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
  let (verb, arguments) = (wide("runas"), wide(arguments));
  let mut info = SHELLEXECUTEINFOW {
    cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
    // `NOASYNC` since this thread has no message loop.
    fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
    lpVerb: verb.as_ptr(),
    lpFile: program.as_ptr(),
    lpParameters: arguments.as_ptr(),
    nShow: SW_HIDE,
    ..Default::default()
  };
  let mode = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
  // SAFETY: this thread is new, and what succeeds here is undone below.
  let initialized = unsafe { CoInitializeEx(null(), mode) };
  if initialized < 0 {
    return Err(Error::other(format!("COM does not start: {initialized:#x}")));
  }
  // SAFETY: the size is that of the structure, and its strings end in a zero and outlive the call.
  let started = match unsafe { ShellExecuteExW(&raw mut info) } {
    0 => Err(Error::last_os_error()),
    _ => Ok(()),
  };
  // SAFETY: undoes the call above.
  unsafe { CoUninitialize() };
  started?;
  if info.hProcess.is_null() {
    return Err(Error::new(ErrorKind::NotFound, "Windows gave no process"));
  }
  // SAFETY: the shell gave this handle to the caller, who closes it.
  Ok(unsafe { OwnedHandle::from_raw_handle(info.hProcess) })
}

#[expect(unsafe_code, reason = "waits for a process")]
fn exit_code(process: &OwnedHandle) -> Result<i32> {
  // SAFETY: the handle is open for as long as `process` lives.
  if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
    return Err(Error::last_os_error());
  }
  let mut code = 0;
  // SAFETY: as above, and the result is a live local.
  if unsafe { GetExitCodeProcess(process.as_raw_handle(), &raw mut code) } == 0 {
    return Err(Error::last_os_error());
  }
  Ok(code.cast_signed())
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::*;

  /// Where these tests run nobody is asked: the runner has the rights already.
  #[test]
  fn a_program_runs_with_its_arguments_and_gives_its_exit_code() {
    let cmd = PathBuf::from(std::env::var_os("ComSpec").expect("Windows names it"));
    for code in [0, 3] {
      assert_eq!(run(&cmd, &format!("/c exit {code}")).unwrap(), code);
    }
  }

  #[test]
  fn a_program_that_is_not_there_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let error = run(&folder.path().join("no program.exe"), "update").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
  }
}
