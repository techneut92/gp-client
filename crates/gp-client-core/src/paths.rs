//! Where GP Client keeps its files, unchanged from 1.6.1, and the one atomic file writer.

use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::APP_ID;

pub const CONFIG_FILE: &str = "config.json";
pub const VAULT_FILE: &str = "identities.enc";

/// `~/.config/gp-client`, or the Flatpak's own config dir: `ProjectDirs::from("", "", "gp-client")` as 1.6.1.
pub fn config_dir() -> Option<PathBuf> {
  directories::ProjectDirs::from("", "", "gp-client").map(|d| d.config_dir().to_path_buf())
}

pub fn config_file() -> Option<PathBuf> {
  config_dir().map(|d| d.join(CONFIG_FILE))
}

pub fn vault_file() -> Option<PathBuf> {
  config_dir().map(|d| d.join(VAULT_FILE))
}

/// The 1.6.1 WebKit data dir, `$XDG_DATA_HOME/io.github.techneut92.GPClient`; the helper's data and cache dir.
pub fn sso_data_dir() -> Option<PathBuf> {
  directories::BaseDirs::new().map(|d| d.data_local_dir().join(APP_ID))
}

/// The log of a build that has no console, below the folder of the user for local data.
pub fn log_file() -> Option<PathBuf> {
  sso_data_dir().map(|d| d.join("logs").join("gp-client.log"))
}

/// Where an update puts the installer that it runs.
#[cfg(windows)]
pub(crate) fn updates_dir() -> Option<PathBuf> {
  sso_data_dir().map(|d| d.join("updates"))
}

/// The host's `~/.config`, also inside the Flatpak: autostart entries and tiling rules live there.
pub fn host_config_dir() -> Option<PathBuf> {
  if is_flatpak() {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
  } else {
    directories::BaseDirs::new().map(|d| d.config_dir().to_path_buf())
  }
}

pub fn is_flatpak() -> bool {
  static FLATPAK: OnceLock<bool> = OnceLock::new();
  *FLATPAK.get_or_init(|| cfg!(unix) && Path::new("/.flatpak-info").exists())
}

/// Whether the app or its runtime was replaced since this instance started: Flatpak marks the deployment it runs
/// from, which it keeps until the last instance ends.
pub fn flatpak_updated() -> bool {
  marked_updated(&[Path::new("/app"), Path::new("/usr")])
}

fn marked_updated(deployments: &[&Path]) -> bool {
  deployments.iter().any(|root| root.join(".updated").exists())
}

/// `<exe dir>/../libexec/gp-client/gp-client-sso` in an installed layout (`/usr` and `/app` alike),
/// else `gp-client-sso` next to the executable, as in a `target/<profile>/` dev build and on Windows.
pub fn helper_binary() -> PathBuf {
  const NAME: &str = if cfg!(windows) {
    "gp-client-sso.exe"
  } else {
    "gp-client-sso"
  };
  let exe_dir = std::env::current_exe()
    .ok()
    .and_then(|exe| exe.parent().map(Path::to_path_buf))
    .unwrap_or_default();
  let installed = exe_dir
    .parent()
    .map(|prefix| prefix.join("libexec/gp-client").join(NAME));
  match installed {
    Some(path) if path.exists() => path,
    _ => exe_dir.join(NAME),
  }
}

/// Writes `data` to a temp file with `mode` in the same dir, syncs it, then renames it over `path`. Windows
/// has no modes: there a file gets the access list of its dir, which in the user's profile is theirs.
pub(crate) fn write_atomic(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
  std::fs::rename(write_temp(path, data, mode)?, path)
}

/// The file to read and replace for a file other programs read too (the autostart entry, the tiling
/// rules): `path` itself, or for a symlink the file it resolves to, so a dotfiles link stays a link.
/// That file need not exist: a dangling link resolves to the file it names, which the write creates,
/// as 1.6.1's `fs::write` through the link did. A link into a dir that cannot be resolved, such as one
/// outside the Flatpak's grants, is an error, so the caller leaves it alone.
#[cfg(unix)]
pub(crate) fn link_target(path: &Path) -> std::io::Result<PathBuf> {
  /// Linux's `MAXSYMLINKS`.
  const MAX_HOPS: usize = 40;
  let mut current = path.to_path_buf();
  for hop in 0..=MAX_HOPS {
    match std::fs::symlink_metadata(&current) {
      Ok(meta) if meta.file_type().is_symlink() => {
        let target = std::fs::read_link(&current)?;
        current = match current.parent() {
          Some(dir) => dir.join(target),
          None => target,
        };
      }
      Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
      _ if hop == 0 => return Ok(current),
      _ => {
        let (Some(dir), Some(name)) = (current.parent(), current.file_name()) else {
          return Err(std::io::ErrorKind::NotFound.into());
        };
        return Ok(std::fs::canonicalize(dir)?.join(name));
      }
    }
  }
  Err(std::io::Error::other("too many levels of symbolic links"))
}

/// [`write_atomic`] that keeps the mode of the file it replaces; a new file gets 0644, for the programs
/// that read it.
#[cfg(unix)]
pub(crate) fn write_keeping_mode(path: &Path, data: &[u8]) -> std::io::Result<()> {
  use std::os::unix::fs::PermissionsExt;
  let mode = std::fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o777);
  write_atomic(path, data, mode)
}

/// [`write_atomic`] that first renames the file it replaces to `keep`, replacing that one. A failed
/// temp write moves nothing; a failed final rename moves the file back.
pub(crate) fn write_atomic_keeping(path: &Path, keep: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
  let tmp = write_temp(path, data, mode)?;
  let moved = match std::fs::rename(path, keep) {
    Ok(()) => true,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
    Err(e) => return Err(e),
  };
  std::fs::rename(&tmp, path).inspect_err(|_| {
    if moved {
      let _ = std::fs::rename(keep, path);
    }
  })
}

fn write_temp(path: &Path, data: &[u8], mode: u32) -> std::io::Result<PathBuf> {
  let dir = path.parent().unwrap_or_else(|| Path::new("."));
  std::fs::create_dir_all(dir)?;
  let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
  let tmp = dir.join(format!(".{name}.tmp"));
  match std::fs::remove_file(&tmp) {
    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
    _ => {}
  }
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create_new(true);
  #[cfg(unix)]
  options.mode(mode);
  #[cfg(windows)]
  let _ = mode;
  let mut file = options.open(&tmp)?;
  file.write_all(data)?;
  file.sync_all()?;
  Ok(tmp)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn an_updated_deployment_is_recognised_by_its_marker() {
    let dir = tempfile::tempdir().unwrap();
    let (app, runtime) = (dir.path().join("app"), dir.path().join("usr"));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    assert!(!marked_updated(&[&app, &runtime]));
    std::fs::write(runtime.join(".updated"), "").unwrap();
    assert!(marked_updated(&[&app, &runtime]));
  }

  #[test]
  fn atomic_write_replaces_the_file_with_the_mode_and_leaves_no_temp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("config.json");
    write_atomic(&path, b"one", 0o600).unwrap();
    write_atomic(&path, b"two", 0o600).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"two");
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
      .unwrap()
      .map(|e| e.unwrap().file_name())
      .collect();
    assert_eq!(names, ["config.json"]);
  }

  #[cfg(unix)]
  #[test]
  fn a_link_resolves_hop_by_hop_to_a_file_that_need_not_exist() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    for sub in ["config/autostart", "dotfiles/autostart"] {
      std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    let entry = root.join("config/autostart/gp-client.desktop");
    let end = root.join("dotfiles/autostart/real.desktop");
    symlink("../../dotfiles/autostart/gp-client.desktop", &entry).unwrap();
    symlink("real.desktop", root.join("dotfiles/autostart/gp-client.desktop")).unwrap();

    assert_eq!(link_target(&entry).unwrap(), end, "dangling");
    std::fs::write(&end, "").unwrap();
    assert_eq!(link_target(&entry).unwrap(), end);
    let plain = root.join("config/autostart/other.desktop");
    assert_eq!(link_target(&plain).unwrap(), plain, "nothing there");

    let looped = root.join("config/loop");
    symlink("loop", &looped).unwrap();
    assert!(link_target(&looped).is_err());
    let outside = root.join("config/outside");
    symlink(root.join("missing-dir/gp-client.desktop"), &outside).unwrap();
    assert!(link_target(&outside).is_err());
  }
}
