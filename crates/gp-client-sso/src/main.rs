//! `gp-client-sso`: one SAML sign-in in a window of its own, for GP Client: with GTK4 and WebKitGTK on Linux.
//!
//! The GUI writes one JSON request line on stdin and keeps stdin open; the helper answers with one JSON result line
//! on stdout and exits with that result's code. When stdin ends first, the helper exits 1 without a result.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod end;
#[cfg(target_os = "linux")]
mod proxy;
mod request;
#[cfg_attr(windows, allow(dead_code, reason = "for the window that Windows does not have yet"))]
mod status;
#[cfg(target_os = "linux")]
mod tls;
#[cfg_attr(windows, allow(dead_code, reason = "for the window that Windows does not have yet"))]
mod uri;
#[cfg_attr(windows, allow(dead_code, reason = "for the window that Windows does not have yet"))]
mod user_agent;
#[cfg_attr(windows, path = "windows/window.rs")]
mod window;

use std::ffi::OsStr;

use crate::end::note;

/// Variables that would expose sign-in pages: WebKit's sandbox switch and its remote inspector servers, and all of
/// WebView2, which name another browser, another data folder, arguments or a debugger.
fn weakens(name: &OsStr) -> bool {
  if cfg!(windows) {
    name.to_ascii_uppercase().as_encoded_bytes().starts_with(b"WEBVIEW2_")
  } else {
    matches!(
      name.to_str(),
      Some("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS" | "WEBKIT_INSPECTOR_SERVER" | "WEBKIT_INSPECTOR_HTTP_SERVER")
    )
  }
}

fn main() {
  end::start_clock();
  let mut args = std::env::args_os().skip(1);
  match (args.next(), args.next()) {
    (None, _) => {}
    (Some(flag), None) if flag == "--version" => {
      println!("gp-client-sso {} ({})", env!("CARGO_PKG_VERSION"), window::toolkits());
      return;
    }
    _ => end::finish(end::internal(
      "unexpected arguments: the helper takes none, or --version",
    )),
  }
  let request = match request::read(&mut std::io::stdin().lock()) {
    Ok(request) => request,
    Err(detail) => end::finish(end::internal(detail)),
  };
  drop_weakening_variables();
  end::reserve_stdout();
  end::watch_stdin();
  window::run(request)
}

/// Sign-in pages are untrusted, so the sandbox stays on and no remote inspector opens, whatever environment the GUI
/// passes on.
#[expect(
  unsafe_code,
  reason = "removing an environment variable is unsafe once other threads may read the environment"
)]
fn drop_weakening_variables() {
  for (name, _) in std::env::vars_os().filter(|(name, _)| weakens(name)) {
    note!("{} is ignored: sign-in pages are untrusted", name.display());
    // SAFETY: the helper is still single-threaded; the stdin watcher and the window start after this.
    unsafe { std::env::remove_var(name) };
  }
}
