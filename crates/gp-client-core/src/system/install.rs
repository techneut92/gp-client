//! The backend install (design 1.16): one recipe per install kind renders both the manual steps the
//! backend screen shows and the script pkexec runs.

use super::script::{CHECKSUM_MISMATCH, Exit, MANUAL_CURL, RESTART_PENDING, quote, verified_download};
use super::updates::{self, BACKEND};
use super::{InstallKind, InstallOption, InstallOutcome, InstallStep, StepAction};

macro_rules! package {
  () => {
    "globalprotect-openconnect-dw"
  };
}

/// GP Client's own package, which COPR carries.
macro_rules! app_package {
  () => {
    "gp-client"
  };
}

macro_rules! lock_wait {
  () => {
    "120"
  };
}

macro_rules! apk_deps {
  () => {
    concat!(".", package!(), "-deps")
  };
}

/// Runs a script as root. pkexec goes by its path, so nothing on the caller's `PATH` runs instead.
pub(crate) const AS_ROOT: &[&str] = &["/usr/bin/pkexec"];
const STOP_IDLE: &str = "gpservice --stop-idle";
/// apt-get and zypper fail at once on a lock that another program holds, such as unattended-upgrades
/// or PackageKit after login, unless told to wait; both wait up to two minutes.
const APT_INSTALL: &str = concat!("apt-get -o DPkg::Lock::Timeout=", lock_wait!(), " install");
/// pkexec: the dialog was dismissed, or authentication failed.
const CANCELLED: [i32; 2] = [126, 127];
const RPM_QUERY: &str = concat!("rpm -q --qf '%{VERSION}\\n' ", package!());
/// An awk program over a [`Recipe::query`] that succeeds when a version in it is newer than `want` by
/// its first three numbers. An epoch is skipped; a pre-release or another package release of the same
/// version is not newer, so the package manager still runs for those.
const NEWER_INSTALLED: &str = "{ v = $NF; sub(/^[0-9]+:/, \"\", v) } v !~ /^[0-9]/ { next } { split(v, have, /[^0-9]+/); split(want, w, /[^0-9]+/); for (i = 1; i <= 3; i++) if (have[i] + 0 != w[i] + 0) { if (have[i] + 0 > w[i] + 0) newer = 1; break } } END { exit !newer }";
/// The dependencies in an apk's `.PKGINFO`, without the paths and conflicts that `apk add` does not take.
const APK_DEPENDS: &str = r#"awk '$1 == "depend" && $3 !~ /^[!\/]/ { print $3 }'"#;

struct Recipe {
  kind: InstallKind,
  /// The release asset of a version for this machine.
  asset: fn(&str) -> String,
  /// The install command; the package follows it.
  install: &'static str,
  /// What the script adds to `install` and `repo_install`, since nobody answers them.
  assume_yes: Option<&'static str>,
  /// The exit codes of `install` after which the package is installed.
  installed: &'static [i32],
  /// Installs from the distribution's repositories; set where curl, which the download needs, may be
  /// missing.
  repo_install: Option<&'static str>,
  /// Set where `install` turns off the signature checks for its whole transaction.
  deps_first: Option<DepsFirst>,
  /// Prints the installed backend's version as the last word of a line, and nothing else that starts
  /// with a digit. Only the script asks it, for [`NEWER_INSTALLED`].
  query: &'static str,
  manual: Manual,
  end: End,
  /// Updates GP Client from the repository that carries it; `None` where only the release assets do
  /// (design 5.9, 13.7).
  app_upgrade: Option<AppUpgrade>,
}

/// How GP Client updates where a repository carries it, COPR for dnf and rpm-ostree. The release
/// assets ship an rpm too (design 5.9, 13.7), and an upgrade finds nothing for a package installed
/// from a file, so the host is asked where the installed package came from.
struct AppUpgrade {
  /// The manual command.
  command: &'static str,
  /// Asks the package manager, as the user and offline, about the installed GP Client.
  source: &'static [&'static str],
  /// Whether the output of `source` names a repository the package came from.
  from_repository: fn(&str) -> bool,
}

/// The package's dependencies go in first from the repositories, signatures checked, and the package
/// then installs with the network off, so no index or package arrives under the relaxed checks.
struct DepsFirst {
  /// Installs the dependencies of the package at the shell word it is given.
  add: fn(&str) -> String,
  /// Drops what `add` put in the world, once the package holds its dependencies.
  remove: &'static str,
}

/// How the manual steps install: straight from the release URL, or a downloaded file.
enum Manual {
  FromUrl(StepAction),
  Downloaded(StepAction),
}

/// What makes the installed binary the running one.
#[derive(PartialEq, Eq)]
enum End {
  StopIdle,
  /// The booted deployment still holds the old binary.
  Reboot,
}

const RECIPES: [Recipe; 6] = [
  Recipe {
    kind: InstallKind::RpmOstree,
    asset: rpm,
    // One transaction replaces a layered backend, so a failed install leaves the old one in place.
    install: concat!("rpm-ostree install --idempotent --uninstall=", package!()),
    assume_yes: Some("-y"),
    installed: &[0],
    repo_install: None,
    deps_first: None,
    query: RPM_QUERY,
    manual: Manual::Downloaded(StepAction::Layer),
    end: End::Reboot,
    app_upgrade: Some(AppUpgrade {
      command: "sudo rpm-ostree upgrade",
      source: &["rpm-ostree", "status", "--json"],
      from_repository: layered_from_repository,
    }),
  },
  Recipe {
    kind: InstallKind::Dnf,
    asset: rpm,
    install: "dnf install",
    assume_yes: Some("-y"),
    installed: &[0],
    repo_install: None,
    deps_first: None,
    query: RPM_QUERY,
    manual: Manual::FromUrl(StepAction::InstallFromRelease),
    end: End::StopIdle,
    app_upgrade: Some(AppUpgrade {
      command: concat!("sudo dnf upgrade ", app_package!()),
      // Every repository off: dnf answers from its own records, without metadata or the network.
      source: &[
        "dnf",
        "repoquery",
        "--disablerepo=*",
        "--installed",
        "--queryformat",
        "%{from_repo}\n",
        app_package!(),
      ],
      from_repository: dnf_repository,
    }),
  },
  Recipe {
    kind: InstallKind::Apt,
    asset: deb,
    install: APT_INSTALL,
    assume_yes: Some("-y"),
    installed: &[0],
    repo_install: Some(APT_INSTALL),
    deps_first: None,
    query: concat!(
      "dpkg-query -W -f='${db:Status-Status} ${Version}\\n' ",
      package!(),
      " | grep '^installed '"
    ),
    manual: Manual::Downloaded(StepAction::InstallIt),
    end: End::StopIdle,
    app_upgrade: None,
  },
  Recipe {
    kind: InstallKind::Pacman,
    asset: pkg_tar_zst,
    install: "pacman -U",
    assume_yes: Some("--noconfirm"),
    installed: &[0],
    repo_install: None,
    deps_first: None,
    query: concat!("pacman -Q ", package!()),
    manual: Manual::FromUrl(StepAction::InstallPackage),
    end: End::StopIdle,
    app_upgrade: None,
  },
  Recipe {
    kind: InstallKind::Zypper,
    asset: rpm,
    // The release RPMs are unsigned; SHA256SUMS is their check. 102, 103, 106 and 107 report
    // something beside a completed install, such as a repository that could not be refreshed.
    install: concat!(
      "ZYPP_LOCK_TIMEOUT=",
      lock_wait!(),
      " zypper install --allow-unsigned-rpm"
    ),
    assume_yes: Some("-y"),
    installed: &[0, 102, 103, 106, 107],
    repo_install: None,
    deps_first: None,
    query: RPM_QUERY,
    manual: Manual::FromUrl(StepAction::InstallFromRelease),
    end: End::StopIdle,
    app_upgrade: None,
  },
  Recipe {
    kind: InstallKind::Apk,
    asset: apk,
    // The release package is unsigned, and apk takes `--allow-untrusted` for every index and package of
    // the transaction; SHA256SUMS is the package's check.
    install: "apk add --allow-untrusted --no-network",
    assume_yes: None,
    installed: &[0],
    repo_install: Some("apk add"),
    deps_first: Some(DepsFirst {
      add: apk_deps,
      remove: concat!("apk del ", apk_deps!()),
    }),
    query: concat!("apk info -e -v ", package!(), " | sed 's/^", package!(), "-//'"),
    manual: Manual::Downloaded(StepAction::InstallIt),
    end: End::StopIdle,
    app_upgrade: None,
  },
];

fn rpm(version: &str) -> String {
  format!("{}-{version}-1.{}.rpm", package!(), std::env::consts::ARCH)
}

fn deb(version: &str) -> String {
  let arch = match std::env::consts::ARCH {
    "x86_64" => "amd64",
    "aarch64" => "arm64",
    other => other,
  };
  format!("{}_{version}-1_{arch}.deb", package!())
}

fn pkg_tar_zst(version: &str) -> String {
  format!("{}-{version}-1-{}.pkg.tar.zst", package!(), std::env::consts::ARCH)
}

fn apk(version: &str) -> String {
  format!("{}-{version}-r1-{}.apk", package!(), std::env::consts::ARCH)
}

fn apk_deps(package: &str) -> String {
  format!(
    concat!("apk add --virtual ", apk_deps!(), " $(tar -xzOf {} .PKGINFO | {})"),
    package, APK_DEPENDS
  )
}

/// dnf names the repository it installed a package from, `@commandline` for a file, and nothing, or
/// `@System`, for a package it did not install.
fn dnf_repository(output: &str) -> bool {
  output
    .lines()
    .map(str::trim)
    .find(|line| !line.is_empty())
    .is_some_and(|repo| !repo.starts_with('@'))
}

/// `rpm-ostree status --json` lists what the booted deployment layers from repositories by name in
/// `requested-packages`, and what it layers from files in `requested-local-packages`.
fn layered_from_repository(output: &str) -> bool {
  let Ok(status) = serde_json::from_str::<serde_json::Value>(output) else {
    return false;
  };
  status["deployments"]
    .as_array()
    .into_iter()
    .flatten()
    .find(|deployment| deployment["booted"] == true)
    .and_then(|booted| booted["requested-packages"].as_array())
    .is_some_and(|packages| packages.iter().any(|package| package == app_package!()))
}

fn recipe(kind: InstallKind) -> &'static Recipe {
  RECIPES
    .iter()
    .find(|recipe| recipe.kind == kind)
    .expect("every package manager has a recipe")
}

/// The program of the backend for Windows, which puts itself in the place of the installed one.
#[cfg(windows)]
pub(crate) fn program(version: &str) -> String {
  format!("gpservice-{version}-x64.exe")
}

#[cfg(windows)]
pub(crate) fn assets(version: &str) -> Vec<String> {
  vec![program(version)]
}

/// Every release asset of `version` that an install kind downloads on this machine.
#[cfg(unix)]
pub(crate) fn assets(version: &str) -> Vec<String> {
  let mut assets: Vec<String> = RECIPES.iter().map(|recipe| (recipe.asset)(version)).collect();
  assets.sort_unstable();
  assets.dedup();
  assets
}

/// The manual steps of every kind for `version`, in the order of [`InstallKind::ALL`].
pub(crate) fn options(version: &str) -> Vec<InstallOption> {
  InstallKind::ALL
    .into_iter()
    .map(|kind| InstallOption {
      kind,
      steps: steps(recipe(kind), version),
    })
    .collect()
}

fn steps(recipe: &Recipe, version: &str) -> Vec<InstallStep> {
  let step = |action, command: String| InstallStep { action, command };
  let file = (recipe.asset)(version);
  let url = format!("{}/{file}", BACKEND.download(version));
  let mut steps = match recipe.manual {
    Manual::FromUrl(action) => vec![step(action, manual_install(recipe, &url))],
    Manual::Downloaded(action) => {
      vec![
        step(StepAction::Download, manual_download(Some(recipe.kind), &url)),
        step(action, manual_install(recipe, &format!("./{file}"))),
      ]
    }
  };
  steps.push(match recipe.end {
    End::StopIdle => step(StepAction::RestartService, format!("sudo {STOP_IDLE}")),
    End::Reboot => step(StepAction::Reboot, "systemctl reboot".to_owned()),
  });
  steps
}

/// Downloads `url` by hand into the working directory, after installing curl on a `kind` of host that
/// may lack it.
pub(crate) fn manual_download(kind: Option<InstallKind>, url: &str) -> String {
  match kind.and_then(|kind| recipe(kind).repo_install) {
    Some(repo) => format!("sudo {repo} curl && {MANUAL_CURL} {url}"),
    None => format!("{MANUAL_CURL} {url}"),
  }
}

fn manual_install(recipe: &Recipe, package: &str) -> String {
  let install = format!("sudo {} {package}", recipe.install);
  match &recipe.deps_first {
    Some(deps) => format!("sudo {} && {install} && sudo {}", (deps.add)(package), deps.remove),
    None => install,
  }
}

/// The script pkexec runs for `kind`; `None` for a version that is no SemVer. A newer backend that is
/// already installed stays: the script then only makes it the running one, since the package manager
/// would refuse the older package or downgrade to it.
pub(crate) fn script(kind: InstallKind, version: &str) -> Option<String> {
  updates::parse_version(version)?;
  let recipe = recipe(kind);
  let file = (recipe.asset)(version);
  let unattended = |command: &str| {
    recipe
      .assume_yes
      .map_or_else(|| command.to_owned(), |yes| format!("{command} {yes}"))
  };
  let mut script = format!(
    "if ! {{ {}; }} 2>/dev/null | awk -v want={} '{NEWER_INSTALLED}'; then\n",
    recipe.query,
    quote(version)
  );
  if let Some(repo) = recipe.repo_install {
    script.push_str(&format!(
      "command -v curl >/dev/null 2>&1 || {} curl || exit 1\n",
      unattended(repo)
    ));
  }
  script.push_str(&verified_download(&BACKEND.download(version), &file));
  let package = format!("./{}", quote(&file));
  if let Some(deps) = &recipe.deps_first {
    script.push_str(&format!("{} || exit 1\n", unattended(&(deps.add)(&package))));
  }
  script.push_str(&format!("{} {package}\ncode=$?\n", unattended(recipe.install)));
  if let Some(deps) = &recipe.deps_first {
    script.push_str(&format!("{} >/dev/null 2>&1\n", deps.remove));
  }
  let installed = recipe
    .installed
    .iter()
    .map(i32::to_string)
    .collect::<Vec<_>>()
    .join("|");
  script.push_str(&format!("case $code in {installed}) ;; *) exit 1 ;; esac\nfi\n"));
  if recipe.end == End::StopIdle {
    script.push_str(&format!(
      "{STOP_IDLE}\ncode=$?\n[ \"$code\" -eq 0 ] || [ \"$code\" -eq {RESTART_PENDING} ] || exit 1\nexit \"$code\"\n"
    ));
  }
  Some(script)
}

pub(crate) fn outcome(kind: InstallKind, exit: &Exit) -> InstallOutcome {
  match exit.code {
    Some(0) => InstallOutcome::Installed {
      reboot: recipe(kind).end == End::Reboot,
    },
    Some(code) if CANCELLED.contains(&code) => InstallOutcome::Cancelled,
    Some(RESTART_PENDING) => InstallOutcome::RestartPending,
    Some(CHECKSUM_MISMATCH) => InstallOutcome::ChecksumMismatch,
    _ => InstallOutcome::Failed {
      detail: exit.detail.clone(),
    },
  }
}

/// The manual command that updates GP Client from a repository of `kind`'s package manager; `None`
/// where no repository carries it.
pub(crate) fn app_upgrade(kind: InstallKind) -> Option<&'static str> {
  recipe(kind).app_upgrade.as_ref().map(|upgrade| upgrade.command)
}

/// Whether the GP Client that `kind`'s package manager installed came from a repository, which then
/// updates it. `ask` runs a host command and gives its output, `None` when it fails; it is not asked
/// where no repository carries GP Client. A file install and a failed query are no repository.
pub(crate) fn app_from_repository(kind: InstallKind, ask: impl FnOnce(&[&str]) -> Option<String>) -> bool {
  recipe(kind)
    .app_upgrade
    .as_ref()
    .is_some_and(|upgrade| ask(upgrade.source).is_some_and(|output| (upgrade.from_repository)(&output)))
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;
  use crate::system::script::{NO_CURL, SHELL, harness};

  const ARCH: &str = std::env::consts::ARCH;

  fn commands(kind: InstallKind) -> Vec<(StepAction, String)> {
    let options = options("1.7.2");
    let option = options.iter().find(|option| option.kind == kind).unwrap();
    option
      .steps
      .iter()
      .map(|step| (step.action, step.command.clone()))
      .collect()
  }

  #[test]
  fn the_manual_steps_come_from_the_table() {
    let base = "https://github.com/techneut92/GlobalProtect-Service/releases/download/v1.7.2";
    let rpm = format!("globalprotect-openconnect-dw-1.7.2-1.{ARCH}.rpm");
    assert_eq!(
      commands(InstallKind::RpmOstree),
      [
        (StepAction::Download, format!("curl --proto =https -fLO {base}/{rpm}")),
        (
          StepAction::Layer,
          format!("sudo rpm-ostree install --idempotent --uninstall=globalprotect-openconnect-dw ./{rpm}")
        ),
        (StepAction::Reboot, "systemctl reboot".to_owned()),
      ]
    );
    assert_eq!(
      commands(InstallKind::Dnf),
      [
        (StepAction::InstallFromRelease, format!("sudo dnf install {base}/{rpm}")),
        (StepAction::RestartService, "sudo gpservice --stop-idle".to_owned()),
      ]
    );
    let deb_arch = if ARCH == "aarch64" { "arm64" } else { "amd64" };
    let deb = format!("globalprotect-openconnect-dw_1.7.2-1_{deb_arch}.deb");
    assert_eq!(
      commands(InstallKind::Apt),
      [
        (
          StepAction::Download,
          format!("sudo apt-get -o DPkg::Lock::Timeout=120 install curl && curl --proto =https -fLO {base}/{deb}")
        ),
        (
          StepAction::InstallIt,
          format!("sudo apt-get -o DPkg::Lock::Timeout=120 install ./{deb}")
        ),
        (StepAction::RestartService, "sudo gpservice --stop-idle".to_owned()),
      ]
    );
    let pkg = format!("globalprotect-openconnect-dw-1.7.2-1-{ARCH}.pkg.tar.zst");
    assert_eq!(
      commands(InstallKind::Pacman)[0],
      (StepAction::InstallPackage, format!("sudo pacman -U {base}/{pkg}"))
    );
    assert_eq!(
      commands(InstallKind::Zypper)[0],
      (
        StepAction::InstallFromRelease,
        format!("sudo ZYPP_LOCK_TIMEOUT=120 zypper install --allow-unsigned-rpm {base}/{rpm}")
      )
    );
    let apk = format!("globalprotect-openconnect-dw-1.7.2-r1-{ARCH}.apk");
    assert_eq!(
      commands(InstallKind::Apk)[..2],
      [
        (
          StepAction::Download,
          format!("sudo apk add curl && curl --proto =https -fLO {base}/{apk}")
        ),
        (
          StepAction::InstallIt,
          format!(
            r#"sudo apk add --virtual .globalprotect-openconnect-dw-deps $(tar -xzOf ./{apk} .PKGINFO | awk '$1 == "depend" && $3 !~ /^[!\/]/ {{ print $3 }}') && sudo apk add --allow-untrusted --no-network ./{apk} && sudo apk del .globalprotect-openconnect-dw-deps"#
          )
        ),
      ]
    );
  }

  /// apk applies `--allow-untrusted` to every index and package of its transaction, so a stale index
  /// refreshed in it could come unsigned from a mirror or a network in between and bring a dependency
  /// that runs as root. The dependencies come first through a transaction that checks signatures, and the
  /// one that takes the unsigned package fetches nothing, in the script and the manual step alike.
  #[test]
  fn apk_takes_the_unsigned_package_offline_after_its_checked_dependencies() {
    let script = script(InstallKind::Apk, "1.7.2").unwrap();
    let (_, manual) = &commands(InstallKind::Apk)[1];
    for lines in [
      script.lines().collect::<Vec<_>>(),
      manual
        .split(" && sudo ")
        .map(|c| c.trim_start_matches("sudo "))
        .collect(),
    ] {
      let apk: Vec<&str> = lines.into_iter().filter(|c| c.starts_with("apk ")).collect();
      let untrusted: Vec<usize> = (0..apk.len())
        .filter(|&i| apk[i].contains("--allow-untrusted"))
        .collect();
      assert_eq!(untrusted.len(), 1, "{apk:#?}");
      let package = untrusted[0];
      assert!(apk[package].contains(" --no-network "), "{}", apk[package]);
      let deps = apk
        .iter()
        .position(|c| c.starts_with("apk add --virtual .globalprotect-openconnect-dw-deps $(tar -xzOf ./"))
        .unwrap_or_else(|| panic!("no dependency step in {apk:#?}"));
      assert!(deps < package, "{apk:#?}");
      assert!(
        apk[package + 1].starts_with("apk del .globalprotect-openconnect-dw-deps"),
        "{apk:#?}"
      );
    }
  }

  #[test]
  fn the_apk_dependencies_are_the_ones_its_pkginfo_lists() {
    let pkginfo = "# Generated by abuild 3.16.0\npkgname = globalprotect-openconnect-dw\npkgver = 1.7.2-r1\n\
      depend = dbus\ndepend = openconnect>=9.12\ndepend = so:libc.musl-x86_64.so.1\ndepend = /bin/sh\n\
      depend = !globalprotect-openconnect\nreplaces = depend\ndatahash = 0a1b\n";
    let output = std::process::Command::new(SHELL)
      .arg("-c")
      .arg(format!(r#"printf %s "$0" | {APK_DEPENDS}"#))
      .arg(pkginfo)
      .output()
      .unwrap();
    assert!(output.status.success());
    assert_eq!(
      String::from_utf8_lossy(&output.stdout),
      "dbus\nopenconnect>=9.12\nso:libc.musl-x86_64.so.1\n"
    );
  }

  /// The line of `script` that installs the package file.
  fn install_line(kind: InstallKind, script: &str) -> usize {
    let file = quote(&(recipe(kind).asset)("1.7.2"));
    script
      .lines()
      .position(|line| line.ends_with(&format!(" ./{file}")))
      .unwrap_or_else(|| panic!("{kind:?}: no install line in\n{script}"))
  }

  #[test]
  fn every_kind_but_rpm_ostree_ends_by_restarting_the_service() {
    for kind in InstallKind::ALL {
      let (manual, _) = commands(kind).pop().unwrap();
      let script = script(kind, "1.7.2").unwrap();
      let lines: Vec<&str> = script.lines().collect();
      let install = install_line(kind, &script);
      if kind == InstallKind::RpmOstree {
        assert_eq!(manual, StepAction::Reboot);
        assert!(!script.contains(STOP_IDLE), "{script}");
      } else {
        assert_eq!(manual, StepAction::RestartService, "{kind:?}");
        assert!(lines[install..].contains(&STOP_IDLE), "{script}");
      }
      let check = lines.iter().position(|line| line.contains("sha256sum")).unwrap();
      assert!(check < install, "{kind:?}: the check comes first");
    }
  }

  /// The manual step and the script replace a layered backend in one rpm-ostree transaction, which
  /// also takes a first install.
  #[test]
  fn rpm_ostree_replaces_the_layered_backend_in_one_transaction() {
    let script = script(InstallKind::RpmOstree, "1.7.2").unwrap();
    let transactions: Vec<&str> = script.lines().filter(|line| line.starts_with("rpm-ostree")).collect();
    assert_eq!(
      transactions,
      [format!(
        "rpm-ostree install --idempotent --uninstall=globalprotect-openconnect-dw -y ./'globalprotect-openconnect-dw-1.7.2-1.{ARCH}.rpm'"
      )]
    );
    let (_, layer) = &commands(InstallKind::RpmOstree)[1];
    assert!(layer.starts_with(&format!("sudo {}", recipe(InstallKind::RpmOstree).install)));
  }

  #[test]
  fn a_version_that_is_no_semver_gets_no_script() {
    for version in ["", "1.7", "1.7.0/../../x", "1.7.0'; reboot; '", "latest"] {
      assert_eq!(script(InstallKind::Dnf, version), None, "{version}");
    }
  }

  #[test]
  fn the_assets_are_one_package_of_each_format() {
    assert_eq!(
      assets("1.7.2"),
      [
        format!("globalprotect-openconnect-dw-1.7.2-1-{ARCH}.pkg.tar.zst"),
        format!("globalprotect-openconnect-dw-1.7.2-1.{ARCH}.rpm"),
        format!("globalprotect-openconnect-dw-1.7.2-r1-{ARCH}.apk"),
        format!(
          "globalprotect-openconnect-dw_1.7.2-1_{}.deb",
          if ARCH == "aarch64" { "arm64" } else { "amd64" }
        ),
      ]
    );
  }

  /// A package from COPR updates through its package manager; one installed from the release asset,
  /// whose rpm no repository carries, does not, and neither does one whose source cannot be read.
  #[test]
  fn only_a_package_from_a_repository_updates_through_its_package_manager() {
    for (output, expected) in [
      ("copr:copr.fedorainfracloud.org:techneut92:gp-client\n", true),
      ("\nfedora\n\n", true),
      ("@commandline\n", false),
      ("@System\n", false),
      ("", false),
    ] {
      assert_eq!(dnf_repository(output), expected, "{output:?}");
    }

    let status = |booted: &str, other: &str| {
      format!(
        r#"{{"deployments":[{{"booted":false,"requested-packages":[{other}]}},{{"booted":true,{booted}}}],"transaction":null}}"#
      )
    };
    for (output, expected) in [
      (
        status(
          r#""requested-packages":["gp-client","htop"],"requested-local-packages":[]"#,
          "",
        ),
        true,
      ),
      (
        status(
          r#""requested-packages":["htop"],"requested-local-packages":["gp-client-2.0.0-1.x86_64"]"#,
          "",
        ),
        false,
      ),
      (status(r#""requested-packages":[]"#, r#""gp-client""#), false),
      (status(r#""requested-packages":["gp-client-sso"]"#, ""), false),
      (status(r#""packages":[]"#, ""), false),
      ("error: Unknown option".to_owned(), false),
    ] {
      assert_eq!(layered_from_repository(&output), expected, "{output}");
    }

    let copr = "copr:copr.fedorainfracloud.org:techneut92:gp-client\n";
    let mut asked = Vec::new();
    for kind in InstallKind::ALL {
      let answer = app_from_repository(kind, |argv| {
        asked.push(argv.join(" "));
        Some(copr.to_owned())
      });
      assert_eq!(answer, kind == InstallKind::Dnf, "{kind:?}");
    }
    assert_eq!(
      asked,
      [
        "rpm-ostree status --json",
        "dnf repoquery --disablerepo=* --installed --queryformat %{from_repo}\n gp-client"
      ]
    );
    assert!(!app_from_repository(InstallKind::Dnf, |_| None), "a failed query");
    assert_eq!(app_upgrade(InstallKind::Dnf), Some("sudo dnf upgrade gp-client"));
    assert_eq!(app_upgrade(InstallKind::RpmOstree), Some("sudo rpm-ostree upgrade"));
    assert_eq!(app_upgrade(InstallKind::Apt), None);
  }

  #[test]
  fn exit_codes_map_to_outcomes() {
    let exit = |code: Option<i32>| Exit {
      code,
      detail: "error: last line".into(),
    };
    let failed = InstallOutcome::Failed {
      detail: "error: last line".into(),
    };
    let cases = [
      (InstallKind::Dnf, Some(0), InstallOutcome::Installed { reboot: false }),
      (
        InstallKind::RpmOstree,
        Some(0),
        InstallOutcome::Installed { reboot: true },
      ),
      (InstallKind::Apt, Some(126), InstallOutcome::Cancelled),
      (InstallKind::Apt, Some(127), InstallOutcome::Cancelled),
      (InstallKind::Pacman, Some(3), InstallOutcome::RestartPending),
      (InstallKind::Zypper, Some(4), InstallOutcome::ChecksumMismatch),
      (InstallKind::Apk, Some(1), failed.clone()),
      (InstallKind::Apk, Some(2), failed.clone()),
      (InstallKind::Apk, None, failed),
    ];
    for (kind, code, expected) in cases {
      assert_eq!(outcome(kind, &exit(code)), expected, "{kind:?} {code:?}");
    }
  }

  fn outcome_of(kind: InstallKind, code: Option<i32>) -> InstallOutcome {
    outcome(
      kind,
      &Exit {
        code,
        detail: String::new(),
      },
    )
  }

  /// R19: `scripts/test-install.sh` runs every rendered script under umask 000 against stub tools,
  /// among them a system without curl, a curl that insists on HTTPS, its timeouts and reading no
  /// curlrc, a package manager that refuses a package others could write, and apt-get and zypper
  /// locked by another program.
  #[test]
  fn every_script_checks_its_download_before_installing() {
    for kind in InstallKind::ALL {
      let (code, log) = harness(&script(kind, "1.7.2").unwrap(), None, None);
      assert_eq!(code, Some(0), "{kind:?}:\n{log}");
    }
    let (code, _) = harness(&script(InstallKind::Dnf, "1.7.2").unwrap(), None, Some("tampered"));
    assert_eq!(outcome_of(InstallKind::Dnf, code), InstallOutcome::ChecksumMismatch);
    let (code, _) = harness(&script(InstallKind::Apt, "1.7.2").unwrap(), None, Some("busy"));
    assert_eq!(outcome_of(InstallKind::Apt, code), InstallOutcome::RestartPending);
    for (kind, curl) in [
      (InstallKind::Apt, "apt-get -o DPkg::Lock::Timeout=120 install -y curl"),
      (InstallKind::Apk, "apk add curl"),
    ] {
      let (code, log) = harness(&script(kind, "1.7.2").unwrap(), None, Some("no-curl"));
      assert_eq!(code, Some(0), "{kind:?}:\n{log}");
      assert!(log.contains(curl), "{log}");
    }
    for kind in [InstallKind::Apt, InstallKind::Zypper] {
      let (code, log) = harness(&script(kind, "1.7.2").unwrap(), None, Some("locked"));
      assert_eq!(code, Some(0), "{kind:?} waits for the lock:\n{log}");
    }
    for kind in [InstallKind::Dnf, InstallKind::Pacman] {
      let (code, log) = harness(&script(kind, "1.7.2").unwrap(), None, Some("no-curl"));
      assert_eq!(outcome_of(kind, code), InstallOutcome::Failed { detail: String::new() });
      assert!(log.contains(NO_CURL), "{kind:?} names what is missing:\n{log}");
    }
  }

  /// A package manager or curl that does not get its bounds fails the harness, so the cases above
  /// test the script and not a lenient stub.
  #[test]
  fn the_harness_catches_a_script_without_its_safeguards() {
    let apt = script(InstallKind::Apt, "1.7.2").unwrap();
    let apk = script(InstallKind::Apk, "1.7.2").unwrap();
    let apk_deps = format!(
      "{}\n",
      apk.lines().find(|line| line.starts_with("apk add --virtual")).unwrap()
    );
    for (rendered, from, to, case) in [
      (&apt, "umask 022\n", "", "ok"),
      (&apt, "--proto =https ", "", "ok"),
      (&apt, "curl -q ", "curl ", "ok"),
      (&apt, APT_INSTALL, "apt-get install", "locked"),
      (&apk, " --no-network", "", "ok"),
      (&apk, apk_deps.as_str(), "", "ok"),
    ] {
      let weakened = rendered.replace(from, to);
      assert_ne!(&weakened, rendered, "{from}");
      let (code, log) = harness(&weakened, None, Some(case));
      assert_eq!(code, Some(1), "without {from:?}:\n{log}");
      assert!(!log.contains("gpservice"), "{log}");
    }
  }

  /// zypper exits above 100 for what it reports beside an install, such as a repository it could
  /// not refresh; the service still restarts. Another package manager's 106 is a failure.
  #[test]
  fn zypper_reports_beside_an_install_are_no_failure() {
    let (code, log) = harness(&script(InstallKind::Zypper, "1.7.2").unwrap(), None, Some("pm-informs"));
    assert_eq!(
      outcome_of(InstallKind::Zypper, code),
      InstallOutcome::Installed { reboot: false }
    );
    assert!(log.trim_end().ends_with("gpservice --stop-idle"), "{log}");
    let (code, log) = harness(&script(InstallKind::Dnf, "1.7.2").unwrap(), None, Some("pm-informs"));
    assert_eq!(code, Some(1), "{log}");
    assert!(!log.contains("gpservice"), "{log}");
  }

  /// The release RPMs are unsigned, and zypper without a prompt aborts on an unsigned package.
  #[test]
  fn zypper_takes_the_unsigned_release_rpm() {
    let script = script(InstallKind::Zypper, "1.7.2").unwrap();
    assert!(
      script.contains(&format!(
        "zypper install --allow-unsigned-rpm -y ./'globalprotect-openconnect-dw-1.7.2-1.{ARCH}.rpm'"
      )),
      "{script}"
    );
  }

  #[test]
  fn the_root_download_goes_through_the_callers_proxy() {
    let proxy = "http://proxy.example:3128";
    let (code, log) = harness(&script(InstallKind::Dnf, "1.7.2").unwrap(), Some(proxy), Some("ok"));
    assert_eq!(code, Some(0), "{log}");
    assert!(log.contains(&format!("curl SHA256SUMS via {proxy}")), "{log}");
  }

  /// Design 6.5: a backend newer than the release an install names, as [`FIRST_BACKEND`] after
  /// failed lookups, is neither refused (apt) nor downgraded (pacman, apk): nothing is downloaded or
  /// installed, and the service still restarts. A removed package whose configuration dpkg still
  /// lists is no installed backend.
  ///
  /// [`FIRST_BACKEND`]: crate::system::FIRST_BACKEND
  #[test]
  fn a_newer_installed_backend_stays() {
    for kind in InstallKind::ALL {
      let rendered = script(kind, "1.7.2").unwrap();
      let (code, log) = harness(&rendered, None, Some("newer"));
      let reboot = kind == InstallKind::RpmOstree;
      assert_eq!(
        outcome_of(kind, code),
        InstallOutcome::Installed { reboot },
        "{kind:?}:\n{log}"
      );
      let expected = if reboot { "" } else { "gpservice --stop-idle" };
      assert_eq!(log.trim(), expected, "{kind:?}");
      let (code, log) = harness(&rendered, None, Some("removed"));
      assert_eq!(code, Some(0), "{kind:?}:\n{log}");
      assert!(log.contains("[package "), "{kind:?} installs:\n{log}");
    }
    let unfiltered = script(InstallKind::Apt, "1.7.2")
      .unwrap()
      .replace(" | grep '^installed '", "");
    let (_, log) = harness(&unfiltered, None, Some("removed"));
    assert!(!log.contains("[package "), "the stub lists a removed package:\n{log}");
  }

  /// [`NEWER_INSTALLED`] over lines as the queries print them.
  #[test]
  fn only_a_newer_version_keeps_the_installed_backend() {
    let newer = |want: &str, lines: &[&str]| {
      std::process::Command::new(SHELL)
        .arg("-c")
        .arg(format!(r#"printf '%s\n' "$@" | awk -v want="$0" '{NEWER_INSTALLED}'"#))
        .arg(want)
        .args(lines)
        .status()
        .unwrap()
        .success()
    };
    for (want, lines, expected) in [
      ("1.7.2", &["1.7.3"][..], true),
      ("1.7.9", &["1.7.10"], true),
      ("1.7.10", &["1.7.9"], false),
      ("1.7.2", &["1.7.2"], false),
      ("1.7.2", &["installed 1.7.2-1"], false),
      ("1.7.2", &["globalprotect-openconnect-dw 1.8.0-1"], true),
      ("1.7.2", &["1:1.8.0-1"], true),
      ("1.7.2", &["2:1.7.0-1"], false),
      ("1.7.2", &["1.7.3~rc.1"], true),
      ("1.7.2", &["1.7.2~rc.1"], false),
      ("1.7.2", &["1.7.2_rc1-r0"], false),
      ("1.7.0", &["2.0.0"], true),
      (
        "1.7.2",
        &["package globalprotect-openconnect-dw is not installed"],
        false,
      ),
      ("1.7.2", &[], false),
      ("1.7.2", &["1.6.1", "1.8.0"], true),
    ] {
      assert_eq!(newer(want, lines), expected, "{lines:?} over {want}");
    }
  }

  #[test]
  fn the_version_query_runs_before_anything_is_downloaded() {
    for kind in InstallKind::ALL {
      let rendered = script(kind, "1.7.2").unwrap();
      let first = rendered.lines().next().unwrap();
      assert!(first.starts_with("if ! { "), "{kind:?}: {first}");
      assert!(first.contains(recipe(kind).query), "{kind:?}: {first}");
      assert!(first.contains("-v want='1.7.2'"), "{kind:?}: {first}");
    }
  }
}
