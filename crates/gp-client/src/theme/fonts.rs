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
  #[cfg(windows)]
  return FILES.iter().map(|bytes| Cow::Owned(without_axes(bytes))).collect();
  #[cfg(not(windows))]
  FILES.iter().map(|bytes| Cow::Borrowed(*bytes)).collect()
}

/// `face` with its STAT table under a name that nothing reads. The table describes the axes of the
/// variable font that the face was made from, and DirectWrite names the family after them, so that it
/// finds no "Adwaita Sans".
#[cfg(windows)]
fn without_axes(face: &[u8]) -> Vec<u8> {
  let mut face = face.to_vec();
  let tables = usize::from(u16::from_be_bytes([face[4], face[5]]));
  // The directory stays in order: "STAU" comes right behind "STAT".
  if let Some(name) = face[12..]
    .as_chunks_mut::<16>()
    .0
    .iter_mut()
    .take(tables)
    .find(|entry| entry.starts_with(b"STAT"))
  {
    name[3] = b'U';
  }
  face
}
/// Registers the fonts; call before the first window opens.
pub fn register(cx: &App) {
  if let Err(e) = cx.text_system().add_fonts(sources()) {
    tracing::error!("the bundled fonts could not be registered: {e:#}");
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use std::sync::{Arc, LazyLock};

  use gpui_kit::{Font, FontWeight, PlatformTextSystem, RenderGlyphParams, font, point};

  use super::*;
  use crate::theme::exact;
  use crate::theme::tokens::WEIGHTS;

  /// The system's own text with the bundled fonts. A headless platform has it on Linux, not on Windows.
  /// All tests share one, since every platform leaves its threads behind.
  pub(crate) fn text_system() -> Arc<dyn PlatformTextSystem> {
    static SHARED: LazyLock<Arc<dyn PlatformTextSystem>> = LazyLock::new(|| {
      let text_system = gpui_kit::platform::current_platform(!cfg!(windows)).text_system();
      text_system.add_fonts(sources()).expect("the bundled fonts load");
      text_system
    });
    SHARED.clone()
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
      // Large enough that faces 10 apart do not round to the same pixels.
      font_size: exact(256.),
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

  pub(crate) fn covers(text_system: &dyn PlatformTextSystem, family: &str, ch: char) -> bool {
    let id = text_system.font_id(&font(family)).expect("the family resolves");
    // DirectWrite gives the first glyph for a character that a face lacks.
    text_system.glyph_for_char(id, ch).is_some_and(|glyph| glyph.0 != 0)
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
