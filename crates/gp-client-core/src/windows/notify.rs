//! The text of a notice on Windows. The app shows it itself, through the toolkit.

/// The localized text of a notice.
#[derive(Debug, Clone, Default)]
pub struct Text {
  pub summary: String,
  pub body: String,
  /// The label of the expiry warning's Extend button; `None` shows none.
  pub extend: Option<String>,
}
