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
  let version = |part: &str| std::env::var(format!("CARGO_PKG_VERSION{part}")).expect("cargo sets the version");
  let macros = [
    format!("APP_MAJOR={}", version("_MAJOR")),
    format!("APP_MINOR={}", version("_MINOR")),
    format!("APP_PATCH={}", version("_PATCH")),
    format!("APP_VERSION=\"{}\"", version("")),
  ];
  embed_resource::compile(packaging.join("gp-client-sso.rc"), embed_resource::ParamsMacros(macros))
    .manifest_required()
    .expect("the resources compile");
}
