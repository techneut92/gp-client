//! The 44x26 switch (`.switch`), the rows that carry one, and the check row of the gateway picker.

use std::rc::Rc;

use gpui_kit::base::{Button as BaseButton, Transition, transition};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString, StatefulInteractiveElement,
  Styled, Window, div, relative,
};

use super::icons::{self, Icon};
use super::{Handler, Mark as _, focus_handle, focus_ring, keyboard_focused, tooltip};
use crate::theme::tokens::*;
use crate::theme::{gradient, motion, px, shadow, text_px};

/// What a toggle does with its new value.
pub type OnToggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub const WIDTH: f32 = 44.0;
pub const HEIGHT: f32 = 26.0;
pub const KNOB: f32 = 20.0;
pub const INSET: f32 = 3.0;

/// The knob's left edge: 3 when off, 21 when on.
pub fn knob_left(on: bool) -> f32 {
  if on { WIDTH - KNOB - INSET } else { INSET }
}

#[derive(IntoElement)]
pub struct Switch {
  id: ElementId,
  on: bool,
  disabled: bool,
  /// Whether a disabled switch fades itself; a row that fades as a whole turns this off.
  dim: bool,
  label: SharedString,
  on_toggle: Option<OnToggle>,
}

impl Switch {
  /// `label` names the switch for assistive technology (1.6.1's `aria-label`).
  pub fn new(id: impl Into<ElementId>, on: bool, label: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      on,
      disabled: false,
      dim: true,
      label: label.into(),
      on_toggle: None,
    }
  }

  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }

  pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
    self.on_toggle = Some(Rc::new(f));
    self
  }
}

impl RenderOnce for Switch {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let focus = focus_handle(&self.id, window, cx);
    let ring = !self.disabled && keyboard_focused(&focus, window);
    let knob_id = ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "knob".into());
    let left = transition(
      knob_id,
      knob_left(self.on),
      Transition::new(motion::T_SWITCH).ease(motion::ease()),
      window,
      cx,
    );
    let selector = format!("switch-{}", self.id);
    let knob_selector = format!("switch-{}-knob", self.id);
    let on = self.on;
    BaseButton::new(self.id)
      .track_focus(&focus)
      .disabled(self.disabled)
      .accessibility_label(self.label)
      .mark(selector)
      .relative()
      .flex_none()
      .w(px(WIDTH))
      .h(px(HEIGHT))
      .rounded_full()
      .map(|this| {
        if on {
          this.bg(gradient::accent())
        } else {
          this.bg(SWITCH_OFF)
        }
      })
      .when(self.disabled && self.dim, |this| this.opacity(0.5))
      .when(self.disabled, |this| this.cursor_not_allowed())
      .when(!self.disabled, |this| this.cursor_pointer())
      .when_some(self.on_toggle, |this, on_toggle| {
        this.on_click(move |_, window, cx| on_toggle(!on, window, cx))
      })
      .child(
        div()
          .debug_selector(move || knob_selector)
          .absolute()
          .top(px(INSET))
          .left(px(left))
          .size(px(KNOB))
          .rounded_full()
          .bg(WHITE)
          .shadow(shadow::switch_knob()),
      )
      .when(ring, |this| this.child(focus_ring(HEIGHT / 2.0, 0.0)))
  }
}

/// Where a titled switch sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowLook {
  /// `.toggle-item`: in a list, a hairline under each row.
  Item,
  /// `.switch-row`: the last row of a card, a line above it.
  Row,
  /// `.idn-toggle`: its own dark card (editor).
  Card,
}

/// A title, an optional description and a switch on the right.
#[derive(IntoElement)]
pub struct SwitchRow {
  switch: Switch,
  title: SharedString,
  desc: Option<SharedString>,
  look: RowLook,
  last: bool,
}

impl SwitchRow {
  pub fn new(switch: Switch, title: impl Into<SharedString>) -> Self {
    Self {
      switch,
      title: title.into(),
      desc: None,
      look: RowLook::Item,
      last: false,
    }
  }

  pub fn desc(mut self, desc: impl Into<SharedString>) -> Self {
    self.desc = Some(desc.into());
    self
  }

  pub fn look(mut self, look: RowLook) -> Self {
    self.look = look;
    self
  }

  /// The last `.toggle-item` of a list draws no hairline under it.
  pub fn last(mut self, last: bool) -> Self {
    self.last = last;
    self
  }
}

impl RenderOnce for SwitchRow {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let text = div()
      .flex_1()
      .min_w_0()
      .child(
        div()
          .text_size(text_px(13.))
          .font_weight(W500)
          .text_color(TEXT_SOFT)
          .child(self.title),
      )
      .when_some(self.desc, |this, desc| {
        this.child(
          div()
            .mt(px(2.))
            .text_size(text_px(11.5))
            .line_height(relative(LINE_HEIGHT_TEXT))
            .text_color(FAINT)
            .child(desc),
        )
      });
    let row = div()
      .flex()
      .items_center()
      .justify_between()
      .gap(px(12.))
      .child(text)
      .child(self.switch);
    match self.look {
      RowLook::Item => row
        .gap(px(14.))
        .py(px(11.))
        .when(!self.last, |this| this.border_b_1().border_color(WHITE_A04)),
      RowLook::Row => row.mt(px(18.)).pt(px(15.)).border_t_1().border_color(LINE2),
      RowLook::Card => row
        .px(px(14.))
        .py(px(12.))
        .rounded(px(13.))
        .bg(SURFACE_DEEP)
        .border_1()
        .border_color(WHITE_A06),
    }
  }
}

/// `.vault-optin`: the auto-unlock row. Only its switch toggles.
#[derive(IntoElement)]
pub struct OptinRow {
  switch: Switch,
  label: SharedString,
  help: SharedString,
  on: bool,
  disabled: bool,
  info: Option<(SharedString, Handler)>,
}

impl OptinRow {
  /// `help` is the line under the label; with `on` it gets the green check (`main_auto_unlock_on`).
  pub fn new(switch: Switch, label: impl Into<SharedString>, help: impl Into<SharedString>) -> Self {
    Self {
      switch,
      label: label.into(),
      help: help.into(),
      on: false,
      disabled: false,
      info: None,
    }
  }

  pub fn on(mut self, on: bool) -> Self {
    self.on = on;
    self
  }

  /// No keyring: the row or its switch fades, and the switch and info button stop.
  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }

  /// The "?" button: its tooltip and what it toggles.
  pub fn info(mut self, about: impl Into<SharedString>, on_click: Handler) -> Self {
    self.info = Some((about.into(), on_click));
    self
  }
}

impl RenderOnce for OptinRow {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let on = self.on && !self.disabled;
    let info_id = ElementId::NamedChild(std::sync::Arc::new(self.switch.id.clone()), "info".into());
    let info_selector = format!("optin-info-{}", self.switch.id);
    let info = self.info.filter(|_| !self.disabled).map(|(about, on_click)| {
      let id = info_id;
      let focus = focus_handle(&id, window, cx);
      let ring = keyboard_focused(&focus, window);
      BaseButton::new(id)
        .track_focus(&focus)
        .mark(info_selector)
        .accessibility_label(about.clone())
        .relative()
        .size(px(16.))
        .rounded_full()
        .border_1()
        .border_color(LINE)
        .text_size(text_px(10.))
        .font_weight(W700)
        .text_color(MUTED)
        .cursor_pointer()
        .hover(|s| s.text_color(ACCENT_SOFT).border_color(hexa(0x54a8ff, 0.5)))
        .tooltip(tooltip::build(about))
        .on_click(move |_, window, cx| on_click(window, cx))
        .child("?")
        .when(ring, |this| this.child(focus_ring(8.0, 1.0)))
    });
    let help = div()
      .mt(px(3.))
      .flex()
      .items_center()
      .text_size(text_px(11.5))
      .line_height(relative(1.5))
      .text_color(if on { GREEN_SOFT } else { FAINT })
      .when(on, |this| {
        this.child(div().mr(px(5.)).child(icons::icon(Icon::Check, 13., 2.6, GREEN)))
      })
      .child(div().flex_1().min_w_0().child(self.help));
    div()
      .w_full()
      .flex()
      .items_center()
      .gap(px(12.))
      .px(px(14.))
      .py(px(12.))
      .rounded(px(RADIUS_SM))
      .bg(if on { ACCENT_A06 } else { FIELD })
      .border_1()
      .border_color(if on { hexa(0x54a8ff, 0.5) } else { LINE })
      .when(self.disabled && !COMPACT, |this| this.opacity(0.5))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .child(
            div()
              .flex()
              .items_center()
              .gap(px(7.))
              .child(
                div()
                  .text_size(text_px(13.))
                  .font_weight(W600)
                  .text_color(TEXT_SOFT)
                  .child(self.label),
              )
              .children(info),
          )
          .child(help),
      )
      .child(in_optin_row(self.switch, self.disabled))
  }
}

/// The switch of an [`OptinRow`], which stops with it. A disabled row of the full design fades as a whole,
/// so its switch is not dimmed a second time (1.6.1's `.vault-optin.disabled` changes only the cursor). In
/// the compact design only the switch fades: the line that says why has to stay readable.
fn in_optin_row(switch: Switch, row_disabled: bool) -> Switch {
  if row_disabled {
    Switch {
      disabled: true,
      dim: COMPACT,
      ..switch
    }
  } else {
    switch
  }
}

/// A checkbox row: the gateway picker's "Always use this gateway" (1.18). The whole row toggles.
#[derive(IntoElement)]
pub struct CheckRow {
  id: ElementId,
  checked: bool,
  disabled: bool,
  label: SharedString,
  on_toggle: Option<OnToggle>,
}

impl CheckRow {
  pub fn new(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      checked,
      disabled: false,
      label: label.into(),
      on_toggle: None,
    }
  }

  /// Faded like a disabled switch, and it does not toggle.
  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }

  pub fn on_toggle(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
    self.on_toggle = Some(Rc::new(f));
    self
  }
}

impl RenderOnce for CheckRow {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let focus = focus_handle(&self.id, window, cx);
    let disabled = self.disabled;
    let ring = !disabled && keyboard_focused(&focus, window);
    let checked = self.checked;
    let selector = format!("check-{}", self.id);
    let box_ = div()
      .flex_none()
      .size(px(17.))
      .rounded(px(5.))
      .flex()
      .items_center()
      .justify_center()
      .map(|this| {
        if checked {
          this
            .bg(gradient::accent())
            .child(icons::icon(Icon::Check, 12., 3.0, ON_ACCENT))
        } else {
          this.bg(FIELD).border_1().border_color(hexa(0xffffff, 0.2))
        }
      });
    BaseButton::new(self.id)
      .track_focus(&focus)
      .disabled(disabled)
      .accessibility_label(self.label.clone())
      .mark(selector)
      .relative()
      .w_full()
      .justify_start()
      .gap(px(10.))
      .px(px(4.))
      .py(px(6.))
      .rounded(px(8.))
      .text_size(text_px(12.5))
      .text_color(if checked { TEXT_SOFT } else { MUTED })
      .when(disabled, |this| this.opacity(0.5).cursor_not_allowed())
      .when(!disabled, |this| {
        this.cursor_pointer().hover(|s| s.text_color(TEXT_SOFT))
      })
      .when_some(self.on_toggle.filter(|_| !disabled), |this, on_toggle| {
        this.on_click(move |_, window, cx| on_toggle(!checked, window, cx))
      })
      .child(box_)
      .child(self.label)
      .when(ring, |this| this.child(focus_ring(8.0, 0.0)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_knob_sits_three_pixels_in_from_either_end() {
    assert_eq!(knob_left(false), 3.0);
    assert_eq!(knob_left(true), 21.0);
    assert_eq!(knob_left(true) + KNOB + INSET, WIDTH);
  }
}
