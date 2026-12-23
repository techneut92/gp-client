//! The "Saved" toast (S10): a green pill at the bottom right of the visible pane, shown only after a
//! save succeeded, for 1.3 s, fading and rising in over 200 ms. The pane owns a [`ToastState`] and
//! observes it; the [`Toast`] element sits last in the pane, which must be `relative()`.

use std::sync::Arc;

use gpui_kit::base::{Transition, transition};
use gpui_kit::{
  App, Context, Div, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
  Styled, Task, Window, div,
};

use super::icons::{self, Icon};
use crate::theme::tokens::{ON_GREEN, W650};
use crate::theme::{gradient, motion, px, shadow, text_px};

#[derive(Default)]
pub struct ToastState {
  text: SharedString,
  visible: bool,
  _hide: Option<Task<()>>,
}

impl ToastState {
  /// Shows `text` for 1.3 s; a second call restarts the time.
  pub fn show(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
    self.text = text.into();
    self.visible = true;
    self._hide = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(motion::SAVED_TOAST_VISIBLE).await;
      let _ = this.update(cx, |this, cx| {
        this.visible = false;
        cx.notify();
      });
    }));
    cx.notify();
  }

  pub fn is_visible(&self) -> bool {
    self.visible
  }

  pub fn text(&self) -> &SharedString {
    &self.text
  }
}

#[derive(IntoElement)]
pub struct Toast {
  id: ElementId,
  state: Entity<ToastState>,
}

impl Toast {
  pub fn new(id: impl Into<ElementId>, state: &Entity<ToastState>) -> Self {
    Self {
      id: id.into(),
      state: state.clone(),
    }
  }
}

impl RenderOnce for Toast {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let state = self.state.read(cx);
    let visible = state.visible;
    let text = state.text.clone();
    let shown = transition(
      ElementId::NamedChild(Arc::new(self.id), "shown".into()),
      if visible { 1.0_f32 } else { 0.0 },
      Transition::new(motion::T_SAVED).ease(motion::ease()),
      window,
      cx,
    );
    if shown <= 0.0 {
      return div().into_any_element();
    }
    pill(text)
      .debug_selector(|| "toast".into())
      .absolute()
      .right(px(18.))
      .bottom(px(16. - 8. * (1. - shown)))
      .opacity(shown)
      .into_any_element()
  }
}

/// The toast's pill on its own.
pub fn pill(text: impl Into<SharedString>) -> Div {
  div()
    .flex()
    .items_center()
    .gap(px(6.))
    .px(px(13.))
    .py(px(7.))
    .rounded_full()
    .bg(gradient::green())
    .shadow(shadow::saved())
    .text_size(text_px(12.))
    .font_weight(W650)
    .text_color(ON_GREEN)
    .child(icons::icon(Icon::Check, 13., 3.0, ON_GREEN))
    .child(text.into())
}
