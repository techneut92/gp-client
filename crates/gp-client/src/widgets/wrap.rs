//! Where a text may wrap. GPUI wraps at ICU's UAX #14 break opportunities, which never fall after a
//! no-break space or next to a word joiner, and inside a word only when the word is wider than the line.

const NO_BREAK_SPACE: char = '\u{a0}';
/// Draws nothing and has no width.
const WORD_JOINER: char = '\u{2060}';

/// `mark` with two spaces on each side, to join texts: a line can break before it, never after it.
pub fn separator(mark: &str) -> String {
  format!("  {mark}{NO_BREAK_SPACE}{NO_BREAK_SPACE}")
}

/// `text` with every word that holds a URL kept on one line.
pub fn keep_urls_whole(text: &str) -> String {
  let mut kept = String::with_capacity(text.len());
  for word in text.split_inclusive(char::is_whitespace) {
    if !word.contains("://") {
      kept.push_str(word);
      continue;
    }
    for (ix, c) in word.char_indices() {
      if ix > 0 && !c.is_whitespace() {
        kept.push(WORD_JOINER);
      }
      kept.push(c);
    }
  }
  kept
}

#[cfg(test)]
pub(crate) mod tests {
  use std::ops::Range;
  use std::sync::{Arc, LazyLock};

  use gpui_kit::{SharedString, TextRun, TextSystem, WindowTextSystem, font, px};

  use super::*;
  use crate::i18n::{self, Locale, with_locale};
  use crate::theme::fonts::{self, UI_FAMILY};

  static SYSTEM: LazyLock<Arc<TextSystem>> = LazyLock::new(|| {
    let system = TextSystem::new(gpui_kit::platform::current_platform(true).text_system());
    system.add_fonts(fonts::sources()).expect("the bundled fonts load");
    Arc::new(system)
  });

  /// Asserts that GPUI, shaping `text` in the UI face at `size` as it does to draw it, keeps `unit`
  /// on one line at every width from that of `text[unit]` to that of `text`.
  pub(crate) fn assert_kept_whole(text: &str, unit: Range<usize>, size: f32) {
    let system = WindowTextSystem::new(SYSTEM.clone());
    let shape = |text: &str, width: Option<f32>| {
      let run = TextRun {
        len: text.len(),
        font: font(UI_FAMILY),
        ..TextRun::default()
      };
      let mut lines = system
        .shape_text(
          SharedString::from(text.to_owned()),
          px(size),
          &[run],
          width.map(px),
          None,
        )
        .expect("the text shapes");
      assert_eq!(lines.len(), 1, "{text:?} holds no line break");
      lines.remove(0)
    };
    let width = |text: &str| f32::from(shape(text, None).unwrapped_layout.width).ceil() as u32;
    for at in width(&text[unit.clone()])..=width(text) {
      let line = shape(text, Some(at as f32));
      let breaks: Vec<usize> = line
        .wrap_boundaries
        .iter()
        .map(|boundary| line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index)
        .collect();
      assert!(
        breaks.iter().all(|ix| *ix <= unit.start || *ix >= unit.end),
        "{text:?} at {at} px breaks at {breaks:?}, inside {unit:?}"
      );
    }
  }

  #[test]
  fn the_helpers_add_only_what_keeps_the_text_together() {
    assert_eq!(separator("\u{b7}"), "  \u{b7}\u{a0}\u{a0}");
    assert_eq!(
      keep_urls_whole("see (a://b) now"),
      "see (\u{2060}a\u{2060}:\u{2060}/\u{2060}/\u{2060}b\u{2060}) now"
    );
    assert_eq!(keep_urls_whole("no link: a/b"), "no link: a/b");
  }

  #[test]
  fn the_chrome_flags_url_never_wraps() {
    for locale in Locale::ALL {
      let text = with_locale(locale, || keep_urls_whole(i18n::manager_dns_chrome_warn()));
      let url = text
        .split(' ')
        .find(|word| word.replace(WORD_JOINER, "").contains("://"))
        .expect("the warning holds a URL");
      let start = text.find(url).expect("the URL is in the text");
      assert_kept_whole(&text, start..start + url.len(), 11.5);
    }
  }
}
