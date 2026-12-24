//! The gpgui import screen [ui-main 10]: offered while GP Client has no data of its own and the
//! predecessor gpgui left some. The vault has the same format and crypto, so it is copied byte for byte
//! and the same master PIN unlocks it; the config goes through [`Config`] and keeps every key.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{Config, ConfigStore};
use crate::paths::{self, CONFIG_FILE, VAULT_FILE, write_atomic};

const PREDECESSOR_ID: &str = "io.github.techneut92.gpgui";
const PREDECESSOR_BIN: &str = "/usr/bin/gpgui";
const MARKER: &str = ".migrated-from-gpgui";

/// Every import outcome the UI shows; `detail` is English and goes to the log only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
  Import { detail: String },
  Remove { detail: String },
}

/// Our config dir and the predecessor's, native first, then its Flatpak dir.
pub(crate) struct Locations {
  pub ours: PathBuf,
  pub sources: Vec<PathBuf>,
}

impl Locations {
  /// None on Windows, where gpgui never ran.
  pub fn here() -> Option<Self> {
    if cfg!(windows) {
      return None;
    }
    let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
    Some(Self {
      ours: paths::config_dir()?,
      sources: vec![
        home.join(".config/gpgui-ng"),
        home.join(format!(".var/app/{PREDECESSOR_ID}/config/gpgui-ng")),
      ],
    })
  }

  pub fn available(&self) -> bool {
    !has_data(&self.ours) && self.sources.iter().any(|dir| has_data(dir))
  }

  /// Copies the vault and the config into `ours`; returns how many of the two were imported.
  /// The source is never changed. A config that does not parse is skipped, as in 1.6.1.
  pub fn import(&self, config: &mut ConfigStore) -> Result<usize, ImportError> {
    let fail = |detail: String| ImportError::Import { detail };
    let source = self
      .sources
      .iter()
      .find(|dir| has_data(dir))
      .ok_or_else(|| fail("nothing to import".into()))?;
    let mut imported = 0;
    let vault = source.join(VAULT_FILE);
    if vault.exists() {
      let bytes = std::fs::read(&vault).map_err(|e| fail(format!("reading {}: {e}", vault.display())))?;
      write_atomic(&self.ours.join(VAULT_FILE), &bytes, 0o600).map_err(|e| fail(format!("writing the vault: {e}")))?;
      imported += 1;
    }
    match std::fs::read(source.join(CONFIG_FILE)).map(|bytes| serde_json::from_slice::<Config>(&bytes)) {
      Ok(Ok(imported_config)) => {
        config
          .update(|c| *c = imported_config)
          .map_err(|e| fail(format!("writing the config: {e:?}")))?;
        imported += 1;
      }
      Ok(Err(e)) => tracing::warn!("gpgui config not imported: {e}"),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => tracing::warn!("gpgui config not imported: {e}"),
    }
    if let Err(e) = std::fs::write(self.ours.join(MARKER), b"") {
      tracing::warn!("import marker not written: {e}");
    }
    tracing::info!("imported {imported} file(s) from gpgui at {}", source.display());
    Ok(imported)
  }

  /// Removes the predecessor: the Flatpak app with its data, or natively the data dirs only (the
  /// package belongs to the package manager).
  pub fn remove_predecessor(&self, flatpak: bool) -> Result<(), ImportError> {
    if flatpak {
      if predecessor_installed(true) {
        let out = host_command(&["flatpak", "uninstall", "-y", "--delete-data", PREDECESSOR_ID])
          .output()
          .map_err(|e| ImportError::Remove {
            detail: format!("running flatpak uninstall: {e}"),
          })?;
        if !out.status.success() {
          return Err(ImportError::Remove {
            detail: last_line(&String::from_utf8_lossy(&out.stderr)),
          });
        }
      } else if let Some(home) = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()) {
        let data = home.join(format!(".var/app/{PREDECESSOR_ID}"));
        if let Err(e) = host_command(&["rm", "-rf", "--"]).arg(&data).output() {
          tracing::warn!("leftover gpgui data not removed: {e}");
        }
      }
    } else {
      for dir in &self.sources {
        match std::fs::remove_dir_all(dir) {
          Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("gpgui data at {} not removed: {e}", dir.display());
          }
          _ => {}
        }
      }
    }
    match std::fs::remove_file(self.ours.join(MARKER)) {
      Err(e) if e.kind() != std::io::ErrorKind::NotFound => tracing::warn!("import marker not removed: {e}"),
      _ => {}
    }
    Ok(())
  }
}

/// Whether the gpgui app itself is still installed, as opposed to only its data.
pub(crate) fn predecessor_installed(flatpak: bool) -> bool {
  if flatpak {
    host_command(&["flatpak", "info", PREDECESSOR_ID])
      .output()
      .is_ok_and(|o| o.status.success())
  } else {
    Path::new(PREDECESSOR_BIN).exists()
  }
}

fn has_data(dir: &Path) -> bool {
  dir.join(VAULT_FILE).exists() || dir.join(CONFIG_FILE).exists()
}

fn host_command(args: &[&str]) -> Command {
  let mut command = Command::new("flatpak-spawn");
  command.arg("--host").args(args);
  command
}

fn last_line(stderr: &str) -> String {
  stderr
    .lines()
    .rev()
    .map(str::trim)
    .find(|l| !l.is_empty())
    .unwrap_or("uninstall failed")
    .chars()
    .take(160)
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn locations(root: &Path) -> Locations {
    Locations {
      ours: root.join("gp-client"),
      sources: vec![root.join("native/gpgui-ng"), root.join("flatpak/gpgui-ng")],
    }
  }

  #[test]
  fn offered_only_without_own_data_and_with_predecessor_data() {
    let root = tempfile::tempdir().unwrap();
    let loc = locations(root.path());
    assert!(!loc.available());
    std::fs::create_dir_all(&loc.sources[1]).unwrap();
    std::fs::write(loc.sources[1].join(VAULT_FILE), b"x").unwrap();
    assert!(loc.available());
    std::fs::create_dir_all(&loc.ours).unwrap();
    std::fs::write(loc.ours.join(CONFIG_FILE), b"{}").unwrap();
    assert!(!loc.available());
  }

  #[test]
  fn the_vault_is_copied_verbatim_and_the_config_keeps_every_key() {
    let root = tempfile::tempdir().unwrap();
    let loc = locations(root.path());
    std::fs::create_dir_all(&loc.sources[0]).unwrap();
    let vault = [7u8; 64];
    std::fs::write(loc.sources[0].join(VAULT_FILE), vault).unwrap();
    std::fs::write(
      loc.sources[0].join(CONFIG_FILE),
      br#"{"remember_unlock":true,"url":"vpn.example.com","conn_migrated_to_identity":false}"#,
    )
    .unwrap();

    let mut config = ConfigStore::load(loc.ours.join(CONFIG_FILE));
    assert_eq!(loc.import(&mut config), Ok(2));
    assert_eq!(std::fs::read(loc.ours.join(VAULT_FILE)).unwrap(), vault);
    assert!(config.config().remember_unlock);
    let reloaded = ConfigStore::load(loc.ours.join(CONFIG_FILE));
    assert_eq!(reloaded.config().rest["url"], "vpn.example.com");
    assert!(loc.ours.join(MARKER).exists());
    assert!(loc.sources[0].join(VAULT_FILE).exists());

    loc.remove_predecessor(false).unwrap();
    assert!(!loc.sources[0].exists());
    assert!(!loc.ours.join(MARKER).exists());
    assert!(!loc.available());
  }

  #[test]
  fn an_unparseable_config_is_skipped() {
    let root = tempfile::tempdir().unwrap();
    let loc = locations(root.path());
    std::fs::create_dir_all(&loc.sources[0]).unwrap();
    std::fs::write(loc.sources[0].join(CONFIG_FILE), b"{ broken").unwrap();
    let mut config = ConfigStore::load(loc.ours.join(CONFIG_FILE));
    assert_eq!(loc.import(&mut config), Ok(0));
    assert!(!loc.ours.join(CONFIG_FILE).exists());
  }

  #[test]
  fn uninstall_errors_keep_the_last_stderr_line() {
    assert_eq!(
      last_line("warning\nerror: app not installed\n\n"),
      "error: app not installed"
    );
    assert_eq!(last_line(""), "uninstall failed");
    assert_eq!(last_line(&"x".repeat(400)).len(), 160);
  }
}
