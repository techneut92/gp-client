//! The window header (ui-main 4): 52 px, the brand on the left, the status pill and the window
//! buttons on the right. Pressing its background moves the window.

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, MouseButton,
  ParentElement, RenderOnce, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
};

use super::icons::{self, Art, Icon};
use super::{Handler, Mark as _, focus_handle, focus_ring, keyboard_focused, tooltip};
use crate::theme::tokens::*;
use crate::theme::{gradient, motion, px, shadow, text_px};

pub const HEIGHT: f32 = 52.0;

/// The header bar. Its children sit on the right.
#[derive(IntoElement)]
pub struct Header {
  left: Option<AnyElement>,
  right: Vec<AnyElement>,
}

impl Header {
  pub fn new() -> Self {
    Self {
      left: None,
      right: Vec::new(),
    }
  }

  pub fn left(mut self, left: impl IntoElement) -> Self {
    self.left = Some(left.into_any_element());
    self
  }
}

impl Default for Header {
  fn default() -> Self {
    Self::new()
  }
}

impl ParentElement for Header {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.right.extend(elements);
  }
}

impl RenderOnce for Header {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    div()
      .id("header")
      .flex_none()
      .w_full()
      .h(px(HEIGHT))
      .flex()
      .items_center()
      .justify_between()
      .pl(px(18.))
      .pr(px(8.))
      .bg(gradient::header())
      .border_b_1()
      .border_color(LINE)
      .on_mouse_down(MouseButton::Left, |_, window, _| start_move(window))
      // There the system moves the window by the part that says it is the title bar.
      .when(cfg!(windows), |bar| bar.window_control_area(WindowControlArea::Drag))
      .children(self.left)
      .child(div().min_w_0().flex().items_center().gap(px(10.)).children(self.right))
  }
}

/// Starts moving the window. The test platform cannot move a window, so tests count the presses.
fn start_move(window: &Window) {
  #[cfg(test)]
  {
    let _ = window;
    MOVES.with(|moves| moves.set(moves.get() + 1));
  }
  #[cfg(not(test))]
  window.start_window_move();
}

#[cfg(test)]
thread_local! {
  static MOVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often a press on this thread started a window move.
#[cfg(test)]
pub(super) fn moves() -> usize {
  MOVES.with(std::cell::Cell::get)
}

/// `.brand`: the shield mark and "GP Client", the second word in the soft accent. The margin keeps it clear
/// of a state that fills the rest of the header.
pub fn brand(first: impl Into<SharedString>, second: impl Into<SharedString>) -> Div {
  div()
    .flex_none()
    .mr(px(10.))
    .flex()
    .items_center()
    .gap(px(10.))
    .child(
      div()
        .size(px(26.))
        .rounded(px(8.))
        .bg(gradient::accent())
        .shadow(shadow::brand_mark())
        .flex()
        .items_center()
        .justify_center()
        .child(icons::icon(Icon::Shield, 15., 2.0, WHITE)),
    )
    .child(
      div()
        .flex()
        .gap(px(4.))
        .text_size(text_px(14.5))
        .font_weight(W650)
        .text_color(TEXT)
        .child(first.into())
        .child(div().text_color(ACCENT_SOFT).child(second.into())),
    )
}

/// `.pill`: the connection state in words with its coloured dot, which pulses while `live`. Words that
/// are too long for the header are cut, so that the window buttons stay in it.
#[derive(IntoElement)]
pub struct StatusPill {
  text: SharedString,
  color: Rgba,
  live: bool,
}

impl StatusPill {
  pub fn new(text: impl Into<SharedString>, color: Rgba, live: bool) -> Self {
    Self {
      text: text.into(),
      color,
      live,
    }
  }
}

/// The dot of the pill, in pixels, and how far its pulse grows beyond it.
const DOT: f32 = 8.;
const PULSE: f32 = 5.;

/// `dotPulse` at phase `t`: a disc behind the dot that grows while it fades, gone after 70 %. It is an
/// element, since the shadow of an element keeps the corner radius of that element: grown by its spread,
/// the shadow of a dot is a square with round corners.
fn dot_pulse(disc: Div, color: Rgba, t: f32) -> Div {
  let Some((p, alpha)) = motion::pulse(t, motion::ease()) else {
    return disc;
  };
  let grown = px(-PULSE * p);
  disc
    .top(grown)
    .left(grown)
    .right(grown)
    .bottom(grown)
    .rounded(px(DOT / 2. + PULSE * p))
    .bg(Rgba {
      a: color.a * alpha,
      ..color
    })
}

impl RenderOnce for StatusPill {
  fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
    let color = self.color;
    let pulse = (self.live && motion::looping(cx)).then(|| {
      div()
        .absolute()
        .with_animation("pill-dot", Animation::new(motion::T_PULSE).repeat(), move |disc, t| {
          dot_pulse(disc, color, t)
        })
    });
    let dot = div()
      .relative()
      .flex_none()
      .size(px(DOT))
      .children(pulse)
      .child(div().size_full().rounded_full().bg(color));
    div()
      .min_w_0()
      .flex()
      .items_center()
      .gap(px(8.))
      .pl(px(10.))
      .pr(px(11.))
      .py(px(5.))
      .rounded_full()
      .border_1()
      .border_color(LINE)
      .bg(BLACK_A28)
      .whitespace_nowrap()
      .text_size(text_px(11.5))
      .text_color(TEXT_PILL)
      .child(dot)
      .child(
        div()
          .debug_selector(|| "status-text".into())
          .min_w_0()
          .truncate()
          .child(self.text),
      )
  }
}

/// The hover colours of a `.wbtn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
  Plain,
  Close,
  Kofi,
}

/// `.wbtn`: 30x30, one glyph, a tooltip; the gear can carry the update badge.
#[derive(IntoElement)]
pub struct WindowButton {
  id: ElementId,
  icon: Icon,
  size: f32,
  stroke: f32,
  kind: WindowKind,
  tooltip: SharedString,
  badge: bool,
  on_click: Option<Handler>,
}

impl WindowButton {
  pub fn new(id: impl Into<ElementId>, icon: Icon, size: f32, stroke: f32, tooltip: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      icon,
      size,
      stroke,
      kind: WindowKind::Plain,
      tooltip: tooltip.into(),
      badge: false,
      on_click: None,
    }
  }

  pub fn kind(mut self, kind: WindowKind) -> Self {
    self.kind = kind;
    self
  }

  /// The update badge at the top right (`.wbtn.has-update`).
  pub fn badge(mut self, badge: bool) -> Self {
    self.badge = badge;
    self
  }

  pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_click = Some(std::rc::Rc::new(handler));
    self
  }
}

impl RenderOnce for WindowButton {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let focus = focus_handle(&self.id, window, cx);
    let ring = keyboard_focused(&focus, window);
    let (hover_bg, hover_text) = match self.kind {
      WindowKind::Plain => (WHITE_A08, TEXT_SOFT),
      WindowKind::Close => (CLOSE, WHITE),
      WindowKind::Kofi => (KOFI_A16, KOFI),
    };
    let group: SharedString = format!("wbtn-{}", self.id).into();
    let selector = format!("button-{}", self.id);
    let badge = self.badge.then(|| {
      div()
        .absolute()
        .top(px(-3.))
        .right(px(-3.))
        .size(px(14.))
        .child(icons::art(Art::UpdateBadge, window).size_full())
    });
    let (icon, size, stroke) = (self.icon, self.size, self.stroke);
    BaseButton::new(self.id)
      .track_focus(&focus)
      .accessibility_label(self.tooltip.clone())
      .mark(selector)
      .group(group.clone())
      .relative()
      .flex_none()
      .size(px(30.))
      .rounded(px(8.))
      .cursor_pointer()
      .hover(move |s| s.bg(hover_bg))
      .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
      .tooltip(tooltip::build(self.tooltip))
      .when_some(self.on_click, |this, on_click| {
        this.on_click(move |_, window, cx| on_click(window, cx))
      })
      .child(icons::icon(icon, size, stroke, MUTED).group_hover(group, move |s| s.text_color(hover_text)))
      .children(badge)
      .when(ring, |this| this.child(focus_ring(8.0, 0.0)))
  }
}
