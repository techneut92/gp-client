//! A value between a minus and a plus. For the keyboard and a screen reader it is one control: the arrow
//! keys, + and - change it.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AccessibleAction, App, ElementId, InteractiveElement, IntoElement, KeyBinding, ParentElement, RenderOnce, Role,
  SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use super::icons::{self, Icon};
use super::{Handler, Mark as _, focus_handle, focus_ring, keyboard_focused, menu};
use crate::theme::tokens::*;
use crate::theme::{control_text, px, text_px};

const CONTEXT: &str = "GpStepper";

pub fn init(cx: &mut App) {
  cx.bind_keys([
    // Of the number pad on Linux. Windows gives those the names + and -.
    KeyBinding::new("add", menu::Up, Some(CONTEXT)),
    KeyBinding::new("subtract", menu::Down, Some(CONTEXT)),
    KeyBinding::new("up", menu::Up, Some(CONTEXT)),
    KeyBinding::new("right", menu::Up, Some(CONTEXT)),
    KeyBinding::new("+", menu::Up, Some(CONTEXT)),
    KeyBinding::new("=", menu::Up, Some(CONTEXT)),
    KeyBinding::new("down", menu::Down, Some(CONTEXT)),
    KeyBinding::new("left", menu::Down, Some(CONTEXT)),
    KeyBinding::new("-", menu::Down, Some(CONTEXT)),
  ]);
}

/// A number, and the text that shows it.
#[derive(Debug, Clone)]
pub struct Value {
  pub number: u16,
  pub text: SharedString,
}

#[derive(IntoElement)]
pub struct Stepper {
  id: ElementId,
  label: SharedString,
  value: Value,
  range: [u16; 2],
  less: Option<Handler>,
  more: Option<Handler>,
}

impl Stepper {
  /// `label` names it for assistive technology, and `range` has the least and the most.
  pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, value: Value, range: [u16; 2]) -> Self {
    Self {
      id: id.into(),
      label: label.into(),
      value,
      range,
      less: None,
      more: None,
    }
  }

  /// Without a handler the minus is off.
  pub fn less(mut self, less: Option<Handler>) -> Self {
    self.less = less;
    self
  }

  /// Without a handler the plus is off.
  pub fn more(mut self, more: Option<Handler>) -> Self {
    self.more = more;
    self
  }
}

/// One of the two ends. The whole control is what the keyboard and a screen reader find.
fn end(name: String, icon: Icon, step: Option<Handler>) -> impl IntoElement {
  let on = step.is_some();
  div()
    .id(ElementId::Name(name.clone().into()))
    .mark(name)
    .flex_none()
    .w(px(36.))
    .h_full()
    .flex()
    .items_center()
    .justify_center()
    .when_some(step, |this, step| {
      this
        .cursor_pointer()
        .hover(|style| style.bg(WHITE_A06))
        .on_click(move |_, window, cx| step(window, cx))
    })
    .when(!on, |this| this.opacity(0.35).cursor_not_allowed())
    .child(icons::icon(icon, 13., 2.2, TEXT_SOFT))
}

impl RenderOnce for Stepper {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let focus = focus_handle(&self.id, window, cx);
    let ring = keyboard_focused(&focus, window);
    let name = format!("stepper-{}", self.id);
    let [least, most] = self.range.map(f64::from);
    control_text(div())
      .id(self.id)
      .mark(name.clone())
      .role(Role::SpinButton)
      .aria_label(self.label)
      .aria_value(self.value.text.clone())
      .aria_numeric_value(self.value.number.into())
      .aria_min_numeric_value(least)
      .aria_max_numeric_value(most)
      .track_focus(&focus)
      .tab_index(0)
      .key_context(CONTEXT)
      .map(|this| match self.more.clone() {
        Some(more) => {
          let act = more.clone();
          this
            .on_action(move |_: &menu::Up, window, cx| more(window, cx))
            .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| act(window, cx))
        }
        None => this,
      })
      .map(|this| match self.less.clone() {
        Some(less) => {
          let act = less.clone();
          this
            .on_action(move |_: &menu::Down, window, cx| less(window, cx))
            .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| act(window, cx))
        }
        None => this,
      })
      .relative()
      .h(px(38.))
      .flex()
      .items_center()
      .rounded(px(RADIUS_SM))
      .bg(FIELD)
      .border_1()
      .border_color(LINE)
      .child(
        div()
          .size_full()
          .flex()
          .items_center()
          .overflow_hidden()
          .rounded(px(RADIUS_SM - 1.))
          .child(end(format!("{name}-less"), Icon::Minus, self.less))
          .child(
            div()
              .flex_1()
              .flex()
              .justify_center()
              .text_size(text_px(13.))
              .text_color(TEXT)
              .child(self.value.text),
          )
          .child(end(format!("{name}-more"), Icon::Plus, self.more)),
      )
      .when(ring, |this| this.child(focus_ring(RADIUS_SM, 1.0)))
  }
}
