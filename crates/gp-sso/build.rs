//! The version of the programs: that of the workspace, with the `rc.N` of the environment variable `GP_PRERELEASE`
//! behind it in the builds of a tag `vX.Y.Z-rc.N`.

fn main() {
  println!("cargo:rerun-if-changed=build.rs");
  println!("cargo:rerun-if-env-changed=GP_PRERELEASE");
  let release = std::env::var("CARGO_PKG_VERSION").expect("cargo sets the version");
  let prerelease = std::env::var_os("GP_PRERELEASE").unwrap_or_default();
  let Some(version) = prerelease.to_str().and_then(|prerelease| version(&release, prerelease)) else {
    panic!("GP_PRERELEASE is {prerelease:?}: it takes rc.N, such as rc.1, and is empty or not set for a release");
  };
  println!("cargo:rustc-env=APP_VERSION={version}");
  // For the build scripts of the two programs, as DEP_GP_CLIENT_VERSION.
  println!("cargo:version={version}");
}

/// `None` when `prerelease` is neither empty nor `rc.N`, N from 1 on and without zeros before it.
pub(crate) fn version(release: &str, prerelease: &str) -> Option<String> {
  if prerelease.is_empty() {
    return Some(release.to_owned());
  }
  let number = prerelease.strip_prefix("rc.")?;
  let counts = number.starts_with(|first| matches!(first, '1'..='9')) && number.bytes().all(|b| b.is_ascii_digit());
  counts.then(|| format!("{release}-{prerelease}"))
}
