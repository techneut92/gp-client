//! The programs that an update runs, the installer of this app and the service: an update downloads one, compares it
//! with `SHA256SUMS` and runs it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Foundation::ERROR_CANCELLED;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::single_instance::is;
use crate::system::{InstallOutcome, SelfUpdateOutcome};

/// What the installer ends with when it replaced no file. Its user stopped it, also with 7 on the page that asks to
/// close this app, or refused it the rights of an administrator, or it said itself why it could not go on.
const NOTHING_DONE: [i32; 3] = [1, 2, 7];
/// What the service ends with when its update failed and left no service running.
const NO_SERVICE: i32 = 3;

/// Why a program gave no exit code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotRun {
  ChecksumMismatch,
  /// The user refused it the rights of an administrator.
  Refused,
  /// It would end a connection that its user began after they agreed to the update.
  ConnectionBegan,
  Failed(String),
}

impl From<io::Error> for NotRun {
  fn from(error: io::Error) -> Self {
    if is(&error, ERROR_CANCELLED) {
      Self::Refused
    } else {
      Self::Failed(error.to_string())
    }
  }
}

/// Compares `program` with `sum`, puts it into `folder` as `name` and gives its path to `start`, which waits for its
/// end and gives its exit code.
pub(crate) fn run(
  folder: &Path,
  name: &str,
  program: &[u8],
  sum: &str,
  start: impl FnOnce(&Path) -> Result<i32, NotRun>,
) -> Result<i32, NotRun> {
  if sha256(program).as_deref() != Some(sum) {
    return Err(NotRun::ChecksumMismatch);
  }
  clear(folder);
  let path = folder.join(name);
  let ended = match place(&path, program) {
    Ok(_held) => start(&path),
    Err(e) => Err(e.into()),
  };
  clear(folder);
  ended
}

/// Of the installer of this app. It asks for the rights that it needs, and closes this app before it replaces a file.
pub(crate) fn self_update_outcome(ended: Result<i32, NotRun>) -> SelfUpdateOutcome {
  match ended {
    Ok(0) => SelfUpdateOutcome::Installed,
    Ok(code) if NOTHING_DONE.contains(&code) => SelfUpdateOutcome::Cancelled,
    Err(NotRun::Refused | NotRun::ConnectionBegan) => SelfUpdateOutcome::Cancelled,
    Err(NotRun::ChecksumMismatch) => SelfUpdateOutcome::ChecksumMismatch,
    Ok(code) => SelfUpdateOutcome::Failed {
      detail: format!("the installer ended with {code}"),
    },
    Err(NotRun::Failed(detail)) => SelfUpdateOutcome::Failed { detail },
  }
}

/// Of `gpservice update`.
pub(crate) fn install_outcome(ended: Result<i32, NotRun>) -> InstallOutcome {
  match ended {
    Ok(0) => InstallOutcome::Installed { reboot: false },
    Ok(NO_SERVICE) => InstallOutcome::NotRunning,
    Err(NotRun::Refused) => InstallOutcome::Cancelled,
    Err(NotRun::ConnectionBegan) => InstallOutcome::ConnectionBegan,
    Err(NotRun::ChecksumMismatch) => InstallOutcome::ChecksumMismatch,
    Ok(code) => InstallOutcome::Failed {
      detail: format!("gpservice update ended with {code}"),
    },
    Err(NotRun::Failed(detail)) => InstallOutcome::Failed { detail },
  }
}

/// Removes what an earlier update left: the installer closes the app and is still there when it opens it again, so its
/// own file goes at the start after that one.
pub(crate) fn clear(folder: &Path) {
  if let Err(e) = fs::remove_dir_all(folder)
    && e.kind() != io::ErrorKind::NotFound
  {
    tracing::info!("the folder of the updates stays: {e}");
  }
}

/// Writes the program. While the file that this gives is open no other user can change, rename or remove it. A program
/// that already runs as this user can still get between, as it can with every installer that this user starts.
fn place(path: &Path, program: &[u8]) -> io::Result<File> {
  if let Some(folder) = path.parent() {
    fs::create_dir_all(folder)?;
  }
  fs::write(path, program)?;
  let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path)?;
  let mut there = Vec::with_capacity(program.len());
  file.read_to_end(&mut there)?;
  if there != program {
    return Err(io::Error::other("something changed the program on the disk"));
  }
  Ok(file)
}

/// The sum that `sums`, as `sha256sum` writes it, has for `name`.
pub(crate) fn listed(sums: &[u8], name: &str) -> Option<String> {
  String::from_utf8_lossy(sums).lines().find_map(|line| {
    let (sum, file) = line.split_once(' ')?;
    let file = file.strip_prefix([' ', '*']).unwrap_or(file);
    (file.trim_end() == name).then(|| sum.to_ascii_lowercase())
  })
}

#[expect(unsafe_code, reason = "calls CNG")]
pub(crate) fn sha256(data: &[u8]) -> Option<String> {
  let mut sum = [0u8; 32];
  let length = u32::try_from(data.len()).ok()?;
  // SAFETY: both buffers have the length that they say.
  let status = unsafe {
    BCryptHash(
      BCRYPT_SHA256_ALG_HANDLE,
      null(),
      0,
      data.as_ptr(),
      length,
      sum.as_mut_ptr(),
      sum.len() as u32,
    )
  };
  (status == 0).then(|| sum.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
  use super::*;

  const NAME: &str = "gp-client-9.9.9-x64-setup.exe";
  /// Of the text "installer", as `sha256sum` says it.
  const SUM: &str = "9c0d294c05fc1d88d698034609bb81c0c69196327594e4c69d2915c80fd9850c";

  #[test]
  fn a_program_with_another_sum_never_runs() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("updates");
    for sums in [format!("{}  {NAME}\n", "0".repeat(64)), format!("  {NAME}\n")] {
      let sum = listed(sums.as_bytes(), NAME).unwrap();
      let ended = run(&folder, NAME, b"installer", &sum, |_| panic!("it ran with {sums:?}"));
      assert_eq!(ended, Err(NotRun::ChecksumMismatch));
    }
    assert!(!folder.exists());
  }

  #[test]
  fn a_program_without_a_line_of_its_own_has_no_sum() {
    for sums in ["", &format!("{SUM}  another-{NAME}\n"), &format!("{SUM}\n")] {
      assert_eq!(listed(sums.as_bytes(), NAME), None, "{sums:?}");
    }
  }

  #[test]
  fn the_program_stays_as_it_was_checked_while_it_runs() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("updates");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("of-an-earlier-update"), "").unwrap();
    let sums = format!("{}  other\n{} *{NAME}\n", "0".repeat(64), SUM.to_uppercase());
    let sum = listed(sums.as_bytes(), NAME).unwrap();
    let cancelled = i32::try_from(ERROR_CANCELLED).unwrap();
    for (ends, expected) in [
      (Ok(0), Ok(0)),
      (Ok(4), Ok(4)),
      (Err(io::Error::from_raw_os_error(cancelled)), Err(NotRun::Refused)),
      (
        Err(io::Error::other("no start")),
        Err(NotRun::Failed("no start".into())),
      ),
    ] {
      let ended = run(&folder, NAME, b"installer", &sum, |path| {
        assert_eq!(fs::read(path).unwrap(), b"installer");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing beside it");
        assert!(fs::write(path, "another").is_err());
        assert!(fs::remove_file(path).is_err());
        assert!(fs::rename(&folder, root.path().join("moved")).is_err());
        Ok(ends?)
      });
      assert_eq!(ended, expected);
      assert!(!folder.exists(), "nothing stays behind");
    }
  }

  #[test]
  fn each_program_has_its_own_exit_codes() {
    use SelfUpdateOutcome as App;
    for (code, outcome) in [
      (0, App::Installed),
      (1, App::Cancelled),
      (2, App::Cancelled),
      (7, App::Cancelled),
      (
        4,
        App::Failed {
          detail: "the installer ended with 4".into(),
        },
      ),
    ] {
      assert_eq!(self_update_outcome(Ok(code)), outcome);
    }
    let failed = |code: i32| InstallOutcome::Failed {
      detail: format!("gpservice update ended with {code}"),
    };
    for (code, outcome) in [
      (0, InstallOutcome::Installed { reboot: false }),
      (1, failed(1)),
      (2, failed(2)),
      (3, InstallOutcome::NotRunning),
      (-1, failed(-1)),
    ] {
      assert_eq!(install_outcome(Ok(code)), outcome);
    }
  }

  #[test]
  fn a_program_that_did_not_run_has_the_same_outcome_for_both() {
    assert_eq!(self_update_outcome(Err(NotRun::Refused)), SelfUpdateOutcome::Cancelled);
    assert_eq!(install_outcome(Err(NotRun::Refused)), InstallOutcome::Cancelled);
    assert_eq!(
      (
        self_update_outcome(Err(NotRun::ChecksumMismatch)),
        install_outcome(Err(NotRun::ChecksumMismatch))
      ),
      (SelfUpdateOutcome::ChecksumMismatch, InstallOutcome::ChecksumMismatch)
    );
    let detail = "no network".to_owned();
    assert_eq!(
      install_outcome(Err(NotRun::Failed(detail.clone()))),
      InstallOutcome::Failed { detail }
    );
  }
}
