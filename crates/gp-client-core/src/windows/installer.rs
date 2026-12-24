//! The installer of a newer version: an update downloads it, compares it with `SHA256SUMS` and runs it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::Path;
use std::ptr::null;

use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::system::SelfUpdateOutcome;

/// What the installer ends with when it replaced no file. Its user stopped it, also with 7 on the page that asks to
/// close this app, or refused it the rights of an administrator, or it said itself why it could not go on.
const NOTHING_DONE: [i32; 3] = [1, 2, 7];

/// Checks `installer`, puts it into `folder` as `name` and gives its path to `start`, which waits for its end. The
/// installer asks for the rights that it needs, and closes this app before it replaces a file.
pub(crate) fn run(
  folder: &Path,
  name: &str,
  installer: &[u8],
  sums: &[u8],
  start: impl FnOnce(&Path) -> io::Result<Option<i32>>,
) -> SelfUpdateOutcome {
  let failed = |detail: String| SelfUpdateOutcome::Failed { detail };
  let Some(sum) = listed(&String::from_utf8_lossy(sums), name) else {
    return failed(format!("SHA256SUMS does not have {name}"));
  };
  if sha256(installer).as_deref() != Some(sum.as_str()) {
    return SelfUpdateOutcome::ChecksumMismatch;
  }
  clear(folder);
  let path = folder.join(name);
  let ended = place(&path, installer).and_then(|_held| start(&path));
  clear(folder);
  match ended {
    Ok(Some(0)) => SelfUpdateOutcome::Installed,
    Ok(Some(code)) if NOTHING_DONE.contains(&code) => SelfUpdateOutcome::Cancelled,
    Ok(code) => failed(format!("the installer ended with {}", code.unwrap_or(-1))),
    Err(e) => failed(e.to_string()),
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

/// Writes the installer. While the file that this gives is open no other user can change, rename or remove it. A program
/// that already runs as this user can still get between, as it can with every installer that this user starts.
fn place(path: &Path, installer: &[u8]) -> io::Result<File> {
  if let Some(folder) = path.parent() {
    fs::create_dir_all(folder)?;
  }
  fs::write(path, installer)?;
  let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path)?;
  let mut there = Vec::with_capacity(installer.len());
  file.read_to_end(&mut there)?;
  if there != installer {
    return Err(io::Error::other("something changed the installer on the disk"));
  }
  Ok(file)
}

/// The sum that `sums`, as `sha256sum` writes it, has for `name`.
fn listed(sums: &str, name: &str) -> Option<String> {
  sums.lines().find_map(|line| {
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
  fn an_installer_with_another_sum_never_runs() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("updates");
    let outcome = |sums: &str| {
      run(&folder, NAME, b"installer", sums.as_bytes(), |_| {
        panic!("it ran with {sums:?}")
      })
    };
    let other = format!("{}  {NAME}\n", "0".repeat(64));
    assert_eq!(outcome(&other), SelfUpdateOutcome::ChecksumMismatch);
    assert_eq!(outcome(&format!("  {NAME}\n")), SelfUpdateOutcome::ChecksumMismatch);
    for sums in ["", &format!("{SUM}  another-{NAME}\n"), &format!("{SUM}\n")] {
      assert!(matches!(outcome(sums), SelfUpdateOutcome::Failed { .. }), "{sums:?}");
    }
    assert!(!folder.exists());
  }

  #[test]
  fn the_installer_stays_as_it_was_checked_while_it_runs() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("updates");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("of-an-earlier-update"), "").unwrap();
    for (ended, outcome) in [
      (Some(0), SelfUpdateOutcome::Installed),
      (Some(1), SelfUpdateOutcome::Cancelled),
      (Some(2), SelfUpdateOutcome::Cancelled),
      (Some(7), SelfUpdateOutcome::Cancelled),
      (
        Some(4),
        SelfUpdateOutcome::Failed {
          detail: "the installer ended with 4".into(),
        },
      ),
    ] {
      let sums = format!("{}  other\n{} *{NAME}\n", "0".repeat(64), SUM.to_uppercase());
      let got = run(&folder, NAME, b"installer", sums.as_bytes(), |path| {
        assert_eq!(fs::read(path).unwrap(), b"installer");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "nothing beside it");
        assert!(fs::write(path, "another").is_err());
        assert!(fs::remove_file(path).is_err());
        assert!(fs::rename(&folder, root.path().join("moved")).is_err());
        Ok(ended)
      });
      assert_eq!(got, outcome);
      assert!(!folder.exists(), "nothing stays behind");
    }
  }
}
