//! The sign-in helper with all that it starts, such as the processes of the browser engine: a job in the place of the
//! process group of Linux.

use std::io::{Error, ErrorKind, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;

use tokio::process::Child;
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject};

/// Without a limit that ends it when this handle closes: what outlives the helper may still write its cookies.
pub(crate) type GroupId = OwnedHandle;

/// The helper and what it starts from now on. It starts nothing before it has its request.
pub(crate) fn group_of(helper: &Child) -> Option<GroupId> {
  job_of(helper)
    .inspect_err(|e| tracing::debug!("the sign-in helper has no job: {e}"))
    .ok()
}

#[expect(unsafe_code, reason = "job objects")]
fn job_of(helper: &Child) -> Result<OwnedHandle> {
  let process = helper
    .raw_handle()
    .ok_or_else(|| Error::new(ErrorKind::NotFound, "the helper has ended"))?;
  // SAFETY: both arguments may be null: a job without a name, for this process only.
  let job = unsafe { CreateJobObjectW(null(), null()) };
  if job.is_null() {
    return Err(Error::last_os_error());
  }
  // SAFETY: the call above made this handle, and nothing else owns it.
  let job = unsafe { OwnedHandle::from_raw_handle(job) };
  // SAFETY: `job` and `helper` keep both handles open for the call.
  if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
    return Err(Error::last_os_error());
  }
  Ok(job)
}

#[expect(unsafe_code, reason = "job objects")]
pub(crate) fn kill_group(job: &GroupId) {
  /// What a shell reports for a killed process, which is no exit code of the helper itself.
  const KILLED: u32 = 137;
  // SAFETY: `job` keeps its handle open for the call.
  if unsafe { TerminateJobObject(job.as_raw_handle(), KILLED) } == 0 {
    tracing::warn!("the sign-in helper was not killed: {}", Error::last_os_error());
  }
}

#[cfg(test)]
mod tests {
  use std::io::Read;
  use std::net::{TcpListener, TcpStream};
  use std::process::Stdio;
  use std::time::{Duration, Instant};

  use tokio::process::Command;
  use tokio_util::sync::CancellationToken;

  use super::super::helper::{CANCEL_GRACE, Ended, OneHelper, run, test_request};

  const ROLE: &str = "GP_CORE_TEST_HELPER";
  const ADDRESS: &str = "GP_CORE_TEST_ADDRESS";

  fn this_test(role: &str) -> std::process::Command {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", &format!("{module}::a_helper"), "--nocapture"]);
    command.env(ROLE, role);
    command
  }

  /// No test: a helper that starts a process of its own once it has its request, and that process.
  #[test]
  #[expect(clippy::zombie_processes, reason = "a helper can end before what it started")]
  fn a_helper() {
    let Ok(role) = std::env::var(ROLE) else {
      return;
    };
    if role == "child" {
      let mut test = TcpStream::connect(std::env::var(ADDRESS).unwrap()).unwrap();
      let _ = test.read(&mut [0]);
      return;
    }
    std::io::stdin().read_line(&mut String::new()).unwrap();
    this_test("child").stdin(Stdio::null()).spawn().unwrap();
    if role == "ends" {
      std::process::exit(3);
    }
    std::thread::sleep(Duration::from_secs(60));
  }

  fn helper(role: &str, listener: &TcpListener) -> Command {
    let mut command = this_test(role);
    command.env(ADDRESS, listener.local_addr().unwrap().to_string());
    command.into()
  }

  /// The connection of the process that the helper started, which lasts as long as that process.
  async fn child_of_the_helper(listener: TcpListener) -> TcpStream {
    let accepted = tokio::task::spawn_blocking(move || listener.accept());
    let (stream, _) = accepted.await.unwrap().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    stream
  }

  fn runs(mut child: &TcpStream) -> bool {
    matches!(child.read(&mut [0]), Err(e) if e.kind() == std::io::ErrorKind::TimedOut)
  }

  #[tokio::test]
  async fn a_cancel_kills_a_helper_that_ignores_it_with_what_it_started() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (command, cancel) = (helper("waits", &listener), CancellationToken::new());
    let running = tokio::spawn({
      let cancel = cancel.clone();
      async move { run(command, &test_request(), &cancel, &OneHelper::default(), false).await }
    });
    let child = child_of_the_helper(listener).await;
    assert!(runs(&child));
    let start = Instant::now();
    cancel.cancel();
    let ended = running.await.unwrap();
    assert!(matches!(ended, (Ended::Cancelled, Some(137))), "{ended:?}");
    assert!(start.elapsed() >= CANCEL_GRACE, "{:?}", start.elapsed());
    assert!(!runs(&child));
  }

  #[tokio::test]
  async fn a_run_that_is_dropped_kills_them_too() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let command = helper("waits", &listener);
    let running = tokio::spawn(async move {
      run(
        command,
        &test_request(),
        &CancellationToken::new(),
        &OneHelper::default(),
        false,
      )
      .await
    });
    let child = child_of_the_helper(listener).await;
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    assert!(!runs(&child));
  }

  #[tokio::test]
  async fn what_outlives_a_helper_that_ended_goes_on() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let command = helper("ends", &listener);
    let ended = run(
      command,
      &test_request(),
      &CancellationToken::new(),
      &OneHelper::default(),
      false,
    )
    .await;
    assert!(matches!(ended, (Ended::Abnormal(_), Some(3))), "{ended:?}");
    assert!(runs(&child_of_the_helper(listener).await));
  }
}
