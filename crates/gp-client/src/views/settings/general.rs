//! The General tab (ui-settings 5): the switches, the language and the tray icon. Every change saves
//! the whole form; the toast shows once core has written it, and a failed write shows its error (S10).
//! The error and the toast go through the store, so a re-created window keeps them.

use std::cell::Cell;
use std::rc::Rc;

use gp_client_core::config::{ConfigError, InterfaceSize, SettingsForm, TrayIcon};
use gp_client_core::session::snapshot::AppSnapshot;
use gpui_kit::base::ElementExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels, ScrollHandle,
  SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, div,
};

use super::{SettingsView, footnote, handler, pressable};
use crate::i18n;
use crate::store;
use crate::theme::tokens::*;
use crate::theme::{self, gradient, px, shadow, text_px};
use crate::widgets::card::{self, Status};
use crate::widgets::dropdown::{DropdownEvent, DropdownState};
use crate::widgets::icons::{self, Art, Icon};
use crate::widgets::language;
use crate::widgets::stepper::{Stepper, Value};
use crate::widgets::switch::{Switch, SwitchRow};
use crate::widgets::{Handler, focus_ring, tooltip};
use crate::windows::{self, Surface};

pub(super) struct General {
  pub(super) language: Entity<DropdownState>,
  /// The form as the user last set it, shown until core answers that save.
  pending: Option<(u64, SettingsForm)>,
  saves: u64,
  /// Where the control of the size of the interface was in the last frame of the window.
  size_at: Rc<Cell<Option<Pixels>>>,
}

impl General {
  pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> (Self, Subscription) {
    let configured = store::entity(cx).read(cx).app.config.locale.clone();
    let language = language::state(configured.as_deref(), window, cx);
    let subscription = cx.subscribe_in(&language, window, |_, _, event: &DropdownEvent, _, cx| {
      let DropdownEvent::Changed(value) = event;
      store::core(cx).set_locale(language::choice_of(value));
    });
    let general = Self {
      language,
      pending: None,
      saves: 0,
      size_at: Rc::default(),
    };
    (general, subscription)
  }

  /// How far below the top of the pane the control of the size is, when it is in sight. There it stays when the
  /// size changes, so that the next step is not out of reach.
  pub(super) fn size_below(&self, pane: &ScrollHandle) -> Pixels {
    let pane = pane.bounds();
    let at = self.size_at.get().filter(|y| (pane.top()..pane.bottom()).contains(y));
    at.map_or(Pixels::ZERO, |y| y - pane.top())
  }

  /// A saved form shows until the config core publishes carries it.
  pub(super) fn store_changed(&mut self, saved: &SettingsForm) {
    if self.pending.as_ref().is_some_and(|(_, form)| form == saved) {
      self.pending = None;
    }
  }

  /// What the switches and cards show.
  pub(super) fn form(&self, app: &AppSnapshot) -> SettingsForm {
    match &self.pending {
      Some((_, form)) => form.clone(),
      None => saved_form(app),
    }
  }
}

pub(super) fn saved_form(app: &AppSnapshot) -> SettingsForm {
  SettingsForm {
    tray_icon: app.config.tray_icon(),
    run_at_startup: app.config.run_at_startup,
    start_minimized: app.config.start_minimized,
    remember_unlock: app.config.remember_unlock,
  }
}

impl SettingsView {
  /// Saves `change` applied to the form on screen.
  pub(super) fn save(&mut self, change: impl FnOnce(&mut SettingsForm), cx: &mut Context<Self>) {
    let app = store::entity(cx).read(cx).app.clone();
    let mut form = self.general.form(&app);
    change(&mut form);
    if form == self.general.form(&app) {
      return;
    }
    self.general.saves += 1;
    let save = self.general.saves;
    self.general.pending = Some((save, form.clone()));
    let reply = store::core(cx).save_settings(form);
    let store = store::entity(cx).downgrade();
    cx.spawn(async move |this, cx| {
      let result = reply.await;
      let latest = this.update(cx, |this, _| this.general.saves == save).unwrap_or(true);
      let _ = store.update(cx, |store, cx| {
        match &result {
          Ok(Ok(())) if latest => {
            store.ui.settings_save_error = None;
            store.ui.settings_saved = windows::is_open(Surface::Settings, cx);
          }
          Ok(Ok(())) => {}
          Ok(Err(e)) => {
            tracing::warn!("settings not saved: {e:?}");
            store.ui.settings_save_error = Some(e.clone());
          }
          Err(_) => tracing::warn!("settings not saved: core did not answer"),
        }
        cx.notify();
      });
      if latest && !matches!(result, Ok(Ok(()))) {
        let _ = this.update(cx, |this, cx| {
          this.general.pending = None;
          cx.notify();
        });
      }
    })
    .detach();
    cx.notify();
  }

  pub(super) fn general_tab(
    &mut self,
    app: &AppSnapshot,
    error: Option<&ConfigError>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let form = self.general.form(app);
    let selected = language::value_of(&i18n::choice(app.config.locale.as_deref()));
    self
      .general
      .language
      .update(cx, |state, cx| state.select(Some(&selected), cx));
    let keyring = app.keyring_available;
    let switch =
      |id: &'static str, on: bool, title: &'static str, cx: &mut Context<Self>, set: fn(&mut SettingsForm, bool)| {
        let view = cx.entity().downgrade();
        Switch::new(id, on, title).on_toggle(move |value, _, cx| {
          let _ = view.update(cx, |this, cx| this.save(|form| set(form, value), cx));
        })
      };
    let run = switch(
      "settings-run-at-startup",
      form.run_at_startup,
      i18n::settings_run_at_startup(),
      cx,
      |form, on| form.run_at_startup = on,
    );
    let minimized = switch(
      "settings-start-minimized",
      form.start_minimized,
      i18n::settings_start_minimized(),
      cx,
      |form, on| form.start_minimized = on,
    );
    let remember = switch(
      "settings-remember-unlock",
      form.remember_unlock && keyring,
      i18n::settings_remember_unlock(),
      cx,
      |form, on| form.remember_unlock = on,
    )
    .disabled(!keyring);
    let language_row = row(
      Some(Icon::GlobeLanguage),
      i18n::language_label(),
      i18n::language_sub(),
      div()
        .w(px(CONTROL_WIDTH))
        .child(language::dropdown(&self.general.language, cx)),
    );
    let size_at = self.general.size_at.clone();
    let size_row = size_row(app.config.interface_size, window, cx)
      .on_prepaint(move |bounds, _, _| size_at.set(Some(bounds.center().y)));
    let notices = app
      .config_unreadable
      .then(|| {
        card::status_box(i18n::settings_config_unreadable(), Status::Neutral)
          .mt(px(0.))
          .mb(px(14.))
      })
      .into_iter()
      .chain(error.map(|error| {
        card::status_box(i18n::config_error(error), Status::Error)
          .mt(px(0.))
          .mb(px(14.))
          .debug_selector(|| "settings-save-error".into())
      }));
    card::section(i18n::settings_nav_general(), Some(i18n::settings_general_desc().into()))
      .children(notices)
      .child(
        div()
          .border_t_1()
          .border_color(LINE2)
          .pt(px(6.))
          // Nothing to click is above it, or below its buttons in the row that follows: the page moves too when the
          // interface gets another size.
          .child(size_row)
          .child(SwitchRow::new(run, i18n::settings_run_at_startup()).desc(i18n::settings_run_at_startup_desc()))
          .child(
            SwitchRow::new(minimized, i18n::settings_start_minimized()).desc(i18n::settings_start_minimized_desc()),
          )
          .child(language_row)
          .child(
            div()
              .debug_selector(move || {
                let line = if keyring { "desc" } else { "unavailable" };
                format!("settings-remember-unlock-{line}")
              })
              .child(
                SwitchRow::new(remember, i18n::settings_remember_unlock()).desc(if keyring {
                  i18n::settings_remember_unlock_desc()
                } else {
                  i18n::main_auto_unlock_unavailable()
                }),
              ),
          ),
      )
      .child(div().mt(px(18.)).child(card::label(i18n::settings_tray_icon())))
      .child(
        div()
          .flex()
          .gap(px(12.))
          .child(tray_card(TrayIcon::Shield, form.tray_icon, window, cx))
          .child(tray_card(TrayIcon::Ring, form.tray_icon, window, cx)),
      )
      .child(footnote(i18n::settings_tray_help()))
      .into_any_element()
  }
}

/// The width of a control on the right. A mouse that stays still while the interface gets another size is at another
/// place of the page. In a narrower stepper the minus came below it after a click on the plus.
const CONTROL_WIDTH: f32 = 180.0;

/// A title with a line below it, and a control on the right.
fn row(icon: Option<Icon>, title: &'static str, sub: impl IntoElement, control: impl IntoElement) -> Div {
  let icon = icon.map(|icon| div().mr(px(6.)).child(icons::icon(icon, 14., 1.8, TEXT_SOFT)));
  div()
    .flex()
    .items_center()
    .justify_between()
    .gap(px(14.))
    .py(px(11.))
    .border_b_1()
    .border_color(WHITE_A04)
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .flex()
            .items_center()
            .text_size(text_px(13.))
            .font_weight(W500)
            .text_color(TEXT_SOFT)
            .children(icon)
            .child(title),
        )
        .child(div().mt(px(2.)).text_size(text_px(11.5)).text_color(FAINT).child(sub)),
    )
    .child(div().flex_none().child(control))
}

/// The size of the interface. It shows what is drawn, which is less than `chosen` on a screen that is too small.
fn size_row(chosen: InterfaceSize, window: &mut Window, cx: &mut App) -> Div {
  let drawn = theme::interface_size();
  let larger = windows::larger(cx);
  let no_room = larger.is_none() && drawn.larger().is_some();
  let step = |size: Option<InterfaceSize>| -> Option<Handler> {
    size.map(|size| -> Handler { Rc::new(move |_, cx| windows::choose(Some(size), cx)) })
  };
  let [least, .., most] = InterfaceSize::STEPS.map(InterfaceSize::percent);
  let value = Value {
    number: drawn.percent(),
    text: i18n::settings_size_percent(drawn.percent()).into(),
  };
  let text = if no_room {
    i18n::settings_size_no_room()
  } else {
    i18n::settings_size_desc()
  };
  let control = div()
    .flex()
    .items_center()
    .gap(px(6.))
    .children((chosen != InterfaceSize::USUAL).then(|| usual_size(window, cx)))
    .child(
      div().w(px(CONTROL_WIDTH)).child(
        Stepper::new("settings-size", i18n::settings_size(), value, [least, most])
          .less(step(drawn.smaller()))
          .more(step(larger)),
      ),
    );
  let sub = div().debug_selector(move || format!("settings-size-{}", if no_room { "no-room" } else { "desc" }));
  row(None, i18n::settings_size(), sub.child(text), control)
}

/// The way back to the usual size.
fn usual_size(window: &mut Window, cx: &mut App) -> AnyElement {
  let text: SharedString = i18n::settings_size_reset().into();
  let (button, ring) = pressable("settings-size-reset", text.clone(), window, cx);
  button
    .flex_none()
    .size(px(30.))
    .rounded(px(8.))
    .hover(|style| style.bg(WHITE_A08))
    .tooltip(tooltip::build(text))
    .on_click(|_, _, cx| windows::choose(Some(InterfaceSize::USUAL), cx))
    .child(icons::icon(Icon::Refresh, 14., 1.8, MUTED))
    .when(ring, |this| this.child(focus_ring(8., 0.)))
    .into_any_element()
}

/// `.tray-card`: the three tray states of one icon set, its name and the check when selected.
fn tray_card(icon: TrayIcon, selected: TrayIcon, window: &mut Window, cx: &mut Context<SettingsView>) -> AnyElement {
  let (id, name, art) = match icon {
    TrayIcon::Shield => (
      "settings-tray-shield",
      i18n::settings_tray_shield(),
      [Art::TrayShieldIdle, Art::TrayShieldBusy, Art::TrayShieldOn],
    ),
    TrayIcon::Ring => (
      "settings-tray-ring",
      i18n::settings_tray_ring(),
      [Art::TrayRingIdle, Art::TrayRingBusy, Art::TrayRingOn],
    ),
  };
  let on = icon == selected;
  let (button, ring) = pressable(id, name, window, cx);
  button
    .flex_1()
    .min_w_0()
    .flex_col()
    .items_start()
    .justify_start()
    .gap(px(13.))
    .p(px(14.))
    .rounded(px(14.))
    .bg(FIELD)
    .border_1()
    .border_color(if on { hexa(0x54a8ff, 0.6) } else { LINE })
    .when(on, |this| this.shadow(shadow::inner_ring(hexa(0x54a8ff, 0.4))))
    .when(!on, |this| this.hover(|s| s.border_color(hexa(0xffffff, 0.18))))
    .on_click({
      let pick = handler(cx, move |this, _, cx| this.save(|form| form.tray_icon = icon, cx));
      move |_, window, cx| pick(window, cx)
    })
    .child(
      div()
        .flex()
        .gap(px(11.))
        .children(art.map(|art| icons::art(art, window).size(px(26.)))),
    )
    .child(
      div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(
          div()
            .text_size(text_px(13.))
            .font_weight(W600)
            .text_color(TEXT)
            .child(name),
        )
        .when(on, |this| {
          this.child(
            div()
              .size(px(18.))
              .rounded_full()
              .bg(gradient::accent())
              .flex()
              .items_center()
              .justify_center()
              .child(icons::icon(Icon::Check, 11., 3.2, ON_ACCENT)),
          )
        }),
    )
    .when(ring, |this| this.child(focus_ring(14., 1.)))
    .into_any_element()
}
