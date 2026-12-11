//! Float rules for tiling desktops (design 1.8), because the window has a fixed size.
//!
//! At every start, and only where the desktop is in use, each rule file is read, left alone when our
//! entry is there, and otherwise written back with it through a temp file and a rename. Reading right
//! before the write keeps a race with another writer to milliseconds, and the next start puts the
//! entry back if that writer dropped it. A file that does not parse is left alone.
//!
//! A config dir is no sign of a desktop: the Flatpak's `:create` grants make both on every host. Pop
//! Shell counts when its own `config.json` exists, which it writes at its first start; COSMIC when
//! `XDG_CURRENT_DESKTOP` names it. A rule file that is a symlink is written through to its target, so
//! a dotfiles link stays a link; a missing target counts as a missing file, and a link into a dir that
//! cannot be reached is left alone.
//!
//! The COSMIC entry has the layout of the custom list (cosmic-settings-config's
//! `PreciseApplicationException`: `appid`, `title`, `enabled`), not the `titles` layout of the defaults.
//! cosmic-comp drops the whole custom list when one entry does not read, so a list that does not parse
//! with every field is left alone, and the entry 2.0.0-rc.1 and rc.2 wrote in the defaults' layout is
//! replaced.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::paths::{link_target, write_keeping_mode};

const POP_SHELL_FILE: &str = "pop-shell/config.json";
const POP_SHELL_CLASS: &str = r"io\.github\.techneut92\.GPClient";
/// The 1.6.1 entry, which never matched the window (C8, D14).
const POP_SHELL_OLD_CLASS: &str = "gp-client";
const COSMIC_DESKTOP: &str = "COSMIC";
const COSMIC_APPID: &str = r"^io\.github\.techneut92\.GPClient$";
const COSMIC_RULE: &str = r#"(appid: "^io\\.github\\.techneut92\\.GPClient$", title: ".*", enabled: true)"#;
/// The entry 2.0.0-rc.1 and rc.2 wrote, which made cosmic-comp ignore every custom rule.
const COSMIC_RC_RULE: &str = r#"(appid: "^io\\.github\\.techneut92\\.GPClient$", titles: [".*"])"#;
const COSMIC_FILE: &str = "cosmic/com.system76.CosmicSettings.WindowRules/v1/tiling_exception_custom";

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
  NoDesktop,
  Present,
  Written,
  Unparseable,
}

/// `config_dir` is the host's `~/.config`; `current_desktop` is `XDG_CURRENT_DESKTOP`.
pub(crate) fn ensure(config_dir: &Path, current_desktop: &str) {
  for (desktop, result) in [
    ("Pop Shell", pop_shell(config_dir)),
    ("COSMIC", cosmic(config_dir, current_desktop)),
  ] {
    match result {
      Ok(Outcome::Written) => tracing::info!("{desktop}: float rule for GP Client added"),
      Ok(Outcome::Unparseable) => tracing::warn!("{desktop}: rule file does not parse, left unchanged"),
      Ok(_) => {}
      Err(e) => tracing::warn!("{desktop}: float rule not written: {e}"),
    }
  }
}

fn pop_shell(config_dir: &Path) -> std::io::Result<Outcome> {
  let path = link_target(&config_dir.join(POP_SHELL_FILE))?;
  let text = match std::fs::read_to_string(&path) {
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Outcome::NoDesktop),
    read => read?,
  };
  let mut root = match serde_json::from_str::<Value>(&text) {
    Ok(root) if root.is_object() => root,
    _ => return Ok(Outcome::Unparseable),
  };
  let float = root
    .as_object_mut()
    .expect("checked object")
    .entry("float")
    .or_insert_with(|| json!([]));
  let Some(rules) = float.as_array_mut() else {
    return Ok(Outcome::Unparseable);
  };
  let class_of = |rule: &Value| rule.get("class").and_then(Value::as_str).map(str::to_owned);
  let before = rules.len();
  rules.retain(|rule| !class_of(rule).is_some_and(|c| c.eq_ignore_ascii_case(POP_SHELL_OLD_CLASS)));
  let present = rules
    .iter()
    .any(|rule| class_of(rule).as_deref() == Some(POP_SHELL_CLASS));
  if present && rules.len() == before {
    return Ok(Outcome::Present);
  }
  if !present {
    rules.push(json!({ "class": POP_SHELL_CLASS }));
  }
  let text = serde_json::to_string_pretty(&root).map_err(std::io::Error::other)?;
  write_keeping_mode(&path, text.as_bytes())?;
  Ok(Outcome::Written)
}

/// An entry of the custom list as cosmic-comp reads it: every field is required.
#[derive(Deserialize)]
struct CosmicRule {
  appid: String,
  #[expect(dead_code, reason = "required, so a list that parses here is one cosmic-comp reads")]
  title: String,
  #[expect(dead_code, reason = "required, so a list that parses here is one cosmic-comp reads")]
  enabled: bool,
}

fn cosmic(config_dir: &Path, current_desktop: &str) -> std::io::Result<Outcome> {
  if !current_desktop
    .split(':')
    .any(|desktop| desktop.eq_ignore_ascii_case(COSMIC_DESKTOP))
  {
    return Ok(Outcome::NoDesktop);
  }
  let path = link_target(&config_dir.join(COSMIC_FILE))?;
  let text = match std::fs::read_to_string(&path) {
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!("[\n    {COSMIC_RULE},\n]\n"),
    Err(e) => return Err(e),
    Ok(current) => match cosmic_insert(&current) {
      Ok(Some(text)) => text,
      Ok(None) => return Ok(Outcome::Present),
      Err(()) => return Ok(Outcome::Unparseable),
    },
  };
  write_keeping_mode(&path, text.as_bytes())?;
  Ok(Outcome::Written)
}

/// The file with our rule appended before the list's closing bracket, or with the rc entry replaced;
/// `None` when our rule is there, also when the user disabled it.
fn cosmic_insert(current: &str) -> Result<Option<String>, ()> {
  let repaired = current.replace(COSMIC_RC_RULE, COSMIC_RULE);
  let text = repaired.as_str();
  let rules: Vec<CosmicRule> = ron::from_str(text).map_err(|_| ())?;
  if rules.iter().any(|r| r.appid == COSMIC_APPID) {
    return Ok((repaired != current).then_some(repaired));
  }
  let close = text.rfind(']').ok_or(())?;
  let head = text[..close].trim_end();
  let separator = if head.ends_with('[') || head.ends_with(',') {
    ""
  } else {
    ","
  };
  let updated = format!("{head}{separator}\n    {COSMIC_RULE},\n{}", &text[close..]);
  let check: Vec<CosmicRule> = ron::from_str(&updated).map_err(|_| ())?;
  let added = check.len() == rules.len() + 1 && check.iter().any(|r| r.appid == COSMIC_APPID);
  if added { Ok(Some(updated)) } else { Err(()) }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use super::*;

  fn pop_shell_rules(dir: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.join("pop-shell/config.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["float"]
      .as_array()
      .unwrap()
      .clone()
  }

  /// The dirs the Flatpak's `:create` grants make on every host.
  #[test]
  fn nothing_happens_without_the_desktops_even_where_their_config_dirs_exist() {
    let dir = tempfile::tempdir().unwrap();
    let granted = [
      dir.path().join("pop-shell"),
      dir.path().join("cosmic/com.system76.CosmicSettings.WindowRules"),
    ];
    for grant in &granted {
      std::fs::create_dir_all(grant).unwrap();
    }
    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::NoDesktop);
    for desktop in ["", "GNOME", "ubuntu:GNOME", "KDE", "COSMIC-ish"] {
      assert_eq!(cosmic(dir.path(), desktop).unwrap(), Outcome::NoDesktop, "{desktop}");
    }
    for grant in &granted {
      assert_eq!(std::fs::read_dir(grant).unwrap().count(), 0);
    }
  }

  #[test]
  fn pop_shell_gets_the_app_id_rule_once_and_loses_the_1_6_1_rule() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("pop-shell")).unwrap();
    std::fs::write(
      dir.path().join("pop-shell/config.json"),
      r#"{"float":[{"class":"Gimp"},{"class":"GP-Client"}],"skiptaskbarhidden":[],"log_on_focus":true}"#,
    )
    .unwrap();

    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::Written);
    let rules = pop_shell_rules(dir.path());
    assert_eq!(
      rules,
      [
        json!({"class": "Gimp"}),
        json!({"class": r"io\.github\.techneut92\.GPClient"})
      ]
    );
    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::Present);

    let text = std::fs::read_to_string(dir.path().join("pop-shell/config.json")).unwrap();
    assert!(
      text.contains(r#""class": "io\\.github\\.techneut92\\.GPClient""#),
      "{text}"
    );
  }

  #[test]
  fn pop_shell_without_its_own_file_is_not_there_and_a_broken_file_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("pop-shell")).unwrap();
    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::NoDesktop);
    assert!(!dir.path().join(POP_SHELL_FILE).exists());

    std::fs::write(dir.path().join(POP_SHELL_FILE), r#"{"float":[]}"#).unwrap();
    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::Written);
    assert_eq!(pop_shell_rules(dir.path()).len(), 1);

    std::fs::write(dir.path().join("pop-shell/config.json"), "{ not json").unwrap();
    assert_eq!(pop_shell(dir.path()).unwrap(), Outcome::Unparseable);
    assert_eq!(
      std::fs::read_to_string(dir.path().join("pop-shell/config.json")).unwrap(),
      "{ not json"
    );
  }

  #[test]
  fn cosmic_rule_is_appended_keeping_comments_and_other_rules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(COSMIC_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = "[\n\t// mine\n\t(appid: \"Gimp\", title: \".*\", enabled: true),\n\t(\n\t\tappid: \"\",\n\t\ttitle: \"Steam\",\n\t\tenabled: false\n\t)\n]\n";
    std::fs::write(&path, original).unwrap();

    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Written);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("[\n\t// mine\n\t(appid: \"Gimp\""), "{text}");
    let rules: Vec<CosmicRule> = ron::from_str(&text).unwrap();
    let appids: Vec<_> = rules.iter().map(|r| r.appid.as_str()).collect();
    assert_eq!(appids, ["Gimp", "", COSMIC_APPID]);
    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Present);
  }

  #[test]
  fn cosmic_creates_the_file_and_leaves_a_broken_one_alone() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(cosmic(dir.path(), "pop:COSMIC").unwrap(), Outcome::Written);
    let path = dir.path().join(COSMIC_FILE);
    let rules: Vec<CosmicRule> = ron::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(rules.len(), 1);

    std::fs::write(&path, "[ (appid: ").unwrap();
    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Unparseable);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[ (appid: ");

    std::fs::write(&path, "[]").unwrap();
    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Written);
    assert_eq!(
      std::fs::read_to_string(&path).unwrap(),
      format!("[\n    {COSMIC_RULE},\n]")
    );
  }

  /// A dotfiles setup: both rule files link into another dir.
  fn linked(root: &Path, targets: [&Path; 2]) -> Vec<PathBuf> {
    let links = vec![root.join(POP_SHELL_FILE), root.join(COSMIC_FILE)];
    for (link, target) in links.iter().zip(targets) {
      std::fs::create_dir_all(link.parent().unwrap()).unwrap();
      std::os::unix::fs::symlink(target, link).unwrap();
    }
    links
  }

  #[test]
  fn a_symlinked_rule_file_is_written_through_and_stays_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap();
    let targets = [dotfiles.join("pop-shell.json"), dotfiles.join("tiling")];
    std::fs::write(&targets[0], r#"{"float":[]}"#).unwrap();
    std::fs::write(&targets[1], "[]").unwrap();
    std::fs::set_permissions(&targets[0], std::fs::Permissions::from_mode(0o640)).unwrap();
    let config = dir.path().join("config");
    let links = linked(&config, [&targets[0], &targets[1]]);

    assert_eq!(pop_shell(&config).unwrap(), Outcome::Written);
    assert_eq!(cosmic(&config, "COSMIC").unwrap(), Outcome::Written);
    for (link, target) in links.iter().zip(&targets) {
      assert!(std::fs::symlink_metadata(link).unwrap().file_type().is_symlink());
      assert_eq!(std::fs::read_link(link).unwrap(), *target);
    }
    assert_eq!(pop_shell_rules(&config).len(), 1);
    let rules: Vec<CosmicRule> = ron::from_str(&std::fs::read_to_string(&targets[1]).unwrap()).unwrap();
    assert_eq!(rules.len(), 1);
    let mode = std::fs::metadata(&targets[0]).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640);
    assert_eq!(std::fs::read_dir(&dotfiles).unwrap().count(), 2, "a temp file was left");
    assert_eq!(pop_shell(&config).unwrap(), Outcome::Present);
    assert_eq!(cosmic(&config, "COSMIC").unwrap(), Outcome::Present);
  }

  #[test]
  fn a_dangling_rule_link_counts_as_a_missing_file_at_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let dotfiles = dir.path().join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap();
    let targets = [dotfiles.join("pop-shell.json"), dotfiles.join("tiling")];
    let config = dir.path().join("config");
    let links = linked(&config, [&targets[0], &targets[1]]);

    assert_eq!(pop_shell(&config).unwrap(), Outcome::NoDesktop);
    assert_eq!(cosmic(&config, "COSMIC").unwrap(), Outcome::Written);
    assert!(!targets[0].exists());
    let rules: Vec<CosmicRule> = ron::from_str(&std::fs::read_to_string(&targets[1]).unwrap()).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(std::fs::read_link(&links[1]).unwrap(), targets[1]);
  }

  #[test]
  fn a_link_whose_target_cannot_be_reached_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside-the-grants");
    let targets = [outside.join("config.json"), outside.join("tiling")];
    let links = linked(dir.path(), [&targets[0], &targets[1]]);

    assert!(pop_shell(dir.path()).is_err());
    assert!(cosmic(dir.path(), "COSMIC").is_err());
    for (link, target) in links.iter().zip(&targets) {
      assert_eq!(std::fs::read_link(link).unwrap(), *target);
    }
    assert!(!outside.exists());
  }

  /// The layout cosmic-config writes when the user edits the list in COSMIC Settings.
  #[test]
  fn the_layout_cosmic_settings_writes_takes_the_rule() {
    let custom = "[\n    (\n        appid: \"Gimp\",\n        title: \".*\",\n        enabled: true,\n    ),\n]";
    let updated = cosmic_insert(custom).unwrap().unwrap();
    assert!(
      updated.ends_with(&format!("    ),\n    {COSMIC_RULE},\n]")),
      "{updated}"
    );
    let rules: Vec<CosmicRule> = ron::from_str(&updated).unwrap();
    let appids: Vec<_> = rules.iter().map(|r| r.appid.as_str()).collect();
    assert_eq!(appids, ["Gimp", COSMIC_APPID]);
  }

  #[test]
  fn the_rc_entry_is_replaced_and_the_other_rules_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(COSMIC_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mine = "    (appid: \"Gimp\", title: \".*\", enabled: true),\n";
    std::fs::write(&path, format!("[\n{mine}    {COSMIC_RC_RULE},\n]\n")).unwrap();

    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Written);
    assert_eq!(
      std::fs::read_to_string(&path).unwrap(),
      format!("[\n{mine}    {COSMIC_RULE},\n]\n")
    );
    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Present);
  }

  #[test]
  fn a_rule_the_user_disabled_stays_disabled() {
    let disabled = COSMIC_RULE.replace("enabled: true", "enabled: false");
    let text = format!("[\n    {disabled},\n]\n");
    assert_eq!(cosmic_insert(&text), Ok(None));
  }

  /// cosmic-comp cannot read an entry without `title` and `enabled`, and then drops the whole list.
  #[test]
  fn a_list_cosmic_comp_cannot_read_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(COSMIC_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let unreadable = "[\n\t(appid: \"Gimp\", titles: [\".*\"]),\n]\n";
    std::fs::write(&path, unreadable).unwrap();

    assert_eq!(cosmic(dir.path(), "COSMIC").unwrap(), Outcome::Unparseable);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), unreadable);
  }
}
