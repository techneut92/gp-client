//! What the service manager of Windows knows of a service. Each user of this machine may ask it.

use std::io::Error;
use std::ptr::null;

use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;
use windows_sys::Win32::System::Services::{
  CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_HANDLE, SC_MANAGER_CONNECT,
  SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_STATUS_PROCESS,
};

use crate::single_instance::{is, wide};

struct Handle(SC_HANDLE);

impl Handle {
  /// `handle` is what a call just returned.
  fn new(handle: SC_HANDLE) -> std::io::Result<Self> {
    if handle.is_null() {
      return Err(Error::last_os_error());
    }
    Ok(Self(handle))
  }
}

impl Drop for Handle {
  #[expect(unsafe_code, reason = "CloseServiceHandle")]
  fn drop(&mut self) {
    // SAFETY: the handle is not null, came from the service manager, and is closed once.
    unsafe { CloseServiceHandle(self.0) };
  }
}

/// The process of the service `name`; `None` when it does not run or is not installed.
#[expect(unsafe_code, reason = "the service manager")]
pub(crate) fn process_of(name: &str) -> std::io::Result<Option<u32>> {
  // SAFETY: null stands for this machine and for the one database that it has.
  let manager = Handle::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) })?;
  // SAFETY: the manager is open, and the name ends in a zero and outlives the call.
  let service = Handle::new(unsafe { OpenServiceW(manager.0, wide(name).as_ptr(), SERVICE_QUERY_STATUS) });
  let service = match service {
    Err(e) if is(&e, ERROR_SERVICE_DOES_NOT_EXIST) => return Ok(None),
    service => service?,
  };
  let mut status = SERVICE_STATUS_PROCESS::default();
  let mut needed = 0;
  // SAFETY: the service is open, `status` is the structure that this level fills and the size is its own, and
  // both results are live locals.
  let ok = unsafe {
    QueryServiceStatusEx(
      service.0,
      SC_STATUS_PROCESS_INFO,
      (&raw mut status).cast(),
      size_of_val(&status) as u32,
      &raw mut needed,
    )
  };
  if ok == 0 {
    return Err(Error::last_os_error());
  }
  Ok((status.dwProcessId != 0).then_some(status.dwProcessId))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// `RpcSs` runs on every Windows.
  #[test]
  fn a_service_that_runs_has_a_process_and_one_that_is_not_there_has_none() {
    let process = process_of("RpcSs").unwrap().expect("it runs");
    assert_ne!(process, std::process::id());
    assert_eq!(process_of("RpcSs").unwrap(), Some(process));
    let nobody = format!("gp-client-test.{}", uuid::Uuid::new_v4());
    assert_eq!(process_of(&nobody).unwrap(), None);
  }
}
