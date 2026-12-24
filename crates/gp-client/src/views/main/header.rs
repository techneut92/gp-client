//! The header (ui-main 4): the brand, the status pill and the window buttons. Manage identities and
//! settings show only on the boot and unlocked screens; the gear carries the update badge.

use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Context, IntoElement, ParentElement, Styled, div};

use super::{MainView, Screen};
use crate::store::SettingsTab;
use crate::theme::px;
use crate::theme::tokens::state_color;
use crate::widgets::header::{self, Header, StatusPill, WindowButton, WindowKind};
use crate::widgets::icons::Icon;
use crate::windows::{self, Surface};
use crate::{i18n, platform};

const KOFI_URL: &str = "https://ko-fi.com/techneut92?amount=2.50#checkoutModal";

impl MainView {
  pub(super) fn header(
    &self,
    screen: Screen,
    conn: &ConnSnapshot,
    app: &AppSnapshot,
    _: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let kind = conn.kind();
    let tools = matches!(screen, Screen::Boot | Screen::Unlocked);
    let badge = app.app_update().is_some() || app.backend_update().is_some();
    let buttons = div()
      .flex()
      .items_center()
      .gap(px(2.))
      .child(
        WindowButton::new("kofi", Icon::Kofi, 16., 1.8, i18n::main_kofi_title())
          .kind(WindowKind::Kofi)
          .on_click(|_, cx| platform::open_url(KOFI_URL, cx)),
      )
      .when(tools, |this| {
        this
          .child(
            WindowButton::new("manage", Icon::People, 16., 1.8, i18n::main_manage_identities_title())
              .on_click(|_, cx| windows::open_settings(SettingsTab::Identities, cx)),
          )
          .child(
            WindowButton::new("settings", Icon::Gear, 16., 1.6, i18n::main_settings_title())
              .badge(badge)
              .on_click(|_, cx| windows::open_settings(SettingsTab::General, cx)),
          )
      })
      .child(
        WindowButton::new("minimize", Icon::Minus, 14., 2.0, i18n::main_minimize())
          .on_click(|window, _| window.minimize_window()),
      )
      .child(
        WindowButton::new("close", Icon::Close, 13., 2.2, i18n::common_close())
          .kind(WindowKind::Close)
          .on_click(|window, cx| windows::close(Surface::Main, window, cx)),
      );
    Header::new()
      .left(header::brand(i18n::main_brand_gp(), i18n::main_brand_client()))
      .child(StatusPill::new(
        i18n::status_short(conn),
        state_color(kind),
        matches!(kind, 1 | 2 | 4),
      ))
      .child(buttons)
  }
}
