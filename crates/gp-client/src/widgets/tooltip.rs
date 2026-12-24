//! Tooltips for 1.6.1's `title` attributes, through GPUI's `.tooltip()`.

use gpui_kit::{
  AnyView, App, AppContext as _, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled,
  Window, div,
};

use crate::theme::tokens::{MENU_BG, TEXT_SOFT, hexa};
use crate::theme::{px, shadow, text_px};

pub struct Tooltip {
  text: SharedString,
}

impl Tooltip {
  pub fn text(&self) -> &SharedString {
    &self.text
  }
}

impl Render for Tooltip {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    div()
      .debug_selector(|| "tooltip".into())
      .max_w(px(280.))
      .px(px(8.))
      .py(px(5.))
      .rounded(px(7.))
      .bg(MENU_BG)
      .border_1()
      .border_color(hexa(0xffffff, 0.1))
      .shadow(shadow::menu())
      .text_size(text_px(12.))
      .text_color(TEXT_SOFT)
      .child(self.text.clone())
  }
}

/// The builder `.tooltip()` takes, showing `text`.
pub fn build(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
  let text = text.into();
  move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}
