//! The connection details view (1.18): a Back link over a scrolling list of labelled sections of
//! key and value rows, in the frame of the connected card.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
  App, ElementId, IntoElement, ParentElement, RenderOnce, ScrollHandle, SharedString, Styled, Window, div,
};

use super::button::{Button, Kind};
use super::card::{self, DetailCard, DetailRow};
use super::scroll::ScrollArea;
use super::{Handler, Mark as _};
use crate::theme::px;

/// One section: an upper-case label over its rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
  pub title: SharedString,
  pub rows: Vec<DetailRow>,
}

impl Section {
  pub fn new(title: impl Into<SharedString>, rows: Vec<DetailRow>) -> Self {
    Self {
      title: title.into(),
      rows,
    }
  }
}

#[derive(IntoElement)]
pub struct DetailsView {
  id: ElementId,
  back: SharedString,
  on_back: Handler,
  sections: Vec<Section>,
}

impl DetailsView {
  pub fn new(
    id: impl Into<ElementId>,
    back: impl Into<SharedString>,
    sections: Vec<Section>,
    on_back: impl Fn(&mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      id: id.into(),
      back: back.into(),
      on_back: Rc::new(on_back),
      sections,
    }
  }
}

impl RenderOnce for DetailsView {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let scroll = window
      .use_keyed_state(
        ElementId::NamedChild(Arc::new(self.id.clone()), "scroll".into()),
        cx,
        |_, _| ScrollHandle::new(),
      )
      .read(cx)
      .clone();
    let on_back = self.on_back;
    let back = Button::new(
      ElementId::NamedChild(Arc::new(self.id.clone()), "back".into()),
      Kind::Link,
    )
    .label(self.back)
    .on_click(move |window, cx| on_back(window, cx));
    let sections = self.sections.into_iter().map(|section| {
      div()
        .mb(px(14.))
        .child(card::label(section.title))
        .child(DetailCard::new(section.rows))
    });
    div()
      .size_full()
      .flex()
      .flex_col()
      .child(div().flex_none().flex().justify_start().mb(px(8.)).child(back))
      .child(
        div()
          .mark(format!("{}-list", self.id))
          .flex_1()
          .min_h_0()
          .child(ScrollArea::new(ElementId::NamedChild(Arc::new(self.id), "list".into()), &scroll).children(sections)),
      )
  }
}
