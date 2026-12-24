//! How this app updates and restarts, by how it is installed (design 1.16, R20).

use std::path::PathBuf;

use super::script::{CHECKSUM_MISMATCH, Exit, SHELL, quote, verified_download};
use super::updates::{self, APP};
use super::{
  FlatpakInstall, FlatpakOrigin, FlatpakScope, InstallKind, ManualUpdate, Release, RunningAs, SelfUpdateOutcome,
  UpdateState, install,
};
use crate::APP_ID;

/// The branch of the release bundles (`flatpak build-bundle` in `release.yaml`).
pub(crate) const BUNDLE_BRANCH: &str = "master";

/// The bundle for this machine; it carries the arch (GH #25).
pub(crate) fn bundle() -> String {
  format!("{APP_ID}-{}.flatpak", std::env::consts::ARCH)
}

/// The installer of `version` for Windows, which brings the backend too.
#[cfg(windows)]
pub(crate) fn installer(version: &str) -> String {
  format!("gp-client-{version}-x64-setup.exe")
}

fn scope_flag(scope: Option<FlatpakScope>) -> String {
  scope.map(|scope| format!(" {}", scope.flag())).unwrap_or_default()
}

/// How to update this app by hand on a `kind` of host. Only a bundle install gets the bundle, the one
/// of the release the self-update installs, so an unknown origin is never replaced by one; curl goes
/// in first where the install table says it may be missing. A native package gets its package
/// manager's upgrade only when it came from a repository that carries GP Client; anything else, the
/// release page, as the update button opens it.
pub(crate) fn manual_update(running_as: &RunningAs, kind: Option<InstallKind>, updates: &UpdateState) -> ManualUpdate {
  match running_as {
    RunningAs::Flatpak(FlatpakInstall {
      origin: FlatpakOrigin::Bundle,
      scope,
      ..
    }) => {
      let base = found(updates).map_or_else(
        || format!("{}/latest/download", APP.releases()),
        |release| APP.download(&release.version),
      );
      let bundle = bundle();
      ManualUpdate::Command(format!(
        "{} && flatpak install{} --reinstall -y ./{bundle}",
        install::manual_download(kind, &format!("{base}/{bundle}")),
        scope_flag(*scope)
      ))
    }
    RunningAs::Flatpak(FlatpakInstall { scope, .. }) => {
      ManualUpdate::Command(format!("flatpak update{} {APP_ID}", scope_flag(*scope)))
    }
    RunningAs::Package { from_repository: true } if let Some(command) = kind.and_then(install::app_upgrade) => {
      ManualUpdate::Command(command.to_owned())
    }
    RunningAs::Package { .. } | RunningAs::Source | RunningAs::Other => {
      ManualUpdate::ReleasePage(release_page(updates))
    }
    #[cfg(windows)]
    RunningAs::Installer => ManualUpdate::ReleasePage(release_page(updates)),
  }
}

/// The page of the latest release once a lookup found it, else the latest-release redirect.
pub(crate) fn release_page(updates: &UpdateState) -> String {
  found(updates).map_or_else(|| format!("{}/latest", APP.releases()), |release| release.url.clone())
}

/// The newest GP Client release by SemVer, once a lookup found it; GitHub's latest release may be
/// another one.
fn found(updates: &UpdateState) -> Option<&Release> {
  updates.app.as_ref()?.as_ref().ok()
}

/// Downloads the bundle of `version`, checks it against `SHA256SUMS` and installs it over the running
/// installation (R19); `None` for a version that is no SemVer. It runs as the user, who cannot install
/// a missing curl, so a host without one fails with what is missing and installs nothing.
pub(crate) fn self_update_script(version: &str, scope: FlatpakScope) -> Option<String> {
  updates::parse_version(version)?;
  let bundle = bundle();
  let mut script = verified_download(&APP.download(version), &bundle);
  script.push_str(&format!(
    "flatpak install {} --reinstall --assumeyes ./{} || exit 1\n",
    scope.flag(),
    quote(&bundle)
  ));
  Some(script)
}

pub(crate) fn self_update_outcome(exit: &Exit) -> SelfUpdateOutcome {
  match exit.code {
    Some(0) => SelfUpdateOutcome::Installed,
    Some(CHECKSUM_MISMATCH) => SelfUpdateOutcome::ChecksumMismatch,
    _ => SelfUpdateOutcome::Failed {
      detail: exit.detail.clone(),
    },
  }
}

/// Started on the host; it outlives this process, which exits first.
pub(crate) fn restart_argv(scope: Option<FlatpakScope>) -> Vec<String> {
  let run = format!("sleep 1; flatpak run{} {APP_ID}", scope_flag(scope));
  vec![SHELL.into(), "-c".into(), run]
}

/// Replaces this process with the binary at `exe`, which an upgrade may have replaced on disk. Returns
/// only on failure, with what went wrong.
#[cfg(unix)]
pub(crate) fn reexec(exe: Option<PathBuf>) -> String {
  use std::os::unix::process::CommandExt;

  let Some(exe) = exe else {
    return "the running binary is unknown".into();
  };
  let path = exe.to_string_lossy();
  let path = path.strip_suffix(" (deleted)").unwrap_or(&path);
  std::process::Command::new(path).exec().to_string()
}

/// Windows cannot replace a process, so this one ends once the new one runs.
#[cfg(windows)]
pub(crate) fn reexec(exe: Option<PathBuf>) -> String {
  let Some(exe) = exe else {
    return "the running binary is unknown".into();
  };
  match std::process::Command::new(exe).spawn() {
    Ok(_) => std::process::exit(0),
    Err(e) => e.to_string(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  #[cfg(unix)]
  use crate::system::script::{NO_CURL, harness};

  const ARCH: &str = std::env::consts::ARCH;

  fn flatpak(origin: FlatpakOrigin, scope: Option<FlatpakScope>) -> RunningAs {
    RunningAs::Flatpak(FlatpakInstall {
      origin,
      scope,
      branch: Some(BUNDLE_BRANCH.into()),
      runtime: None,
    })
  }

  fn found(version: &str) -> UpdateState {
    UpdateState {
      app: Some(Ok(Release {
        version: version.into(),
        url: format!("https://github.com/techneut92/gp-client/releases/tag/v{version}"),
      })),
      ..UpdateState::default()
    }
  }

  const COPR: RunningAs = RunningAs::Package { from_repository: true };
  const FILE: RunningAs = RunningAs::Package { from_repository: false };

  #[test]
  fn the_manual_update_matches_the_installation() {
    let bundle = format!("io.github.techneut92.GPClient-{ARCH}.flatpak");
    let command = |text: &str| ManualUpdate::Command(text.to_owned());
    let page = ManualUpdate::ReleasePage("https://github.com/techneut92/gp-client/releases/latest".to_owned());
    let cases = [
      (
        flatpak(FlatpakOrigin::Bundle, Some(FlatpakScope::User)),
        None,
        command(&format!(
          "curl --proto =https -fLO https://github.com/techneut92/gp-client/releases/latest/download/{bundle} && flatpak install --user --reinstall -y ./{bundle}"
        )),
      ),
      (
        flatpak(FlatpakOrigin::Bundle, None),
        Some(InstallKind::RpmOstree),
        command(&format!(
          "curl --proto =https -fLO https://github.com/techneut92/gp-client/releases/latest/download/{bundle} && flatpak install --reinstall -y ./{bundle}"
        )),
      ),
      (
        flatpak(FlatpakOrigin::Flathub, Some(FlatpakScope::System)),
        Some(InstallKind::Dnf),
        command("flatpak update --system io.github.techneut92.GPClient"),
      ),
      (
        flatpak(FlatpakOrigin::Unknown, Some(FlatpakScope::User)),
        None,
        command("flatpak update --user io.github.techneut92.GPClient"),
      ),
      (COPR, Some(InstallKind::Dnf), command("sudo dnf upgrade gp-client")),
      (FILE, Some(InstallKind::Dnf), page.clone()),
      (COPR, Some(InstallKind::Pacman), page.clone()),
      (COPR, None, page.clone()),
      (RunningAs::Source, Some(InstallKind::Dnf), page.clone()),
      (RunningAs::Other, Some(InstallKind::Dnf), page),
    ];
    for (running_as, kind, expected) in cases {
      assert_eq!(
        manual_update(&running_as, kind, &UpdateState::default()),
        expected,
        "{running_as:?} {kind:?}"
      );
    }
  }

  /// Only COPR carries GP Client, for dnf and rpm-ostree. A package installed from a release asset,
  /// the rpm included, is foreign to every repository and its upgrade finds nothing, so it gets the
  /// release page the update button opens; `rpm-ostree upgrade` would update the image and leave a
  /// local layer as it is.
  #[test]
  fn a_native_package_without_a_repository_updates_from_the_release_page() {
    let updates = found("2.1.0");
    let page = ManualUpdate::ReleasePage(release_page(&updates));
    for kind in InstallKind::ALL {
      let expected = match kind {
        InstallKind::RpmOstree => ManualUpdate::Command("sudo rpm-ostree upgrade".to_owned()),
        InstallKind::Dnf => ManualUpdate::Command("sudo dnf upgrade gp-client".to_owned()),
        InstallKind::Apt | InstallKind::Pacman | InstallKind::Zypper | InstallKind::Apk => page.clone(),
      };
      assert_eq!(manual_update(&COPR, Some(kind), &updates), expected, "{kind:?}");
      assert_eq!(manual_update(&FILE, Some(kind), &updates), page, "{kind:?}");
    }
    assert_eq!(
      release_page(&updates),
      "https://github.com/techneut92/gp-client/releases/tag/v2.1.0"
    );
  }

  /// Once a lookup answered, the bundle is the one of the release it found, which the self-update
  /// would install, not of the release GitHub marks as latest; a failed lookup keeps the redirect.
  #[test]
  fn the_manual_bundle_update_names_the_release_a_lookup_found() {
    let bundle = format!("io.github.techneut92.GPClient-{ARCH}.flatpak");
    let running_as = flatpak(FlatpakOrigin::Bundle, Some(FlatpakScope::System));
    assert_eq!(
      manual_update(&running_as, None, &found("2.1.0")),
      ManualUpdate::Command(format!(
        "curl --proto =https -fLO https://github.com/techneut92/gp-client/releases/download/v2.1.0/{bundle} && flatpak install --system --reinstall -y ./{bundle}"
      ))
    );
    let failed = UpdateState {
      app: Some(Err(crate::system::UpdateCheckError::Unreachable)),
      ..UpdateState::default()
    };
    let ManualUpdate::Command(command) = manual_update(&running_as, None, &failed) else {
      panic!("a bundle install updates by a command");
    };
    assert!(command.contains("/releases/latest/download/"), "{command}");
  }

  /// The self-update runs as the user and cannot install curl: without it, nothing is downloaded or
  /// installed and the failure names curl. The manual step installs curl first on the hosts the install
  /// table says may lack it.
  #[cfg(unix)]
  #[test]
  fn a_host_without_curl_is_told_what_is_missing() {
    let script = self_update_script("2.1.0", FlatpakScope::User).unwrap();
    let (code, log) = harness(&script, None, Some("no-curl"));
    assert_eq!(code, Some(1), "{log}");
    assert_eq!(log.trim(), NO_CURL);

    let bundle = format!("io.github.techneut92.GPClient-{ARCH}.flatpak");
    let running_as = flatpak(FlatpakOrigin::Bundle, Some(FlatpakScope::User));
    for (kind, install) in [
      (
        InstallKind::Apt,
        "sudo apt-get -o DPkg::Lock::Timeout=120 install curl && ",
      ),
      (InstallKind::Apk, "sudo apk add curl && "),
      (InstallKind::Dnf, ""),
      (InstallKind::Pacman, ""),
    ] {
      assert_eq!(
        manual_update(&running_as, Some(kind), &found("2.1.0")),
        ManualUpdate::Command(format!(
          "{install}curl --proto =https -fLO https://github.com/techneut92/gp-client/releases/download/v2.1.0/{bundle} && flatpak install --user --reinstall -y ./{bundle}"
        )),
        "{kind:?}"
      );
    }
  }

  #[test]
  fn the_release_page_is_the_latest_known() {
    assert_eq!(
      release_page(&UpdateState::default()),
      "https://github.com/techneut92/gp-client/releases/latest"
    );
    assert_eq!(
      release_page(&found("2.1.0")),
      "https://github.com/techneut92/gp-client/releases/tag/v2.1.0"
    );
  }

  /// R19 for the bundle: the same checked download, then `flatpak install` into the running
  /// installation.
  #[cfg(unix)]
  #[test]
  fn the_self_update_checks_the_bundle_and_keeps_the_installation() {
    let script = self_update_script("2.1.0", FlatpakScope::User).unwrap();
    let bundle = format!("io.github.techneut92.GPClient-{ARCH}.flatpak");
    assert!(
      script.contains(&format!(
        "'https://github.com/techneut92/gp-client/releases/download/v2.1.0/{bundle}'"
      )),
      "{script}"
    );
    assert!(
      script.contains(&format!("flatpak install --user --reinstall --assumeyes ./'{bundle}'")),
      "{script}"
    );
    assert!(
      self_update_script("2.1.0", FlatpakScope::System)
        .unwrap()
        .contains("flatpak install --system ")
    );
    assert_eq!(self_update_script("../2.1.0", FlatpakScope::User), None);

    let (code, log) = harness(&script, None, None);
    assert_eq!(code, Some(0), "{log}");
    let (code, _) = harness(&script, None, Some("tampered"));
    let exit = Exit {
      code,
      detail: String::new(),
    };
    assert_eq!(self_update_outcome(&exit), SelfUpdateOutcome::ChecksumMismatch);
  }

  #[test]
  fn self_update_exits_map_to_outcomes() {
    let exit = |code| Exit {
      code,
      detail: "error: no space".into(),
    };
    let failed = SelfUpdateOutcome::Failed {
      detail: "error: no space".into(),
    };
    assert_eq!(self_update_outcome(&exit(Some(0))), SelfUpdateOutcome::Installed);
    assert_eq!(self_update_outcome(&exit(Some(4))), SelfUpdateOutcome::ChecksumMismatch);
    assert_eq!(self_update_outcome(&exit(Some(1))), failed);
    assert_eq!(self_update_outcome(&exit(None)), failed);
  }

  #[test]
  fn a_flatpak_restart_runs_the_same_installation() {
    assert_eq!(
      restart_argv(Some(FlatpakScope::System)),
      [
        "/bin/sh",
        "-c",
        "sleep 1; flatpak run --system io.github.techneut92.GPClient"
      ]
    );
    assert_eq!(
      restart_argv(None),
      ["/bin/sh", "-c", "sleep 1; flatpak run io.github.techneut92.GPClient"]
    );
  }
}
