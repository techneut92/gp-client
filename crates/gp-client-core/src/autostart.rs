//! "Run at system startup" (design 1.15): `gp-client.desktop` in the host's autostart dir, the 1.6.1 file
//! name, so an existing entry is updated rather than duplicated. An entry that is a symlink is written
//! through to its target and stays a link, as in 1.6.1, also when that target file is missing; one
//! into a dir that cannot be reached is left alone.

use std::path::Path;

use crate::APP_ID;
use crate::paths::{link_target, write_keeping_mode};

const ENTRY_NAME: &str = "gp-client.desktop";
const INSTALLED_BIN: &str = "/usr/bin/gp-client";

fn exec_line(flatpak: bool, minimized: bool) -> String {
  let command = if flatpak {
    format!("flatpak run {APP_ID}")
  } else {
    INSTALLED_BIN.to_owned()
  };
  if minimized {
    format!("{command} --hidden")
  } else {
    command
  }
}

fn entry(exec: &str) -> String {
  format!(
    "[Desktop Entry]\n\
     Type=Application\n\
     Name=GP Client\n\
     Comment=Connect to GlobalProtect VPN\n\
     Exec={exec}\n\
     Icon={APP_ID}\n\
     Terminal=false\n\
     Categories=Network;Security;\n\
     X-GNOME-Autostart-enabled=true\n"
  )
}

/// Writes or removes the entry in `config_dir/autostart`, the host's; an unchanged entry is not rewritten.
pub(crate) fn apply(config_dir: &Path, enabled: bool, minimized: bool, flatpak: bool) -> std::io::Result<()> {
  let path = config_dir.join("autostart").join(ENTRY_NAME);
  if !enabled {
    return match std::fs::remove_file(&path) {
      Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
      _ => Ok(()),
    };
  }
  let content = entry(&exec_line(flatpak, minimized));
  let path = link_target(&path)?;
  if std::fs::read(&path).is_ok_and(|current| current == content.as_bytes()) {
    return Ok(());
  }
  write_keeping_mode(&path, content.as_bytes())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_entry_names_the_app_icon_and_starts_hidden_only_when_minimized() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("autostart").join(ENTRY_NAME);

    apply(dir.path(), true, false, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\nExec=/usr/bin/gp-client\n"), "{text}");
    assert!(text.contains("\nIcon=io.github.techneut92.GPClient\n"), "{text}");

    apply(dir.path(), true, true, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
      text.contains("\nExec=flatpak run io.github.techneut92.GPClient --hidden\n"),
      "{text}"
    );

    apply(dir.path(), false, true, true).unwrap();
    assert!(!path.exists());
    apply(dir.path(), false, true, true).unwrap();
  }

  #[test]
  fn a_1_6_1_entry_is_rewritten_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("autostart").join(ENTRY_NAME);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[Desktop Entry]\nExec=/usr/bin/gp-client\nIcon=gp-client\n").unwrap();
    apply(dir.path(), true, false, false).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), entry("/usr/bin/gp-client"));
  }

  #[test]
  fn a_symlinked_1_6_1_entry_is_rewritten_through_the_link() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap();
    let target = dotfiles.join(ENTRY_NAME);
    std::fs::write(&target, "[Desktop Entry]\nExec=/usr/bin/gp-client\nIcon=gp-client\n").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
    let link = dir.path().join("autostart").join(ENTRY_NAME);
    std::fs::create_dir(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    apply(dir.path(), true, true, false).unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_link(&link).unwrap(), target);
    assert_eq!(
      std::fs::read_to_string(&target).unwrap(),
      entry("/usr/bin/gp-client --hidden")
    );
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640);
    for folder in [&dotfiles, &dir.path().join("autostart")] {
      assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1, "a temp file was left");
    }
  }

  /// A dotfiles link whose target was deleted: 1.6.1's `fs::write` created the target through it.
  #[test]
  fn a_dangling_link_gets_its_missing_target_written() {
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles/autostart");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let config = dir.path().join("config");
    let link = config.join("autostart").join(ENTRY_NAME);
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    let relative = Path::new("../../dotfiles/autostart").join(ENTRY_NAME);
    std::os::unix::fs::symlink(&relative, &link).unwrap();

    apply(&config, true, false, false).unwrap();
    assert_eq!(std::fs::read_link(&link).unwrap(), relative);
    let target = dotfiles.join(ENTRY_NAME);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), entry("/usr/bin/gp-client"));
    assert_eq!(std::fs::read_dir(&dotfiles).unwrap().count(), 1, "a temp file was left");
  }

  #[test]
  fn a_link_whose_target_cannot_be_reached_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside-the-grants").join(ENTRY_NAME);
    let link = dir.path().join("autostart").join(ENTRY_NAME);
    std::fs::create_dir(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    assert!(apply(dir.path(), true, false, false).is_err());
    assert_eq!(std::fs::read_link(&link).unwrap(), outside);
    assert!(!outside.parent().unwrap().exists());
  }
}
