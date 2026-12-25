//! What every menu shares: the keys (Q20, S12), the highlight arithmetic, the `.dd-menu` surface, and
//! the popup that hangs below its trigger, flips above it when the window has no room below and
//! clamps at the window edge (Q14, M13).

use gpui_kit::base::{Align, POPUP_PRIORITY, Placement, Positioner};
use gpui_kit::{
  Anchor, App, Bounds, DispatchPhase, Div, IntoElement, KeyBinding, ParentElement, Pixels, Point, ScrollEvent, Styled,
  Window, canvas, deferred, div,
};

use crate::theme::tokens::{DESIGN, Design, MENU_BG, WHITE_A05, hexa};
use crate::theme::{px, shadow};

gpui_kit::actions!(gp_menu, [Up, Down, First, Last, Confirm, Dismiss, Open]);

/// An open menu or list: arrows, Home, End, Enter, Escape, Tab.
pub const CONTEXT: &str = "GpMenu";
/// A menu without a search field, whose own focus takes Space as Enter.
pub const LIST_CONTEXT: &str = "GpMenuList";
/// The key context of a menu that holds the focus itself.
pub const LIST_KEYS: &str = "GpMenu GpMenuList";
/// A closed trigger: Up and Down open its menu.
pub const TRIGGER_CONTEXT: &str = "GpTrigger";
/// The search field inside a menu (gpui-base's input context under ours).
const SEARCH_CONTEXT: &str = "GpMenu > Input";

/// Distance between the menu and its trigger (`top = trigger.bottom + 6`).
pub const OFFSET: f32 = 6.0;
/// Distance kept from the window edge when a menu flips or clamps.
pub const WINDOW_MARGIN: f32 = 8.0;
/// On Linux the five ways to sign in fit without scrolling, as in the full design.
pub const MAX_HEIGHT: f32 = match DESIGN {
  Design::Linux => 276.0,
  Design::Windows => 260.0,
};
/// Below this a menu rather covers its trigger than shrinks further.
const MIN_HEIGHT: f32 = 130.0;
pub const RADIUS: f32 = 12.0;
pub const PADDING: f32 = 5.0;

pub fn init(cx: &mut App) {
  cx.bind_keys([
    KeyBinding::new("up", Up, Some(CONTEXT)),
    KeyBinding::new("down", Down, Some(CONTEXT)),
    KeyBinding::new("home", First, Some(CONTEXT)),
    KeyBinding::new("end", Last, Some(CONTEXT)),
    KeyBinding::new("pageup", First, Some(CONTEXT)),
    KeyBinding::new("pagedown", Last, Some(CONTEXT)),
    KeyBinding::new("enter", Confirm, Some(CONTEXT)),
    KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
    KeyBinding::new("tab", Dismiss, Some(CONTEXT)),
    KeyBinding::new("space", Confirm, Some(LIST_CONTEXT)),
    KeyBinding::new("up", Open, Some(TRIGGER_CONTEXT)),
    KeyBinding::new("down", Open, Some(TRIGGER_CONTEXT)),
    // A menu's search field keeps Home, End and the letters; these keys go to the menu. They match
    // at the field's own depth and follow gpui-base's input bindings, so they win over them.
    KeyBinding::new("up", Up, Some(SEARCH_CONTEXT)),
    KeyBinding::new("down", Down, Some(SEARCH_CONTEXT)),
    KeyBinding::new("pageup", First, Some(SEARCH_CONTEXT)),
    KeyBinding::new("pagedown", Last, Some(SEARCH_CONTEXT)),
    KeyBinding::new("enter", Confirm, Some(SEARCH_CONTEXT)),
    KeyBinding::new("escape", Dismiss, Some(SEARCH_CONTEXT)),
    KeyBinding::new("tab", Dismiss, Some(SEARCH_CONTEXT)),
  ]);
}

/// Moves a highlight through `len` rows: from none, Down takes the first row and Up the last; at an
/// end it stays (no wrap, as the platform lists do).
pub fn step(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
  if len == 0 {
    return None;
  }
  let last = len - 1;
  Some(match current {
    None if delta < 0 => last,
    None => 0,
    Some(i) => i.min(last).saturating_add_signed(delta).min(last),
  })
}

/// `.dd-menu` and `.pin-menu`: `#151b29`, 1 px white at .1, radius 12, padding 5, the menu shadows.
pub fn surface() -> Div {
  div()
    .flex()
    .flex_col()
    .bg(MENU_BG)
    .border_1()
    .border_color(hexa(0xffffff, 0.1))
    .rounded(px(RADIUS))
    .p(px(PADDING))
    .shadow(shadow::menu())
}

/// The hover fill of a menu row; a keyboard highlight uses it too.
pub const ROW_HOVER: gpui_kit::Rgba = WHITE_A05;

/// The height that a menu [`below`] `trigger` can have in a window of `height` without covering it: that of
/// the side with the most room.
pub fn room(trigger: Bounds<Pixels>, height: Pixels) -> Pixels {
  let most = trigger.top().max(height - trigger.bottom());
  (most - px(OFFSET) - px(WINDOW_MARGIN)).max(px(MIN_HEIGHT))
}

/// `content` below `trigger`, left-aligned, flipped above it when it does not fit below and clamped
/// into the window.
pub fn below(trigger: Bounds<Pixels>, content: impl IntoElement) -> impl IntoElement {
  deferred(
    Positioner::side(trigger)
      .placement(Placement::Bottom)
      .align(Align::Start)
      .offset(px(OFFSET))
      .margin(px(WINDOW_MARGIN))
      .occlude()
      .child(content),
  )
  .with_priority(POPUP_PRIORITY)
}

/// `content` with its top left corner at `position`, clamped into the window (context menus).
pub fn at(position: Point<Pixels>, content: impl IntoElement) -> impl IntoElement {
  deferred(
    Positioner::corner(Anchor::TopLeft, position)
      .margin(px(WINDOW_MARGIN))
      .occlude()
      .child(content),
  )
  .with_priority(POPUP_PRIORITY)
}

/// Fills its parent and calls `close` for a wheel scroll outside the parent's bounds. A scroll inside
/// the menu's own list keeps it open (S12).
pub fn close_on_outside_scroll(close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
  canvas(
    |_, _, _| {},
    move |bounds, _, window, _| {
      window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
          close(window, cx);
        }
      });
    },
  )
  .absolute()
  .top_0()
  .left_0()
  .size_full()
}

/// A row's keyboard highlight: the hover fill plus the focus ring.
pub fn highlight<E: Styled + ParentElement>(row: E, radius: f32, highlighted: bool) -> E {
  if highlighted {
    row.bg(ROW_HOVER).child(super::focus_ring(radius, 0.0))
  } else {
    row
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_highlight_starts_at_an_end_and_stops_at_the_other() {
    assert_eq!(step(None, 0, 1), None);
    assert_eq!(step(None, 3, 1), Some(0));
    assert_eq!(step(None, 3, -1), Some(2));
    assert_eq!(step(Some(0), 3, 1), Some(1));
    assert_eq!(step(Some(2), 3, 1), Some(2));
    assert_eq!(step(Some(0), 3, -1), Some(0));
    assert_eq!(step(Some(1), 3, isize::MAX), Some(2));
    assert_eq!(step(Some(2), 3, isize::MIN), Some(0));
    assert_eq!(step(Some(7), 3, -1), Some(1), "a stale highlight is clamped first");
  }
}
