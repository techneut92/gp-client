//! The 1.6.1 look as Rust (design 1.9): dark only, one token set.

pub mod fonts;
pub mod gradient;
pub mod motion;
pub mod orb;
pub mod shadow;
pub mod tokens;
pub mod usage;

use gpui_kit::{Styled, px, relative};

use tokens::{FONT_SIZE_BASE, LINE_HEIGHT_CONTROL, LINE_HEIGHT_TEXT, TEXT};

/// The body defaults every window root sets: the bundled family, 13 px, line height 1.45, `--text`.
/// `App::text_scale_factor` is ignored to protect the fixed layout.
pub fn text_root<E: Styled>(element: E) -> E {
  element
    .font_family(fonts::UI_FAMILY)
    .text_size(px(FONT_SIZE_BASE))
    .line_height(relative(LINE_HEIGHT_TEXT))
    .text_color(TEXT)
}

/// Buttons and inputs use CSS `normal`, about 1.21 for this font.
pub fn control_text<E: Styled>(element: E) -> E {
  element.line_height(relative(LINE_HEIGHT_CONTROL))
}
