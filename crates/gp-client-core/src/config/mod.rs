//! `config.json` (design 6.2): the 1.6.1 file, read and written unchanged where 2.0 does not touch it.
//!
//! Fields 2.0 uses keep their 1.6.1 names and types; new fields are skipped while default; everything
//! else, the 1.6.1 connection fields included, is carried in `rest`. A file that does not parse is an
//! error, not defaults: core runs on defaults in memory and writes nothing until a setting changes,
//! and that first write renames the unreadable file to `config.json.invalid`. Its legacy connection
//! fields go with it, so that config counts as migrated: the 1.5 migration never seeds defaults.

pub mod legacy;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::paths::{write_atomic, write_atomic_keeping};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
  /// `"shield"` or `"ring"`; see [`Config::tray_icon`].
  pub tray_icon: String,
  pub run_at_startup: bool,
  pub start_minimized: bool,
  pub remember_unlock: bool,
  pub conn_migrated_to_identity: bool,
  /// The code of a language, such as `"en"`; absent follows the system.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub locale: Option<String>,
  #[serde(skip_serializing_if = "InterfaceSize::is_default")]
  pub interface_size: InterfaceSize,
  /// The identity picked in the main window (Q24).
  #[serde(skip_serializing_if = "Option::is_none")]
  pub selected_identity: Option<String>,
  #[serde(skip_serializing_if = "SsoGraphics::is_default")]
  pub sso_graphics: SsoGraphics,
  /// The device instance IDs of the network adapters of others that a tunnel may remove or stop.
  #[serde(skip_serializing_if = "Vec::is_empty")]
  pub allowed_adapters: Vec<String>,
  #[serde(flatten)]
  pub rest: Map<String, Value>,
}

impl Default for Config {
  fn default() -> Self {
    Self {
      tray_icon: TrayIcon::Shield.as_str().to_owned(),
      run_at_startup: true,
      start_minimized: false,
      remember_unlock: false,
      conn_migrated_to_identity: false,
      locale: None,
      interface_size: InterfaceSize::default(),
      selected_identity: None,
      sso_graphics: SsoGraphics::Default,
      allowed_adapters: Vec::new(),
      rest: Map::new(),
    }
  }
}

impl Config {
  pub fn tray_icon(&self) -> TrayIcon {
    match self.tray_icon.as_str() {
      "ring" => TrayIcon::Ring,
      _ => TrayIcon::Shield,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayIcon {
  Shield,
  Ring,
}

impl TrayIcon {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Shield => "shield",
      Self::Ring => "ring",
    }
  }
}

/// How large the app draws its windows, in percent of the usual size: one of [`InterfaceSize::STEPS`]. Anything
/// else in the file reads as the usual size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InterfaceSize(u16);

impl InterfaceSize {
  /// What the design is made for.
  pub const USUAL: Self = Self(100);

  /// Those of a browser. The large ones are for people who do not see well.
  pub const STEPS: [Self; 8] = [
    Self(80),
    Self(90),
    Self(100),
    Self(110),
    Self(125),
    Self(150),
    Self(175),
    Self(200),
  ];

  pub fn percent(self) -> u16 {
    self.0
  }

  /// The next step up, if there is one.
  pub fn larger(self) -> Option<Self> {
    Self::STEPS.into_iter().find(|step| *step > self)
  }

  /// The next step down, if there is one.
  pub fn smaller(self) -> Option<Self> {
    Self::STEPS.into_iter().rev().find(|step| *step < self)
  }

  fn is_default(&self) -> bool {
    *self == Self::USUAL
  }
}

impl Default for InterfaceSize {
  fn default() -> Self {
    Self::USUAL
  }
}

impl Serialize for InterfaceSize {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u16(self.0)
  }
}

impl<'de> Deserialize<'de> for InterfaceSize {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    let percent = Value::deserialize(deserializer)?.as_u64();
    let step = Self::STEPS.into_iter().find(|step| Some(u64::from(step.0)) == percent);
    Ok(step.unwrap_or_default())
  }
}

/// How the sign-in helper's WebKit renders (design 2.5). An unknown value reads as `Default`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SsoGraphics {
  #[default]
  Default,
  DmabufOff,
  ForceShm,
}

impl SsoGraphics {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Default => "default",
      Self::DmabufOff => "dmabufOff",
      Self::ForceShm => "forceShm",
    }
  }

  fn is_default(&self) -> bool {
    *self == Self::Default
  }
}

impl Serialize for SsoGraphics {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(self.as_str())
  }
}

impl<'de> Deserialize<'de> for SsoGraphics {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Ok(match String::deserialize(deserializer)?.as_str() {
      "dmabufOff" => Self::DmabufOff,
      "forceShm" => Self::ForceShm,
      _ => Self::Default,
    })
  }
}

/// The General tab of Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsForm {
  pub tray_icon: TrayIcon,
  pub run_at_startup: bool,
  pub start_minimized: bool,
  pub remember_unlock: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocaleChoice {
  System,
  Fixed(String),
}

/// Every settings outcome the UI shows; `detail` is English and goes to the log only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
  Write { detail: String },
  Autostart { detail: String },
}

pub const INVALID_SUFFIX: &str = ".invalid";

/// The config file and the config in effect.
pub struct ConfigStore {
  path: PathBuf,
  config: Config,
  unreadable: bool,
}

impl ConfigStore {
  pub fn load(path: PathBuf) -> Self {
    let parsed = match std::fs::read(&path) {
      Ok(bytes) => serde_json::from_slice::<Config>(&bytes).map_err(|e| e.to_string()),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
      Err(e) => Err(e.to_string()),
    };
    match parsed {
      Ok(config) => Self {
        path,
        config,
        unreadable: false,
      },
      Err(e) => {
        tracing::warn!("{} could not be read, running on defaults: {e}", path.display());
        Self {
          path,
          config: Config {
            conn_migrated_to_identity: true,
            ..Config::default()
          },
          unreadable: true,
        }
      }
    }
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn config(&self) -> &Config {
    &self.config
  }

  pub fn unreadable(&self) -> bool {
    self.unreadable
  }

  /// Applies `change` and writes the file when the config changed. Returns whether it wrote.
  pub fn update(&mut self, change: impl FnOnce(&mut Config)) -> Result<bool, ConfigError> {
    let mut next = self.config.clone();
    change(&mut next);
    if next == self.config {
      return Ok(false);
    }
    let json = serde_json::to_string_pretty(&next).map_err(|e| ConfigError::Write { detail: e.to_string() })?;
    let written = if self.unreadable {
      let mut invalid = self.path.clone().into_os_string();
      invalid.push(INVALID_SUFFIX);
      write_atomic_keeping(&self.path, Path::new(&invalid), json.as_bytes(), 0o600)
    } else {
      write_atomic(&self.path, json.as_bytes(), 0o600)
    };
    written.map_err(|e| ConfigError::Write {
      detail: format!("writing {}: {e}", self.path.display()),
    })?;
    self.config = next;
    self.unreadable = false;
    Ok(true)
  }

  /// For what is not a setting, such as the selection: while the file is unreadable it changes in memory only, and
  /// the first settings save writes it.
  pub fn remember(&mut self, change: impl FnOnce(&mut Config)) -> Result<bool, ConfigError> {
    if self.unreadable {
      change(&mut self.config);
      return Ok(false);
    }
    self.update(change)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn defaults_match_1_6_1_and_new_fields_are_not_written_while_default() {
    let json: Value = serde_json::to_value(Config::default()).unwrap();
    assert_eq!(
      json,
      serde_json::json!({
        "tray_icon": "shield",
        "run_at_startup": true,
        "start_minimized": false,
        "remember_unlock": false,
        "conn_migrated_to_identity": false
      })
    );
  }

  #[test]
  fn unknown_keys_are_carried_and_new_fields_round_trip() {
    let text = r#"{"tray_icon":"ring","url":"vpn.example.com","mtu":1300,"future":[1],
      "locale":"fy","interface_size":150,"selected_identity":"Work","sso_graphics":"forceShm","allowed_adapters":["ROOT\\NET\\0000"]}"#;
    let config: Config = serde_json::from_str(text).unwrap();
    assert_eq!(config.tray_icon(), TrayIcon::Ring);
    assert_eq!(config.sso_graphics, SsoGraphics::ForceShm);
    assert_eq!(config.allowed_adapters, [r"ROOT\NET\0000"]);
    assert_eq!(config.rest["url"], "vpn.example.com");
    let written = serde_json::to_value(&config).unwrap();
    for key in [
      "url",
      "mtu",
      "future",
      "locale",
      "interface_size",
      "selected_identity",
      "sso_graphics",
      "allowed_adapters",
    ] {
      assert_eq!(written[key], serde_json::from_str::<Value>(text).unwrap()[key], "{key}");
    }
  }

  #[test]
  fn an_unknown_graphics_mode_reads_as_default() {
    let config: Config = serde_json::from_str(r#"{"sso_graphics":"vulkan"}"#).unwrap();
    assert_eq!(config.sso_graphics, SsoGraphics::Default);
  }

  #[test]
  fn what_is_not_a_size_of_the_interface_reads_as_the_usual_one() {
    let read = |size: &str| -> Config {
      let text = format!(r#"{{"tray_icon":"ring","interface_size":{size}}}"#);
      serde_json::from_str(&text).unwrap()
    };
    assert_eq!(read("125").interface_size.percent(), 125);
    for nonsense in [
      "120",
      "0",
      "-90",
      "1e9",
      "125.5",
      "\"125\"",
      "\"large\"",
      "null",
      "[125]",
      "{}",
    ] {
      let config = read(nonsense);
      assert_eq!(config.interface_size, InterfaceSize::default(), "{nonsense}");
      assert_eq!(config.tray_icon(), TrayIcon::Ring, "{nonsense}");
    }
    assert_eq!(Config::default().interface_size.percent(), 100);
  }

  #[test]
  fn the_sizes_of_the_interface_are_steps_with_two_ends() {
    let walk = |next: fn(InterfaceSize) -> Option<InterfaceSize>| -> Vec<u16> {
      let steps = std::iter::successors(Some(InterfaceSize::default()), |step| next(*step));
      steps.map(InterfaceSize::percent).collect()
    };
    assert_eq!(walk(InterfaceSize::larger), [100, 110, 125, 150, 175, 200]);
    assert_eq!(walk(InterfaceSize::smaller), [100, 90, 80]);
  }

  #[test]
  fn a_missing_file_is_defaults_and_nothing_is_written_until_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut store = ConfigStore::load(path.clone());
    assert!(!store.unreadable());
    assert_eq!(store.update(|_| {}), Ok(false));
    assert!(!path.exists());
    assert_eq!(store.update(|c| c.start_minimized = true), Ok(true));
    assert!(ConfigStore::load(path).config().start_minimized);
  }

  #[test]
  fn an_unparseable_file_is_kept_until_the_first_change_moves_it_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let invalid = dir.path().join("config.json.invalid");
    std::fs::write(&invalid, b"older").unwrap();
    std::fs::write(&path, b"{\"tray_icon\": 5").unwrap();

    let mut store = ConfigStore::load(path.clone());
    assert!(store.unreadable());
    let migrated_defaults = Config {
      conn_migrated_to_identity: true,
      ..Config::default()
    };
    assert_eq!(store.config(), &migrated_defaults);
    assert_eq!(store.update(|_| {}), Ok(false));
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"tray_icon\": 5");

    assert_eq!(store.update(|c| c.tray_icon = "ring".into()), Ok(true));
    assert!(!store.unreadable());
    assert_eq!(std::fs::read(&invalid).unwrap(), b"{\"tray_icon\": 5");
    let reloaded = ConfigStore::load(path);
    assert!(!reloaded.unreadable());
    assert_eq!(reloaded.config().tray_icon(), TrayIcon::Ring);
    assert!(reloaded.config().conn_migrated_to_identity);
  }

  #[test]
  fn a_failed_first_write_leaves_the_unreadable_file_and_the_older_copy_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let invalid = dir.path().join("config.json.invalid");
    std::fs::write(&path, b"{\"tray_icon\": 5").unwrap();
    std::fs::write(&invalid, b"older").unwrap();
    std::fs::create_dir(dir.path().join(".config.json.tmp")).unwrap();

    let mut store = ConfigStore::load(path.clone());
    assert!(matches!(
      store.update(|c| c.start_minimized = true),
      Err(ConfigError::Write { .. })
    ));
    assert!(store.unreadable());
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"tray_icon\": 5");
    assert_eq!(std::fs::read(&invalid).unwrap(), b"older");
    assert!(ConfigStore::load(path).unreadable());
  }

  /// A hard link is refused for a file of another user under `fs.protected_hardlinks` and for a
  /// directory; a rename works for both. The directory stands in for the file test users cannot make.
  #[test]
  fn the_first_save_renames_an_unreadable_entry_that_cannot_be_linked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("inside"), b"kept").unwrap();

    let mut store = ConfigStore::load(path.clone());
    assert!(store.unreadable());
    assert_eq!(store.update(|c| c.start_minimized = true), Ok(true));
    assert!(!store.unreadable());
    assert_eq!(
      std::fs::read(dir.path().join("config.json.invalid/inside")).unwrap(),
      b"kept"
    );
    assert!(ConfigStore::load(path).config().start_minimized);
  }

  #[test]
  fn the_selection_changes_in_memory_while_the_file_is_unreadable_and_the_first_save_writes_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, b"{").unwrap();

    let mut store = ConfigStore::load(path.clone());
    assert_eq!(store.remember(|c| c.selected_identity = Some("Work".into())), Ok(false));
    assert_eq!(store.config().selected_identity.as_deref(), Some("Work"));
    assert!(store.unreadable());
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    assert_eq!(store.update(|c| c.start_minimized = true), Ok(true));
    assert_eq!(
      ConfigStore::load(path.clone()).config().selected_identity.as_deref(),
      Some("Work")
    );
    assert_eq!(store.remember(|c| c.selected_identity = None), Ok(true));
    assert_eq!(ConfigStore::load(path).config().selected_identity, None);
  }

  #[test]
  fn a_wrong_type_is_unreadable_not_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, br#"{"run_at_startup": "yes"}"#).unwrap();
    assert!(ConfigStore::load(path).unreadable());
  }

  #[test]
  fn a_failed_write_keeps_the_config_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::create_dir(&path).unwrap();
    let mut store = ConfigStore {
      path,
      config: Config::default(),
      unreadable: false,
    };
    assert!(matches!(
      store.update(|c| c.start_minimized = true),
      Err(ConfigError::Write { .. })
    ));
    assert!(!store.config().start_minimized);
  }
}
