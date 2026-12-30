//! Every size in this crate is that of the full design, the one of 1.6.1. These functions turn it into
//! what is drawn, which is smaller. `gpui::px` itself stays out of the crate (`clippy.toml`).

use gpui_kit::Pixels;

/// A distance, icon or window size of the full design.
pub const fn px(size: f32) -> Pixels {
  exact(scaled(size))
}

/// The size of a text, for `text_size`.
pub const fn text_px(size: f32) -> Pixels {
  exact(text_size(size))
}

/// The number behind [`text_px`], for what is computed from the size of a text.
pub const fn text_size(size: f32) -> f32 {
  scaled_text(size)
}

/// The same in every design: a hairline, a border, a measured or computed length.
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
  fn an_exact_size_is_not_scaled() {
    assert_eq!(f32::from(exact(1.)), 1.);
    assert_eq!(f32::from(px(8.)), scaled(8.));
    assert_eq!(f32::from(text_px(13.)), scaled_text(13.));
  }
}
