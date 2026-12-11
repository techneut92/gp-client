//! The components of design 1.10, path D: everything hand-built on GPUI and gpui-base, in the 1.6.1
//! look of `theme`. Widgets take every visible text as an argument and hold no English default; the
//! input context menu and the language picker are the exceptions that own their catalog keys.
//!
//! Keyboard (Q20, S12): Up or Down opens a closed dropdown; in a menu Up, Down, Home, End, Page Up and
//! Page Down move the highlight, Enter picks (Space too without a search field) and Escape or Tab
//! closes. The tab rail and the gateway list select an entry with Up, Down, Home and End. Buttons,
//! rows and menu items show the field ring on keyboard focus (1.9).

pub mod button;
pub mod card;
pub mod challenge;
pub mod confirm;
pub mod details;
pub mod dropdown;
pub mod field;
pub mod file_chooser;
#[cfg(feature = "capture")]
pub mod gallery;
pub mod header;
pub mod hero;
pub mod icons;
pub mod language;
pub mod menu;
pub mod rail;
pub mod scroll;
pub mod switch;
pub mod toast;
pub mod tooltip;
pub mod wrap;

#[cfg(all(test, feature = "capture"))]
mod tests;

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, Div, ElementId, FocusHandle, InteractiveElement, ParentElement, Rgba, Styled, Window, div, px};

use crate::theme::shadow;
use crate::theme::tokens::{FOCUS_BORDER, RING_ACCENT};

/// A callback without an argument: a click, a pick, a submit.
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A `debug_selector` that the capture runner can also click when it stages a case (design 7.5):
/// tests find the element by it, and the capture build records where the element was laid out.
pub trait Mark: InteractiveElement + ParentElement + Sized {
  fn mark(self, name: impl Into<String>) -> Self {
    let name = name.into();
    #[cfg(feature = "capture")]
    let this = {
      use gpui_kit::base::ElementExt as _;
      let name = name.clone();
      self.on_prepaint(move |bounds, _, _| marks::record(name, bounds))
    };
    #[cfg(not(feature = "capture"))]
    let this = self;
    this.debug_selector(move || name)
  }
}

impl<E: InteractiveElement + ParentElement> Mark for E {}

/// The bounds of every marked element in the last frame drawn, for the capture runner.
#[cfg(feature = "capture")]
pub mod marks {
  use std::cell::RefCell;
  use std::collections::HashMap;

  use gpui_kit::{Bounds, Pixels};

  thread_local! {
    static MARKS: RefCell<HashMap<String, Bounds<Pixels>>> = RefCell::new(HashMap::new());
  }

  pub(super) fn record(name: String, bounds: Bounds<Pixels>) {
    MARKS.with_borrow_mut(|marks| marks.insert(name, bounds));
  }

  #[expect(dead_code, reason = "the capture runner reads the marks")]
  pub fn clear() {
    MARKS.with_borrow_mut(HashMap::clear);
  }

  #[expect(dead_code, reason = "the capture runner reads the marks")]
  pub fn get(name: &str) -> Option<Bounds<Pixels>> {
    MARKS.with_borrow(|marks| marks.get(name).copied())
  }
}

/// Binds the widgets' keys. Call once after `gpui_kit::init`, whose bindings these must follow.
pub fn init(cx: &mut App) {
  menu::init(cx);
  rail::init(cx);
}

/// `:focus-visible`: focused, and the last input was the keyboard.
pub fn keyboard_focused(focus: &FocusHandle, window: &Window) -> bool {
  focus.is_focused(window) && window.last_input_was_keyboard()
}

/// An overlay of the border box of a control with a `border` px border: absolute children are placed
/// against the padding box, inside the border.
fn border_box(border: f32) -> Div {
  div()
    .absolute()
    .top(px(-border))
    .left(px(-border))
    .right(px(-border))
    .bottom(px(-border))
}

fn ring_halo(radius: f32, color: Rgba) -> Div {
  shadow::focus_ring(radius, color).debug_selector(|| "focus-halo".into())
}

/// The 3 px halo alone, outside the border box of a control with corner `radius` and a `border` px
/// border (an input's focus, an open dropdown). The parent must be `relative()` and must not clip.
pub fn halo(radius: f32, color: Rgba, border: f32) -> Div {
  border_box(border).child(ring_halo(radius, color))
}

/// The one focus ring (1.9): the field's 1 px accent border over the control's own border and its
/// 3 px halo outside it, for a control with corner `radius` and a `border` px border. The parent must
/// be `relative()` and must not clip.
pub fn focus_ring(radius: f32, border: f32) -> Div {
  border_box(border)
    .child(
      div()
        .debug_selector(|| "focus-border".into())
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .rounded(px(radius))
        .border_1()
        .border_color(FOCUS_BORDER),
    )
    .child(ring_halo(radius, RING_ACCENT))
}

/// The focus handle a stateless control keeps between frames, keyed by its element id.
pub fn focus_handle(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
  let key = ElementId::NamedChild(Arc::new(id.clone()), "focus".into());
  window
    .use_keyed_state(key, cx, |_, cx| cx.focus_handle())
    .read(cx)
    .clone()
}
