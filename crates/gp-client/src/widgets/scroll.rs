//! Scroll areas with the 1.6.1 WebKit scrollbar (ui-main 3): a 9 px track that takes layout width
//! while the content overflows, and a 5 px thumb in white at .09 (.16 on hover).

use std::sync::Arc;

use gpui_kit::base::{ElementExt as _, Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, ScrollHandle,
  StatefulInteractiveElement, Styled, Window, div, point,
};

use super::Mark as _;
use crate::theme::tokens::{SCROLL_THUMB, SCROLL_THUMB_HOVER};
use crate::theme::{px, zoom};

pub const TRACK: f32 = 9.0;
pub const THUMB: f32 = 5.0;

/// A vertical scroll area. With [`ScrollArea::max_h`] it grows with its content up to that height;
/// without it, it fills its parent.
#[derive(IntoElement)]
pub struct ScrollArea {
  id: ElementId,
  handle: ScrollHandle,
  max_h: Option<Pixels>,
  gap: f32,
  still: Pixels,
  children: Vec<AnyElement>,
}

impl ScrollArea {
  pub fn new(id: impl Into<ElementId>, handle: &ScrollHandle) -> Self {
    Self {
      id: id.into(),
      handle: handle.clone(),
      max_h: None,
      gap: 0.0,
      still: Pixels::ZERO,
      children: Vec::new(),
    }
  }

  pub fn max_h(mut self, max_h: Pixels) -> Self {
    self.max_h = Some(max_h);
    self
  }

  /// How far below its top the content stays where it is when the interface gets another size. It is the top
  /// itself without this.
  pub fn still(mut self, still: Pixels) -> Self {
    self.still = still;
    self
  }

  /// The space between the children, which stay direct children so `scroll_to_item` finds them;
  /// they must not shrink (`flex_none`).
  pub fn gap(mut self, gap: f32) -> Self {
    self.gap = gap;
    self
  }
}

impl ParentElement for ScrollArea {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

/// Whether the content overflows its viewport, as of the last layout.
pub fn overflows(handle: &ScrollHandle) -> bool {
  handle.max_offset().y > px(0.)
}

impl RenderOnce for ScrollArea {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let key = ElementId::NamedChild(Arc::new(self.id.clone()), "gutter".into());
    let gutter = window.use_keyed_state(key, cx, |_, _| false);
    let shown = *gutter.read(cx);
    let key = ElementId::NamedChild(Arc::new(self.id.clone()), "zoom".into());
    let drawn = window.use_keyed_state(key, cx, |_, _| zoom());
    let grown = zoom() / *drawn.read(cx);
    if grown != 1.0 {
      let offset = self.handle.offset();
      let y = self.still - (self.still - offset.y) * grown;
      self.handle.set_offset(point(offset.x, y));
      drawn.write(cx, zoom());
    }
    let handle = self.handle.clone();
    let name = self.id.to_string();
    let bar_id = ElementId::NamedChild(Arc::new(self.id.clone()), "bar".into());
    let content = div()
      .id(self.id)
      .w_full()
      .when(self.gap > 0.0, |this| this.flex().flex_col().gap(px(self.gap)))
      .overflow_y_scroll()
      .track_scroll(&self.handle)
      .map(|this| match self.max_h {
        Some(max_h) => this.max_h(max_h),
        None => this.h_full(),
      })
      .when(shown, |this| this.pr(px(TRACK)))
      .children(self.children);
    div()
      .mark(name)
      .relative()
      .w_full()
      .when(self.max_h.is_none(), |this| this.h_full().min_h_0())
      .child(content)
      .child(
        Scrollbar::vertical(&self.handle)
          .id(bar_id)
          .mode(ScrollbarMode::Always)
          .styles(|s| {
            s.track(|t| t.width(px(TRACK)))
              .thumb(|t| {
                t.bg(SCROLL_THUMB)
                  .width(px(THUMB))
                  .inset(px((TRACK - THUMB) / 2.0))
                  .radius(px(THUMB / 2.0))
              })
              .thumb_hover(|t| t.bg(SCROLL_THUMB_HOVER).width(px(THUMB)))
              .thumb_active(|t| t.bg(SCROLL_THUMB_HOVER).width(px(THUMB)))
          }),
      )
      .on_prepaint(move |_, _, cx| {
        let now = overflows(&handle);
        if now != shown {
          gutter.update(cx, |gutter, cx| {
            *gutter = now;
            cx.notify();
          });
        }
      })
  }
}
