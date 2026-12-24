//! The place of the sign-in window with WebView2. Until it is there every sign-in fails, also one through a proxy.

use gp_sso::contract::SsoRequest;

use crate::end;

/// Runs the sign-in window until it ends the process.
pub fn run(_request: SsoRequest) -> ! {
  end::finish(end::internal("the sign-in window for Windows is not there yet"))
}

/// The version of the browser engine, for `--version` and the log.
pub fn toolkits() -> String {
  "no window yet".to_owned()
}
