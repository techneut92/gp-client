//! The name of this Windows, from the registry.

use windows_registry::{Key, LOCAL_MACHINE};

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
/// The first build of Windows 11, whose product name in the registry still says Windows 10.
const WINDOWS_11: u32 = 22000;

/// `Windows 11 Pro`.
fn edition(product: &str, build: u32) -> String {
  if build >= WINDOWS_11 {
    product.replacen("Windows 10", "Windows 11", 1)
  } else {
    product.to_owned()
  }
}

fn read(key: &Key) -> windows_registry::Result<(String, u32)> {
  let build = key.get_string("CurrentBuildNumber")?.parse().unwrap_or(0);
  Ok((edition(&key.get_string("ProductName")?, build), build))
}

fn key() -> windows_registry::Result<Key> {
  LOCAL_MACHINE.open(VERSION)
}

/// `Windows 11 Pro 25H2 (26200.1234)`; `None` when the registry does not say it.
pub(crate) fn name() -> Option<String> {
  let key = key().ok()?;
  let (edition, build) = read(&key).ok()?;
  let version = key.get_string("DisplayVersion").unwrap_or_default();
  let revision = key.get_u32("UBR").unwrap_or(0);
  Some(format!("{edition} {version} ({build}.{revision})"))
}

/// `Microsoft Windows 11 Pro, 64-bit`, as the client reports the system to a portal.
pub(crate) fn reported() -> String {
  let edition = key().and_then(|key| read(&key));
  let edition = edition.map_or_else(|_| "Windows 11".to_owned(), |(edition, _)| edition);
  format!("Microsoft {edition}, 64-bit")
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_build_tells_windows_11() {
    assert_eq!(edition("Windows 10 Pro", 26200), "Windows 11 Pro");
    assert_eq!(edition("Windows 10 Pro", 19045), "Windows 10 Pro");
    assert_eq!(
      edition("Windows Server 2025 Standard", 26100),
      "Windows Server 2025 Standard"
    );
  }

  #[test]
  fn this_windows_has_a_name() {
    let name = name().expect("the registry of every Windows has it");
    assert!(name.starts_with("Windows ") && name.ends_with(')'), "{name}");
    assert!(reported().starts_with("Microsoft Windows "), "{}", reported());
  }
}
