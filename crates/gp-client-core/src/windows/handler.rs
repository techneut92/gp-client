//! The handler of the `globalprotectcallback:` links on Windows, which nothing registers yet: the user
//! pastes the address.

use std::path::Path;

use crate::session::snapshot::HandlerStatus;

/// What Linux needs to know, and Windows does not.
#[expect(dead_code, reason = "the caller fills them for both systems")]
pub(crate) struct HandlerEnv<'a> {
  pub flatpak: bool,
  pub current_desktop: &'a str,
  pub config_dir: Option<&'a Path>,
}

/// There is no status for a handler that is missing without another in its place.
pub(crate) async fn register(_env: &HandlerEnv<'_>) -> HandlerStatus {
  HandlerStatus::Registered
}
