//! GP Client 2.0: a GlobalProtect-compatible VPN client on GPUI.

// A console window would open beside the app. A debug build keeps it, for its log.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
#[cfg(all(test, feature = "capture"))]
#[path = "views/editor/fixtures.rs"]
mod editor_fixtures;
mod i18n;
mod log;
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
use gp_client_core::system::APP_VERSION;
use gp_client_core::{Core, CoreOptions};

fn main() -> ExitCode {
  let args: Vec<String> = std::env::args().skip(1).collect();
  if matches!(args.as_slice(), [flag] if flag == "--version") {
    println!("{}", version());
    return ExitCode::SUCCESS;
  }
  log::start();
  let hidden = args.iter().any(|a| a == "--hidden");
  let options = options(&args);
  // Bound before any toolkit init; a forwarding start exits here (1.8, R4).
  let listener = match single_instance::acquire(args) {
    Instance::Primary(listener) => Some(listener),
    Instance::Forwarded { accepted: true } => return ExitCode::SUCCESS,
    Instance::Forwarded { accepted: false } => return ExitCode::FAILURE,
    Instance::Unguarded => None,
  };
  tracing::info!("{} starts", version());
  let core = match Core::start(options) {
    Ok(core) => core,
    Err(e) => {
      tracing::error!("GP Client could not start: {e:#}");
      return ExitCode::FAILURE;
    }
  };
  app::run(app::Start { core, listener, hidden });
  ExitCode::SUCCESS
}

#[cfg(not(all(windows, debug_assertions)))]
fn options(_: &[String]) -> CoreOptions {
  CoreOptions::default()
}

/// With `--pipe <name>` a development build talks to a service that an administrator runs in a console with
/// `gpservice --console --pipe <name>`.
#[cfg(all(windows, debug_assertions))]
fn options(args: &[String]) -> CoreOptions {
  let mut options = CoreOptions::default();
  if let Some(at) = args.iter().position(|a| a == "--pipe")
    && let Some(name) = args.get(at + 1)
  {
    options.bus = gp_client_core::Bus::Pipe {
      name: name.clone(),
      trust: gp_client_core::Trust::Administrators,
    };
  }
  options
}

/// `gp-client <version>`, followed by the test features a release build never has (design 7.9).
fn version() -> String {
  let features: Vec<&str> = [
    ("capture", cfg!(feature = "capture")),
    ("demo", cfg!(feature = "demo")),
    ("soak", cfg!(feature = "soak")),
    ("windows-design", cfg!(feature = "windows-design")),
  ]
  .into_iter()
  .filter_map(|(name, on)| on.then_some(name))
  .collect();
  if features.is_empty() {
    format!("gp-client {APP_VERSION}")
  } else {
    format!("gp-client {APP_VERSION} ({})", features.join(", "))
  }
}

#[cfg(all(test, windows, debug_assertions))]
mod tests {
  use gp_client_core::{Bus, Trust};

  use super::options;

  #[test]
  fn only_with_a_pipe_a_development_build_talks_to_something_else_than_the_service() {
    let bus = |args: &[&str]| options(&args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>()).bus;
    let console = Bus::Pipe {
      name: "gp-test".into(),
      trust: Trust::Administrators,
    };
    assert_eq!(bus(&["--hidden", "--pipe", "gp-test"]), console);
    for args in [&[][..], &["--hidden"], &["--pipe"]] {
      assert_eq!(bus(args), Bus::System, "{args:?}");
    }
  }
}
