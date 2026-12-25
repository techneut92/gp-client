//! The icon, the version and the manifest of the program on Windows.

fn main() {
  println!("cargo:rerun-if-changed=build.rs");
  #[cfg(windows)]
  resources();
}

#[cfg(windows)]
fn resources() {
  let packaging = std::path::Path::new("../../packaging/windows");
  for file in [
    "gp-client.rc",
    "gp-client-sso.rc",
    "gp-client-sso.manifest",
    "../../assets/icons/gp-client.ico",
  ] {
    println!("cargo:rerun-if-changed={}", packaging.join(file).display());
  }
  let version = |name: &str| std::env::var(name).expect("cargo sets the version");
  let macros = [
    format!("APP_MAJOR={}", version("CARGO_PKG_VERSION_MAJOR")),
    format!("APP_MINOR={}", version("CARGO_PKG_VERSION_MINOR")),
    format!("APP_PATCH={}", version("CARGO_PKG_VERSION_PATCH")),
    format!("APP_VERSION=\"{}\"", version("DEP_GP_CLIENT_VERSION")),
  ];
  embed_resource::compile(packaging.join("gp-client-sso.rc"), embed_resource::ParamsMacros(macros))
    .manifest_required()
    .expect("the resources compile");
}
