//! The vault screens (ui-main 9, 10, 1.18): first-run setup, the lock screen with the reset
//! warning, and the gpgui import.

use gp_client_core::session::snapshot::AppSnapshot;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, Context, Div, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Styled, StyledText, Window,
  div, relative,
};

use super::{MainView, Secret, SetupError};
use crate::i18n;
use crate::store::Disclosure;
use crate::theme::tokens::*;
use crate::theme::{gradient, px, shadow, text_px};
use crate::widgets::Mark as _;
use crate::widgets::button::{Button, Kind};
use crate::widgets::card;
use crate::widgets::field::{Field, Look as FieldLook};
use crate::widgets::icons::{self, Icon};
use crate::widgets::language::LanguagePicker;
use crate::widgets::scroll::ScrollArea;
use crate::widgets::switch::{OptinRow, Switch};

/// At least this many characters make a master PIN (ui-main 9.1).
const MIN_PIN: usize = 4;

impl MainView {
  /// First-run setup (ui-main 9.1): two PINs, the auto-unlock opt-in, Create vault, the language.
  pub(super) fn setup(&mut self, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let keyring = app.keyring_available;
    let ui = &self.store.read(cx).ui;
    let remember = ui.vault.remember && keyring;
    let busy = ui.vault.busy;
    let note_open = ui.disclosures.contains(&Disclosure::AutoUnlockNote);
    let error = match (self.local.setup_error, &ui.vault.error) {
      (Some(SetupError::TooShort), _) => Some(i18n::main_setup_too_short()),
      (Some(SetupError::Mismatch), _) => Some(i18n::main_setup_mismatch()),
      (None, Some(e)) => Some(i18n::vault_error(e)),
      (None, None) => None,
    };
    let help = if !keyring {
      i18n::main_auto_unlock_unavailable()
    } else if remember {
      i18n::main_auto_unlock_on()
    } else {
      i18n::main_auto_unlock_help()
    };
    let store = self.store.clone();
    let toggle = move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
      store.update(cx, |store, cx| {
        store.ui.vault.remember = on;
        cx.notify();
      });
    };
    let store = self.store.clone();
    let about = std::rc::Rc::new(move |_: &mut Window, cx: &mut gpui_kit::App| {
      store.update(cx, |store, cx| {
        let notes = &mut store.ui.disclosures;
        if !notes.remove(&Disclosure::AutoUnlockNote) {
          notes.insert(Disclosure::AutoUnlockNote);
        }
        cx.notify();
      });
    });
    let create = self.act(cx, Self::create_vault);
    let form = div()
      .w_full()
      .mt(px(8.))
      .text_left()
      .child(vault_label(i18n::main_setup_pin_label()))
      .child(
        div().id("setup-pin").mark("setup-pin").child(
          Field::new(
            self.field(Secret::Setup),
            i18n::main_setup_pin_placeholder(),
            PLACEHOLDER_UA,
          )
          .look(FieldLook::Vault),
        ),
      )
      .child(vault_label(i18n::main_setup_confirm_label()).mt(px(14.)))
      .child(
        div().id("setup-confirm").mark("setup-confirm").child(
          Field::new(
            self.field(Secret::Confirm),
            i18n::main_setup_confirm_placeholder(),
            PLACEHOLDER_UA,
          )
          .look(FieldLook::Vault),
        ),
      )
      .child(card::formlog(error.unwrap_or_default(), error.is_some()))
      .child(
        div().w_full().mt(px(4.)).child(
          OptinRow::new(
            Switch::new("auto-unlock", remember, i18n::main_auto_unlock_label()).on_toggle(toggle),
            i18n::main_auto_unlock_label(),
            help,
          )
          .on(remember)
          .disabled(!keyring)
          .info(i18n::main_auto_unlock_about(), about),
        ),
      )
      .when(note_open && keyring, |this| {
        this.child(
          div()
            .w_full()
            .mt(px(8.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(WHITE_A025)
            .border_1()
            .border_color(LINE2)
            .text_size(text_px(11.))
            .line_height(relative(1.55))
            .text_color(MUTED)
            .child(i18n::main_auto_unlock_note()),
        )
      })
      .child(
        div().mt(px(14.)).child(
          Button::new("create-vault", Kind::Action)
            .label(i18n::main_create_vault())
            .busy(busy)
            .on_click(move |window, cx| create(window, cx)),
        ),
      );
    let stack = stack()
      .child(badge(Icon::ShieldLock, 38.))
      .child(title(i18n::main_setup_title()))
      .child(sub(i18n::main_setup_sub()))
      .child(form);
    div()
      .size_full()
      .flex()
      .flex_col()
      .px(px(18.))
      .pt(px(6.))
      .pb(px(14.))
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(centred_in("setup", &self.scroll, stack, false)),
      )
      .child(
        div()
          .flex_none()
          .w_full()
          .pt(px(16.))
          .border_t_1()
          .border_color(LINE)
          .child(LanguagePicker::new(&self.language)),
      )
      .into_any_element()
  }

  pub(super) fn create_vault(&mut self, _: &mut Window, cx: &mut Context<Self>) {
    if self.store.read(cx).ui.vault.busy {
      return;
    }
    let pin = self.secret(Secret::Setup, cx);
    let confirm = self.secret(Secret::Confirm, cx);
    self.local.setup_error = if pin.chars().count() < MIN_PIN {
      Some(SetupError::TooShort)
    } else if *pin != *confirm {
      Some(SetupError::Mismatch)
    } else {
      None
    };
    if self.local.setup_error.is_none() {
      self.store.update(cx, |store, cx| store.create_vault(pin, cx));
    }
    cx.notify();
  }

  /// The lock screen (ui-main 9.2): the master PIN, Forgot, the language and the reset warning.
  pub(super) fn lock(&mut self, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let ui = &self.store.read(cx).ui;
    let error = match &ui.vault.error {
      Some(e) => Some(i18n::vault_error(e)),
      None if app.vault.unreadable => Some(i18n::main_vault_unreadable()),
      None => None,
    };
    let busy = ui.vault.busy;
    let reset_open = ui.disclosures.contains(&Disclosure::ResetWarning);
    let unlock = self.act(cx, Self::unlock);
    let warning = |open: bool| {
      move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
        this.store.update(cx, |store, cx| {
          if open {
            store.ui.disclosures.insert(Disclosure::ResetWarning);
          } else {
            store.ui.disclosures.remove(&Disclosure::ResetWarning);
          }
          cx.notify();
        });
      }
    };
    let forgot = self.act(cx, warning(true));
    let reset = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| store.reset_vault(cx))
    });
    let keep = self.act(cx, warning(false));
    let stack =
      stack()
        .child(badge(Icon::Padlock, 36.))
        .child(title(i18n::main_unlock()))
        .child(sub(i18n::main_lock_sub()))
        .child(
          div().id("lock-pin").mark("lock-pin").w_full().child(
            Field::new(self.field(Secret::Lock), i18n::main_master_pin_placeholder(), HINT).look(FieldLook::Pin),
          ),
        )
        .child(card::formlog(error.unwrap_or_default(), error.is_some()))
        .child(
          div().w_full().mt(px(14.)).child(
            Button::new("unlock", Kind::Action)
              .label(i18n::main_unlock())
              .busy(busy)
              .on_click(move |window, cx| unlock(window, cx)),
          ),
        )
        .when(!reset_open, |this| {
          this.child(
            div().mt(px(8.)).child(
              Button::new("forgot-pin", Kind::Link)
                .label(i18n::main_forgot_pin())
                .on_click(move |window, cx| forgot(window, cx)),
            ),
          )
        })
        .child(language_picker(&self.language))
        .when(reset_open, |this| {
          this.child(reset_warning(
            Button::new("reset-confirm", Kind::Danger)
              .label(i18n::main_reset_confirm())
              .on_click(move |window, cx| reset(window, cx)),
            Button::new("reset-cancel", Kind::Link)
              .label(i18n::common_cancel())
              .on_click(move |window, cx| keep(window, cx)),
          ))
        });
    centred("lock", &self.scroll, stack)
  }

  pub(super) fn unlock(&mut self, _: &mut Window, cx: &mut Context<Self>) {
    let pin = self.secret(Secret::Lock, cx);
    self.store.update(cx, |store, cx| store.unlock(pin, cx));
  }

  /// The gpgui import (ui-main 10): import, or start fresh without the old data.
  pub(super) fn import(&mut self, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let ui = &self.store.read(cx).ui;
    let busy = ui.import.busy;
    let error = ui
      .import
      .error
      .as_ref()
      .map(|e| card::formlog(i18n::import_error(e), true));
    let label = if busy {
      i18n::migrate_importing()
    } else if app.import.predecessor_installed {
      i18n::migrate_import()
    } else {
      i18n::migrate_import_keep()
    };
    let import = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| store.import(true, cx))
    });
    let fresh = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| store.import(false, cx))
    });
    let stack = stack()
      .child(div().w_full().mb(px(16.)).child(language_picker(&self.language)))
      .child(badge(Icon::Download, 34.))
      .child(title(i18n::migrate_title()))
      .child(sub(i18n::migrate_sub()))
      .children(error)
      .child(
        div().w_full().mt(px(14.)).child(
          Button::new("import", Kind::Action)
            .label(label)
            .disabled(busy)
            .on_click(move |window, cx| import(window, cx)),
        ),
      )
      .child(
        div().mt(px(8.)).child(
          Button::new("start-fresh", Kind::Link)
            .label(i18n::migrate_remove())
            .disabled(busy)
            .on_click(move |window, cx| fresh(window, cx)),
        ),
      );
    centred("import", &self.scroll, stack)
  }
}

/// The language row inside a centred stack, whose centring the dropdown's label does not take.
fn language_picker(state: &gpui_kit::Entity<crate::widgets::dropdown::DropdownState>) -> Div {
  div().w_full().text_left().child(LanguagePicker::new(state))
}

/// A centred column in a scroll area that fills the screen (`.view.center`).
fn centred(id: &'static str, scroll: &gpui_kit::ScrollHandle, stack: Div) -> AnyElement {
  centred_in(id, scroll, stack, true)
}

/// `padded`: the main window's padding is inside the scroll area; setup has it around its language row too.
fn centred_in(id: &'static str, scroll: &gpui_kit::ScrollHandle, stack: Div, padded: bool) -> AnyElement {
  ScrollArea::new(id, scroll)
    .child(
      div()
        .w_full()
        .min_h_full()
        .when(padded, |this| this.px(px(18.)).pt(px(6.)).pb(px(14.)))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(stack),
    )
    .into_any_element()
}

/// `.stack.vault`: at most 340 wide, centred.
fn stack() -> Div {
  div()
    .w_full()
    .max_w(px(340.))
    .flex()
    .flex_col()
    .items_center()
    .text_center()
}

/// `.vault-badge`: 86 square, the glyph in the soft accent.
fn badge(icon: Icon, size: f32) -> Div {
  div()
    .flex_none()
    .size(px(86.))
    .mb(px(18.))
    .rounded(px(26.))
    .bg(gradient::vault_badge())
    .border_1()
    .border_color(LINE)
    .shadow(shadow::vault_badge())
    .flex()
    .items_center()
    .justify_center()
    .child(icons::icon(icon, size, 1.6, ACCENT_SOFT))
}

fn title(text: &'static str) -> Div {
  div()
    .text_size(text_px(20.))
    .font_weight(W680)
    .text_color(TEXT_HEADING)
    .child(text)
}

fn sub(text: &'static str) -> Div {
  div()
    .mt(px(6.))
    .mb(px(18.))
    .max_w(px(280.))
    .text_size(text_px(12.5))
    .line_height(relative(1.5))
    .text_color(MUTED)
    .child(text)
}

/// `.vault-lbl`.
fn vault_label(text: &'static str) -> Div {
  div()
    .mb(px(8.))
    .text_left()
    .text_size(text_px(11.))
    .font_weight(W600)
    .text_color(FAINT)
    .child(i18n::capitals(text))
}

/// `.reset-warn`: the title in red, the consequence, then confirm and cancel.
fn reset_warning(confirm: Button, cancel: Button) -> Div {
  let title = i18n::main_reset_title();
  let text = format!("{title} {}", i18n::main_reset_body());
  let strong = HighlightStyle {
    color: Some(RED.into()),
    font_weight: Some(W700),
    ..HighlightStyle::default()
  };
  div()
    .w_full()
    .mt(px(10.))
    .px(px(14.))
    .py(px(13.))
    .rounded(px(11.))
    .bg(RED_A07)
    .border_1()
    .border_color(hexa(0xfb7185, 0.25))
    .text_left()
    .child(
      div()
        .text_size(text_px(12.))
        .line_height(relative(1.55))
        .text_color(RESET_WARN_TEXT)
        .child(StyledText::new(text).with_highlights([(0..title.len(), strong)])),
    )
    .child(
      div()
        .mt(px(12.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(confirm)
        .child(cancel),
    )
}
