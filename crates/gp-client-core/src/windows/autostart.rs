//! "Run at system startup" on Windows, which does nothing yet.

use std::path::Path;

pub(crate) fn apply(_config_dir: &Path, _enabled: bool, _minimized: bool, _flatpak: bool) -> std::io::Result<()> {
  Ok(())
}
