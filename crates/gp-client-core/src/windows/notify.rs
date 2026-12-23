//! Desktop notifications on Windows, which are not shown yet.

use crate::CoreHandle;
use crate::session::Notice;

/// The localized text of a notice.
#[derive(Debug, Clone, Default)]
pub struct Text {
  pub summary: String,
  pub body: String,
  /// The label of the expiry warning's Extend button; `None` shows none.
  pub extend: Option<String>,
}

#[derive(Clone)]
pub struct Notifier;

impl Notifier {
  pub fn start(_core: &CoreHandle) -> Self {
    Self
  }

  pub fn show(&self, notice: &Notice, _text: Text) {
    tracing::debug!("no notification on Windows yet: {notice:?}");
  }
}
