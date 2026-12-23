//! Desktop notifications (design 1.14) on Windows, through the toolkit. Windows shows them for an app that
//! does not run as administrator. A click brings the main window forward, and the warning before the end of
//! a session has a button that extends it.

use gp_client_core::CoreHandle;
use gp_client_core::notify::Text;
use gp_client_core::session::Notice;
use gpui_kit::{App, SystemNotification, SystemNotificationAction};

use crate::windows;

const EXTEND: &str = "extend";

pub(crate) struct Notifier;

impl Notifier {
  pub fn start(core: &CoreHandle, cx: &App) -> Self {
    let core = core.clone();
    cx.on_system_notification_response(move |response, cx| match response.action_id.as_deref() {
      Some(EXTEND) => core.extend_session(),
      _ => windows::reveal(cx),
    });
    Self
  }

  #[expect(clippy::disallowed_methods, reason = "core shows no notifications on Windows")]
  pub fn show(&self, notice: &Notice, text: Text, cx: &App) {
    cx.show_system_notification(toast(notice, text));
  }
}

/// A notification takes the place of an earlier one with its tag, so the result of an extension replaces the
/// warning.
fn toast(notice: &Notice, text: Text) -> SystemNotification {
  let tag = match notice {
    Notice::SessionExpiring { .. } | Notice::SessionExtended | Notice::SessionExtendFailed(_) => "session",
    Notice::Connected { .. } => "connected",
    Notice::Ended(_) => "ended",
    Notice::ProxyRefused(_) => "proxy",
    Notice::DisconnectFailed(_) => "disconnect",
    Notice::BrowserSignInUnsupported => "browser",
    Notice::UpdateAvailable { .. } => "update",
  };
  let extend = text.extend.map(|label| SystemNotificationAction {
    id: EXTEND.into(),
    label: label.into(),
  });
  SystemNotification {
    tag: tag.into(),
    title: text.summary.into(),
    body: text.body.into(),
    actions: extend.into_iter().collect(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::i18n::{self, Locale, with_locale};

  fn shown(notice: &Notice) -> SystemNotification {
    with_locale(Locale::En, || toast(notice, i18n::notice(notice, 1000, false)))
  }

  #[test]
  fn the_warning_has_the_button_and_the_result_takes_its_place() {
    let warning = |can_extend| Notice::SessionExpiring {
      expires_at: 1540,
      message: String::new(),
      can_extend,
    };
    let toast = shown(&warning(true));
    assert_eq!(toast.actions.len(), 1);
    assert_eq!(toast.actions[0].id, EXTEND);
    assert!(toast.body.contains('9'), "{}", toast.body);
    assert!(shown(&warning(false)).actions.is_empty());
    let extended = shown(&Notice::SessionExtended);
    assert_eq!(extended.tag, toast.tag);
    assert!(extended.actions.is_empty() && !extended.title.is_empty());
    let connected = shown(&Notice::Connected {
      portal: "vpn.example.com".into(),
    });
    assert_ne!(connected.tag, toast.tag);
  }
}
