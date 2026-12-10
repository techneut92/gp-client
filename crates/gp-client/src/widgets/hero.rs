//! The status hero (ui-main 7.2): the orb, the state title and its sub-line. Compact while a
//! challenge card shows.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px};

use crate::theme::orb::Orb;
use crate::theme::tokens::{MUTED, TEXT_HEADING, W680, tabular_nums};

#[derive(IntoElement)]
pub struct Hero {
  kind: u8,
  title: SharedString,
  sub: Option<SharedString>,
  compact: bool,
}

impl Hero {
  /// `kind` is `ConnSnapshot::kind()`: it picks the orb's colour and motion.
  pub fn new(kind: u8, title: impl Into<SharedString>) -> Self {
    Self {
      kind,
      title: title.into(),
      sub: None,
      compact: false,
    }
  }

  pub fn sub(mut self, sub: impl Into<SharedString>) -> Self {
    self.sub = Some(sub.into());
    self
  }

  pub fn compact(mut self, compact: bool) -> Self {
    self.compact = compact;
    self
  }
}

impl RenderOnce for Hero {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    div()
      .w_full()
      .flex()
      .flex_col()
      .items_center()
      .pt(px(26.))
      .pb(px(18.))
      .child(Orb::new(self.kind, self.compact))
      .child(
        div()
          .mt(px(18.))
          .text_size(px(if self.compact { 17. } else { 21. }))
          .font_weight(W680)
          .text_color(TEXT_HEADING)
          .child(self.title),
      )
      .child(
        div()
          .mt(px(5.))
          .min_h(px(16.))
          .text_size(px(12.5))
          .font_features(tabular_nums())
          .text_color(MUTED)
          .when_some(self.sub, |this, sub| this.child(sub)),
      )
  }
}
