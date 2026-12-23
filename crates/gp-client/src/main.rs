//! GP Client 2.0: a GlobalProtect-compatible VPN client on GPUI.

mod app;
#[cfg(all(test, feature = "capture"))]
#[path = "views/editor/fixtures.rs"]
mod editor_fixtures;
mod i18n;
mod platform;
mod store;
#[cfg(all(test, unix))]
mod test_bus;
#[allow(
  dead_code,
  reason = "the tokens, shadows and gradients are drawn by the views of A1 to A4"
)]
mod theme;
#[cfg_attr(windows, path = "platform/windows/tray.rs")]
mod tray;
mod views;
#[allow(dead_code, reason = "the views of A2 to A4 draw the widgets")]
mod widgets;
mod windows;

use std::process::ExitCode;

use gp_client_core::single_instance::{self, Instance};
use gp_client_core::{Core, CoreOptions};
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
  tracing_subscriber::fmt()
    .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
    .init();
  let args: Vec<String> = std::env::args().skip(1).collect();
  if matches!(args.as_slice(), [flag] if flag == "--version") {
    println!("{}", version());
    return ExitCode::SUCCESS;
  }
  let hidden = args.iter().any(|a| a == "--hidden");
  // Bound before any toolkit init; a forwarding start exits here (1.8, R4).
  let listener = match single_instance::acquire(args) {
    Instance::Primary(listener) => Some(listener),
    Instance::Forwarded { accepted: true } => return ExitCode::SUCCESS,
    Instance::Forwarded { accepted: false } => return ExitCode::FAILURE,
    Instance::Unguarded => None,
  };
  let core = match Core::start(CoreOptions::default()) {
    Ok(core) => core,
    Err(e) => {
      tracing::error!("GP Client could not start: {e:#}");
      return ExitCode::FAILURE;
    }
  };
  app::run(app::Start { core, listener, hidden });
  ExitCode::SUCCESS
}

/// `gp-client <version>`, followed by the test features a release build never has (design 7.9).
fn version() -> String {
  let features: Vec<&str> = [
    ("capture", cfg!(feature = "capture")),
    ("demo", cfg!(feature = "demo")),
    ("soak", cfg!(feature = "soak")),
  ]
  .into_iter()
  .filter_map(|(name, on)| on.then_some(name))
  .collect();
  let version = concat!("gp-client ", env!("CARGO_PKG_VERSION"));
  if features.is_empty() {
    version.to_owned()
  } else {
    format!("{version} ({})", features.join(", "))
  }
}
