//! The look as Rust (design 1.9): dark only, one token set. The sizes that the code and its comments name
//! are those of 1.6.1, the full design. What is drawn has another size ([`px`], [`text_px`]).

pub mod fonts;
pub mod gradient;
pub mod motion;
pub mod orb;
pub mod shadow;
mod size;
pub mod tokens;
pub mod usage;

use gpui_kit::{Pixels, Styled, relative};

#[cfg(all(test, feature = "capture"))]
pub use size::drawn;
pub use size::{exact, interface_size, px, px_in, set_interface_size, text_px, text_size, zoom};
use tokens::{FONT_SIZE_BASE, LINE_HEIGHT_CONTROL, LINE_HEIGHT_TEXT, TEXT};

/// The body defaults every window root sets: the bundled family, the base size, line height 1.45, `--text`.
/// `App::text_scale_factor` is ignored to protect the fixed layout.
pub fn text_root<E: Styled>(element: E) -> E {
  element
    .font_family(fonts::UI_FAMILY)
    .text_size(text_px(FONT_SIZE_BASE))
    .line_height(relative(LINE_HEIGHT_TEXT))
    .text_color(TEXT)
}

/// Buttons and inputs use CSS `normal`, about 1.21 for this font.
pub fn control_text<E: Styled>(element: E) -> E {
  element.line_height(relative(LINE_HEIGHT_CONTROL))
}

/// The whole pixels by which a stack of line boxes ends lower in WebKit than in GPUI. WebKit keeps each
/// box fractional (21 px text at 1.45 is 30.45 px) and rounds where the next element lands; GPUI rounds
/// every line box. `lines` are the exact heights as drawn, top to bottom.
pub fn line_carry(lines: &[f32]) -> f32 {
  let exact: f32 = lines.iter().sum();
  exact.round() - lines.iter().map(|line| line.round()).sum::<f32>()
}

/// CSS `normal` at `size` as WebKit lays it out: the font's ascent and descent (1984 and 494 of 2048
/// units) each rounded to whole pixels, so 14.5 px text gets a 17 px line where 1.21 times 14.5 rounds
/// to 18.
pub fn control_line_height(size: f32) -> Pixels {
  exact(normal_line(text_size(size)))
}

fn normal_line(size: f32) -> f32 {
  (size * 1984.0 / 2048.0).round() + (size * 494.0 / 2048.0).round()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn control_lines_follow_webkit_normal() {
    let lines = [11., 12.5, 13., 14.5].map(normal_line);
    assert_eq!(lines, [14., 15., 16., 17.]);
  }

  #[test]
  fn fractional_line_boxes_carry_whole_pixels() {
    assert_eq!(line_carry(&[30.45, 18.125]), 1.0);
    assert_eq!(line_carry(&[30.45, 16.0]), 0.0);
    assert_eq!(line_carry(&[30.45, 20.15]), 1.0);
    assert_eq!(line_carry(&[24.2875, 15.95]), 0.0);
  }
}
