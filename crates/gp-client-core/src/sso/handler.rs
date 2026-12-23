//! The handler of the `globalprotectcallback:` links that a browser sign-in ends with (design 2.8), registered just
//! in time.

use std::path::{Path, PathBuf};

use crate::APP_ID;
use crate::session::snapshot::HandlerStatus;

const SCHEME_MIME: &str = "x-scheme-handler/globalprotectcallback";

fn desktop_id() -> String {
  format!("{APP_ID}.desktop")
}

/// Where the registration runs: on the host in the Flatpak.
pub(crate) struct HandlerEnv<'a> {
  pub flatpak: bool,
  pub current_desktop: &'a str,
  /// The host's `~/.config`, where `<desktop>-mimeapps.list` overrides live.
  pub config_dir: Option<&'a Path>,
}

async fn tool(env: &HandlerEnv<'_>, program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
  let mut command = if env.flatpak {
    let mut command = tokio::process::Command::new("flatpak-spawn");
    command.arg("--host").arg(program);
    command
  } else {
    tokio::process::Command::new(program)
  };
  command
    .args(args)
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true)
    .output()
    .await
}

async fn query(env: &HandlerEnv<'_>) -> std::io::Result<String> {
  let output = tool(env, "xdg-mime", &["query", "default", SCHEME_MIME]).await?;
  Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Makes GP Client the `globalprotectcallback:` handler (upstream-auth 3.21); never edits a file.
pub(crate) async fn register(env: &HandlerEnv<'_>) -> HandlerStatus {
  if env.current_desktop.to_ascii_lowercase().contains("lxqt")
    && !tool(env, "qtxdg-mat", &["defapp", "--help"])
      .await
      .is_ok_and(|output| output.status.success())
  {
    return HandlerStatus::LxqtToolMissing;
  }
  let ours = desktop_id();
  match query(env).await {
    Ok(current) if current == ours => return HandlerStatus::Registered,
    Ok(_) => {}
    Err(e) => {
      tracing::warn!("xdg-mime not run, so the sign-in link handler is unchecked: {e}");
      return HandlerStatus::Registered;
    }
  }
  match tool(env, "xdg-mime", &["default", &ours, SCHEME_MIME]).await {
    Ok(output) if !output.status.success() => tracing::warn!("xdg-mime default failed: {}", output.status),
    Err(e) => tracing::warn!("xdg-mime default not run: {e}"),
    Ok(_) => {}
  }
  match query(env).await {
    Ok(current) if current == ours => HandlerStatus::Registered,
    _ => {
      let (file, line) = env
        .config_dir
        .and_then(|dir| find_override(dir, env.current_desktop, &ours))
        .unwrap_or_else(|| {
          (
            env.config_dir.unwrap_or(Path::new("~/.config")).join("mimeapps.list"),
            0,
          )
        });
      HandlerStatus::Override { file, line }
    }
  }
}

/// The first `[Default Applications]` entry for the scheme that names another handler, in the
/// desktop-specific lists first, then `mimeapps.list`; the line is 1-based.
fn find_override(dir: &Path, current_desktop: &str, ours: &str) -> Option<(PathBuf, u32)> {
  let mut files: Vec<PathBuf> = current_desktop
    .split(':')
    .filter(|d| !d.is_empty())
    .map(|d| dir.join(format!("{}-mimeapps.list", d.to_ascii_lowercase())))
    .collect();
  files.push(dir.join("mimeapps.list"));
  files.into_iter().find_map(|file| {
    let text = std::fs::read_to_string(&file).ok()?;
    let mut defaults = false;
    for (index, line) in text.lines().enumerate() {
      let line = line.trim();
      if line.starts_with('[') {
        defaults = line == "[Default Applications]";
      } else if defaults
        && let Some(value) = line
          .strip_prefix(SCHEME_MIME)
          .and_then(|r| r.trim_start().strip_prefix('='))
        && value.split(';').next().map(str::trim) != Some(ours)
      {
        return Some((file.clone(), u32::try_from(index + 1).unwrap_or(u32::MAX)));
      }
    }
    None
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn overrides_are_found_not_edited() {
    let dir = tempfile::tempdir().unwrap();
    let list = "[Added Associations]\nx-scheme-handler/globalprotectcallback=io.github.techneut92.GPClient.desktop;\n\
                [Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/globalprotectcallback=gpclient.desktop;\n";
    std::fs::write(dir.path().join("cosmic-mimeapps.list"), list).unwrap();
    let found = find_override(dir.path(), "COSMIC", "io.github.techneut92.GPClient.desktop");
    assert_eq!(found, Some((dir.path().join("cosmic-mimeapps.list"), 5)));
    assert_eq!(
      std::fs::read_to_string(dir.path().join("cosmic-mimeapps.list")).unwrap(),
      list
    );
    assert_eq!(
      find_override(dir.path(), "GNOME", "io.github.techneut92.GPClient.desktop"),
      None
    );
  }
}
