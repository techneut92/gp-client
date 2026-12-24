//! The Identities tab (ui-settings 4): the identities in vault order, each opening the editor. While
//! the vault is absent or locked it says so instead (G1, S11), and the editor stays closed.

use gp_client_core::identity::AuthMethod;
use gp_client_core::session::snapshot::{AppSnapshot, IdentitySummary};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement, Styled, Window, div,
};

use super::{SettingsView, footnote, pressable, pressable_id};
use crate::i18n;
use crate::theme::tokens::*;
use crate::theme::{gradient, px, shadow, text_px};
use crate::widgets::button::{Button, Kind};
use crate::widgets::focus_ring;
use crate::widgets::icons::{self, Icon};
use crate::windows;

pub(super) fn auth_icon(method: AuthMethod) -> Icon {
  match method {
    AuthMethod::SmartCard => Icon::AuthSmartCard,
    AuthMethod::CertFile => Icon::AuthCertFile,
    AuthMethod::Saml => Icon::AuthSaml,
    AuthMethod::Password => Icon::AuthPassword,
    AuthMethod::Auto => Icon::AuthAuto,
  }
}

/// The badge text (4.3). The compact list has no room for the long name of a password sign-in.
pub(super) fn auth_name(method: AuthMethod) -> &'static str {
  match method {
    AuthMethod::SmartCard => i18n::main_auth_smart_card(),
    AuthMethod::CertFile => i18n::main_auth_cert_file(),
    AuthMethod::Saml => i18n::main_auth_saml(),
    AuthMethod::Password if COMPACT => i18n::manager_password(),
    AuthMethod::Password => i18n::main_auth_password(),
    AuthMethod::Auto => i18n::main_auth_auto(),
  }
}

pub(super) fn render(app: &AppSnapshot, window: &mut Window, cx: &mut Context<SettingsView>) -> AnyElement {
  let unlocked = app.vault.exists && app.vault.unlocked;
  let desc = div()
    .debug_selector(|| "settings-identities-desc".into())
    .mt(px(5.))
    .text_size(text_px(12.5))
    .text_color(MUTED)
    .child(i18n::settings_identities_desc());
  // Beside the button the larger text of the compact design would take a second line for one word.
  let (beside, below) = if COMPACT {
    (None, Some(desc))
  } else {
    (Some(desc), None)
  };
  let head = div()
    .flex()
    .items_start()
    .justify_between()
    .gap(px(12.))
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .text_size(text_px(16.))
            .font_weight(W680)
            .text_color(TEXT_HEADING)
            .child(i18n::settings_nav_identities()),
        )
        .children(beside),
    )
    .when(unlocked, |this| this.child(add_button(window, cx)));
  let body = if !unlocked {
    locked().into_any_element()
  } else if app.identities.is_empty() {
    empty().into_any_element()
  } else {
    div()
      .mt(px(16.))
      .flex()
      .flex_col()
      .children(
        app
          .identities
          .iter()
          .enumerate()
          .map(|(i, identity)| row(i, identity, window, cx)),
      )
      .into_any_element()
  };
  div()
    .w_full()
    .child(head)
    .children(below)
    .child(body)
    .child(footnote(i18n::settings_identities_footer()))
    .into_any_element()
}

/// `.id-add-btn`.
fn add_button(window: &mut Window, cx: &mut App) -> AnyElement {
  let (button, ring) = pressable("settings-add-identity", i18n::settings_identities_add(), window, cx);
  button
    .flex_none()
    .px(px(14.))
    .py(px(9.))
    .rounded(px(11.))
    .bg(gradient::accent())
    .hover(|s| s.bg(gradient::accent_hover()))
    .shadow(shadow::id_add_btn())
    .text_size(text_px(12.5))
    .font_weight(W650)
    .text_color(ON_ACCENT)
    .on_click(|_, _, cx| windows::open_editor(None, cx))
    .child(div().mr(px(7.)).child(icons::icon(Icon::Plus, 14., 2.4, ON_ACCENT)))
    .child(i18n::settings_identities_add())
    .when(ring, |this| this.child(focus_ring(11., 0.)))
    .into_any_element()
}

/// `.id-list-row`.
fn row(index: usize, identity: &IdentitySummary, window: &mut Window, cx: &mut App) -> AnyElement {
  let id = ElementId::Name(format!("settings-identity-{index}").into());
  let (button, ring) = pressable_id(id, identity.name.clone(), window, cx);
  let name = identity.name.clone();
  button
    .w_full()
    .justify_start()
    .mb(px(8.))
    .px(px(13.))
    .py(px(12.))
    .rounded(px(13.))
    .bg(PANEL)
    .border_1()
    .border_color(WHITE_A06)
    .hover(|s| s.bg(ROW_HOVER).border_color(hexa(0x54a8ff, 0.35)))
    .on_click(move |_, _, cx| windows::open_editor(Some(name.clone()), cx))
    .child(
      div()
        .flex_none()
        .mr(px(12.))
        .size(px(36.))
        .rounded(px(10.))
        .bg(ACCENT_A12)
        .flex()
        .items_center()
        .justify_center()
        .child(icons::icon(auth_icon(identity.auth_method), 15., 1.9, ACCENT_SOFT)),
    )
    .child(
      div()
        .map(|this| if COMPACT { this.flex_auto() } else { this.flex_1() })
        .min_w_0()
        .text_left()
        .child(
          div()
            .truncate()
            .text_size(text_px(13.5))
            .font_weight(W600)
            .text_color(TEXT)
            .child(identity.name.clone()),
        )
        .child(
          div()
            .debug_selector(move || format!("settings-portal-{index}"))
            .mt(px(2.))
            .truncate()
            .text_size(text_px(11.5))
            .text_color(MUTED)
            .child(identity.portal.clone()),
        ),
    )
    .child(
      div()
        .debug_selector(move || format!("settings-method-{index}"))
        // The name of the method gives way to the name and the portal, which tell two identities apart.
        .map(|this| {
          if COMPACT {
            this.flex_shrink(1000.).min_w(px(80.)).truncate()
          } else {
            this.flex_none().whitespace_nowrap()
          }
        })
        .mx(px(10.))
        .px(px(10.))
        .py(px(4.))
        .rounded_full()
        .bg(WHITE_A05)
        .border_1()
        .border_color(hexa(0xffffff, 0.07))
        .text_size(text_px(11.))
        .font_weight(W600)
        .text_color(TEXT_PILL)
        .child(auth_name(identity.auth_method)),
    )
    .child(icons::icon(Icon::ChevronRight, 14., 2.0, HINT))
    .when(ring, |this| this.child(focus_ring(13., 1.)))
    .into_any_element()
}

fn empty_box() -> gpui_kit::Div {
  div()
    .mt(px(16.))
    .bg(PANEL)
    .border_1()
    .border_color(WHITE_A06)
    .rounded(px(RADIUS))
    .px(px(16.))
    .py(px(30.))
    .flex()
    .flex_col()
    .items_center()
    .text_center()
}

/// `.id-empty`.
fn empty() -> impl IntoElement {
  empty_box()
    .child(
      div()
        .mb(px(14.))
        .text_size(text_px(13.))
        .text_color(TEXT_SUBTLE)
        .child(i18n::settings_identities_empty()),
    )
    .child(
      Button::new("settings-add-first", Kind::Action)
        .auto()
        .pad(18., 11.)
        .label(i18n::main_add_identity())
        .on_click(|_, cx| windows::open_editor(None, cx)),
    )
}

fn locked() -> impl IntoElement {
  empty_box()
    .debug_selector(|| "settings-vault-locked".into())
    .child(div().mb(px(12.)).child(icons::icon(Icon::Lock, 22., 1.8, TEXT_SUBTLE)))
    .child(
      div()
        .text_size(text_px(13.5))
        .font_weight(W600)
        .text_color(TEXT_SOFT)
        .child(i18n::manager_vault_locked()),
    )
    .child(
      div()
        .mt(px(4.))
        .text_size(text_px(12.5))
        .text_color(TEXT_SUBTLE)
        .child(i18n::manager_vault_locked_sub()),
    )
}
