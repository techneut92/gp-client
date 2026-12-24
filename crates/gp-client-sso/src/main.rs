//! `gp-client-sso`: one SAML sign-in in a GTK4 and WebKitGTK window, for GP Client.
//!
//! The GUI writes one JSON request line on stdin and keeps stdin open; the helper answers with one JSON result line
//! on stdout and exits with that result's code. When stdin ends first, the helper exits 1 without a result.

mod end;
mod proxy;
mod request;
mod status;
mod tls;
mod uri;
mod user_agent;
mod window;

use gp_protocol::FailureKind;
use gtk4 as gtk;

use crate::end::{failed, note};

/// Variables that would expose sign-in pages: WebKit's sandbox switch and its remote inspector servers.
const WEAKENING: [&str; 3] = [
  "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS",
  "WEBKIT_INSPECTOR_SERVER",
  "WEBKIT_INSPECTOR_HTTP_SERVER",
];

fn main() {
  end::start_clock();
  let mut args = std::env::args_os().skip(1);
  match (args.next(), args.next()) {
    (None, _) => {}
    (Some(flag), None) if flag == "--version" => {
      println!("gp-client-sso {} ({})", env!("CARGO_PKG_VERSION"), toolkits());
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
  if let Err(err) = gtk::init() {
    end::finish(failed(
      FailureKind::SignInCrashed,
      format!("GTK could not start: {err}"),
      None,
    ));
  }
  note!("{}", toolkits());
  window::run(request)
}

/// Sign-in pages are untrusted, so WebKit's sandbox stays on and no remote inspector opens, whatever environment the
/// GUI passes on.
#[expect(
  unsafe_code,
  reason = "removing an environment variable is unsafe once other threads may read the environment"
)]
fn drop_weakening_variables() {
  for name in WEAKENING {
    if std::env::var_os(name).is_some() {
      note!("{name} is ignored: sign-in pages are untrusted");
      // SAFETY: the helper is still single-threaded; the stdin watcher and GTK start after this.
      unsafe { std::env::remove_var(name) };
    }
  }
}

/// The GTK and WebKitGTK versions loaded at run time.
fn toolkits() -> String {
  format!(
    "GTK {}.{}.{}, WebKitGTK {}.{}.{}",
    gtk::major_version(),
    gtk::minor_version(),
    gtk::micro_version(),
    webkit6::functions::major_version(),
    webkit6::functions::minor_version(),
    webkit6::functions::micro_version()
  )
}
