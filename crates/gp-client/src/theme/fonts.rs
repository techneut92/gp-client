//! The bundled fonts (design 1.11): Adwaita Sans at every UI weight and Adwaita Mono, both OFL.
//!
//! Verdict: GPUI 0.3.15 does not honour the variable `wght` axis. It loads a face once at the default
//! instance (`cosmic_text_system.rs` `get_font(id, Weight::NORMAL)`), resolves every weight of a
//! one-face family to that face, and rasterizes without variation coordinates. Measured headless on
//! the variable Adwaita Sans 51.0: weights 400, 550 and 680 gave one font id and an identical 'H'
//! raster. `scripts/fonts.sh` therefore commits static instances; the test below proves each weight
//! renders heavier than the last.

use std::borrow::Cow;

use gpui_kit::App;

pub const UI_FAMILY: &str = "Adwaita Sans";
pub const MONO_FAMILY: &str = "Adwaita Mono";
/// The face for the symbols Adwaita Sans lacks: the certificate rescan button's `⟳` (U+27F3), which
/// 1.6.1 drew from a fontconfig fallback.
pub const SYMBOL_FAMILY: &str = MONO_FAMILY;
/// Visible 1.6.1 symbols that only [`SYMBOL_FAMILY`] covers.
pub const SYMBOLS: &str = "⟳";

macro_rules! font {
  ($file:literal) => {
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/", $file)).as_slice()
  };
}

pub const FILES: [&[u8]; 11] = [
  font!("AdwaitaSans-400.ttf"),
  font!("AdwaitaSans-500.ttf"),
  font!("AdwaitaSans-550.ttf"),
  font!("AdwaitaSans-560.ttf"),
  font!("AdwaitaSans-600.ttf"),
  font!("AdwaitaSans-620.ttf"),
  font!("AdwaitaSans-640.ttf"),
  font!("AdwaitaSans-650.ttf"),
  font!("AdwaitaSans-680.ttf"),
  font!("AdwaitaSans-700.ttf"),
  font!("AdwaitaMono-Regular.ttf"),
];

pub fn sources() -> Vec<Cow<'static, [u8]>> {
  FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect()
}

/// Registers the fonts; call before the first window opens.
pub fn register(cx: &App) {
  if let Err(e) = cx.text_system().add_fonts(sources()) {
    tracing::error!("the bundled fonts could not be registered: {e:#}");
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use gpui_kit::{Font, FontWeight, PlatformTextSystem, RenderGlyphParams, font, point, px};

  use super::*;
  use crate::theme::tokens::WEIGHTS;

  fn text_system() -> Arc<dyn PlatformTextSystem> {
    let text_system = gpui_kit::platform::current_platform(true).text_system();
    text_system.add_fonts(sources()).expect("the bundled fonts load");
    text_system
  }

  fn face(family: &str, weight: FontWeight) -> Font {
    Font { weight, ..font(family) }
  }

  /// Total coverage of one rasterized glyph: heavier faces cover more pixels.
  fn ink(text_system: &dyn PlatformTextSystem, family: &str, weight: FontWeight, ch: char) -> u64 {
    let font_id = text_system.font_id(&face(family, weight)).expect("the family resolves");
    let glyph_id = text_system.glyph_for_char(font_id, ch).expect("the glyph exists");
    let params = RenderGlyphParams {
      font_id,
      glyph_id,
      font_size: px(32.),
      subpixel_variant: point(0, 0),
      scale_factor: 1.0,
      is_emoji: false,
      subpixel_rendering: false,
      dilation: 0,
    };
    let bounds = text_system.glyph_raster_bounds(&params).expect("raster bounds");
    let (_, bytes) = text_system.rasterize_glyph(&params, bounds).expect("rasterized");
    bytes.iter().map(|b| u64::from(*b)).sum()
  }

  #[test]
  fn every_ui_weight_renders_heavier_than_the_last() {
    let text_system = text_system();
    let inks: Vec<u64> = WEIGHTS.iter().map(|w| ink(&*text_system, UI_FAMILY, *w, 'H')).collect();
    assert!(inks.windows(2).all(|w| w[0] < w[1]), "{inks:?}");
  }

  fn covers(text_system: &dyn PlatformTextSystem, family: &str, ch: char) -> bool {
    let id = text_system.font_id(&font(family)).expect("the family resolves");
    text_system.glyph_for_char(id, ch).is_some()
  }

  #[test]
  fn the_faces_cover_the_catalog_and_code_characters() {
    let text_system = text_system();
    for family in [UI_FAMILY, MONO_FAMILY] {
      for ch in "ûêúâôÛÂ—…·→↗©’ïëé×•".chars() {
        assert!(covers(&*text_system, family, ch), "{family} lacks {ch}");
      }
    }
  }

  #[test]
  fn the_symbol_face_covers_what_the_ui_face_lacks() {
    let text_system = text_system();
    for ch in SYMBOLS.chars() {
      assert!(covers(&*text_system, SYMBOL_FAMILY, ch), "{SYMBOL_FAMILY} lacks {ch}");
      assert!(
        !covers(&*text_system, UI_FAMILY, ch),
        "{UI_FAMILY} has {ch}: draw it with UI_FAMILY"
      );
    }
  }
}
