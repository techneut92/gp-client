//! Every size in this crate is that of the full design, the one of 1.6.1. These functions turn it into
//! what is drawn: smaller, times the size of the interface that the user chose. `gpui::px` itself stays
//! out of the crate (`clippy.toml`).

use std::cell::Cell;

use gp_client_core::config::InterfaceSize;
use gpui_kit::Pixels;

thread_local! {
  /// All windows draw on one thread, and in one size.
  static DRAWN: Cell<InterfaceSize> = const { Cell::new(InterfaceSize::USUAL) };
}

/// The size of the interface that the windows draw in. It is smaller than the one that the user chose while a
/// screen has no room for that (`windows::fit`).
pub fn interface_size() -> InterfaceSize {
  DRAWN.get()
}

/// Only `windows` calls it, which gives the windows their new size too.
pub fn set_interface_size(size: InterfaceSize) {
  DRAWN.set(size);
}

/// A distance, icon or window size of the full design.
pub fn px(size: f32) -> Pixels {
  px_in(size, interface_size())
}

/// How many times as large as usual the interface is drawn.
pub fn zoom() -> f32 {
  share(interface_size())
}

/// What [`px`] gives when the interface has the size `drawn`.
pub fn px_in(size: f32, drawn: InterfaceSize) -> Pixels {
  exact(scaled(size) * share(drawn))
}

/// The size of a text, for `text_size`.
pub fn text_px(size: f32) -> Pixels {
  exact(text_size(size))
}

/// The number behind [`text_px`], for what is computed from the size of a text.
pub fn text_size(size: f32) -> f32 {
  scaled_text(size) * zoom()
}

/// The same in every size: a hairline, a border, a measured or computed length.
#[allow(clippy::disallowed_methods, reason = "the one place that makes pixels")]
pub const fn exact(size: f32) -> Pixels {
  gpui_kit::px(size)
}

/// [`px`] as the test screen draws it, which has two pixels to a length of 1: in whole pixels, without a half.
#[cfg(all(test, feature = "capture"))]
pub fn drawn(size: f32) -> Pixels {
  let pixels = f32::from(px(size)) * 2.;
  exact((pixels - 0.5).ceil() / 2.)
}

fn share(drawn: InterfaceSize) -> f32 {
  f32::from(drawn.percent()) / 100.0
}

const fn scaled(size: f32) -> f32 {
  size * 0.875
}

/// A small text shrinks less than what is around it, so that it stays readable.
const fn scaled_text(size: f32) -> f32 {
  f32::midpoint(size, (size * 0.5 + 4.75).max(size * 0.75 + 1.0))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// Every size of a text in the crate lies between these, in halves of a pixel.
  const TEXTS: std::ops::RangeInclusive<u8> = 19..=60;

  #[test]
  fn a_length_and_a_text_have_their_share_of_the_full_design() {
    let distances = [0., 1., 13., 464., -8.].map(scaled);
    assert_eq!(distances, [0., 0.875, 11.375, 406., -7.]);
    let texts = [11., 12.5, 13., 14.5, 15., 17., 21.].map(scaled_text);
    assert_eq!(texts, [10.625, 11.75, 12.125, 13.25, 13.625, 15.375, 18.875]);
  }

  #[test]
  fn a_text_is_smaller_than_the_full_one_and_never_below_its_share() {
    let sizes: Vec<f32> = TEXTS.map(|half| f32::from(half) / 2.).collect();
    for pair in sizes.windows(2) {
      assert!(scaled_text(pair[0]) < scaled_text(pair[1]), "{pair:?}");
    }
    for size in &sizes {
      let text = scaled_text(*size);
      assert!(text <= *size && text > scaled(*size), "{size}: {text}");
    }
  }

  #[test]
  fn everything_but_an_exact_size_grows_with_the_interface() {
    let drawn = |step| {
      set_interface_size(step);
      [px(16.), px(-8.), text_px(13.), text_px(21.), exact(1.)].map(f32::from)
    };
    assert_eq!(drawn(InterfaceSize::USUAL), [14., -7., 12.125, 18.875, 1.]);
    let [smallest, .., largest] = InterfaceSize::STEPS;
    assert_eq!(drawn(largest), [28., -14., 24.25, 37.75, 1.]);
    let small = drawn(smallest);
    assert_eq!((small[0].round(), small[4]), (11., 1.));
    assert_eq!(f32::from(px_in(16., largest)), 28.);
    for step in InterfaceSize::STEPS {
      let [length, _, text, ..] = drawn(step);
      let percent = f32::from(step.percent());
      assert!((length - 14. * percent / 100.).abs() < 0.001, "{step:?}: {length}");
      assert!((text - 12.125 * percent / 100.).abs() < 0.001, "{step:?}: {text}");
    }
    set_interface_size(InterfaceSize::USUAL);
  }
}
