//! The status hero (ui-main 7.2): the orb, the state title and its sub-line. Compact while a
//! challenge card shows.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div};

use crate::theme::orb::Orb;
use crate::theme::tokens::{LINE_HEIGHT_TEXT, MAIN_SIZE, MUTED, TEXT_HEADING, W680, tabular_nums};
use crate::theme::{exact, line_carry, px, text_px, text_size};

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

/// `.status-sub`'s height when it is empty.
const SUB_MIN_HEIGHT: f32 = 16.0;
const SUB_SIZE: f32 = 12.5;
/// The width the main window leaves the hero inside its padding.
const SUB_WIDTH: f32 = MAIN_SIZE.0 - 2. * 18.;

/// The title and the sub-line as WebKit stacks them; an empty sub-line keeps its minimum height.
fn carry(title_size: f32, sub: bool) -> f32 {
  let sub = if sub {
    text_size(SUB_SIZE) * LINE_HEIGHT_TEXT
  } else {
    f32::from(px(SUB_MIN_HEIGHT))
  };
  line_carry(&[text_size(title_size) * LINE_HEIGHT_TEXT, sub])
}

/// Whether the main window breaks the sub-line into more than one line.
fn wraps(sub: &SharedString, window: &Window) -> bool {
  let mut style = window.text_style();
  style.font_features = tabular_nums();
  let runs = [style.to_run(sub.len())];
  window
    .text_system()
    .shape_text(sub.clone(), text_px(SUB_SIZE), &runs, None, None)
    .is_ok_and(|lines| lines.iter().any(|line| line.width() > px(SUB_WIDTH)))
}

impl RenderOnce for Hero {
  fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
    let title_size = if self.compact { 17. } else { 21. };
    let wraps = self.sub.as_ref().is_some_and(|sub| wraps(sub, window));
    div()
      .w_full()
      .flex()
      .flex_col()
      .items_center()
      .pt(px(26.))
      .pb(px(18.) + exact(carry(title_size, self.sub.is_some())))
      .child(Orb::new(self.kind, self.compact))
      .child(
        div()
          .mt(px(18.))
          .text_size(text_px(title_size))
          .font_weight(W680)
          .text_color(TEXT_HEADING)
          .child(self.title),
      )
      .child(
        div()
          .mt(px(5.))
          .min_h(px(SUB_MIN_HEIGHT))
          // The column centres a single line; text_center would move it by a part of a pixel.
          .when(wraps, |this| this.text_center())
          .text_size(text_px(SUB_SIZE))
          .font_features(tabular_nums())
          .text_color(MUTED)
          .when_some(self.sub, |this, sub| this.child(sub)),
      )
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::theme::tokens::COMPACT;

  #[test]
  fn only_the_full_hero_with_a_sub_line_carries_a_pixel() {
    assert_eq!(carry(21., true), if COMPACT { 0.0 } else { 1.0 });
    assert_eq!(carry(21., false), 0.0);
    assert_eq!(carry(17., true), 0.0);
    assert_eq!(carry(17., false), 0.0);
  }
}
