//! Linear gradients (theme-i18n 2.8) and the exact radial body background (theme-i18n 3.1).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{Background, RenderImage, Rgba, linear_color_stop, linear_gradient};
use image::{Frame, RgbaImage};

use super::tokens::*;

/// GPUI interpolates without premultiplying, so a transparent end must be the other stop's colour at alpha 0.
fn lin(angle: f32, from: Rgba, to: Rgba) -> Background {
  linear_gradient(angle, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))
}

pub fn accent() -> Background {
  lin(135.0, ACCENT_GRAD_FROM, ACCENT_GRAD_TO)
}

pub fn accent_hover() -> Background {
  lin(135.0, ACCENT_GRAD_FROM_HOVER, ACCENT_GRAD_TO_HOVER)
}

/// `.chal-btn`.
pub fn amber() -> Background {
  lin(135.0, YELLOW, AMBER_DEEP)
}

pub fn amber_hover() -> Background {
  lin(135.0, YELLOW_HOVER, AMBER_DEEP_HOVER)
}

/// `.saved`, `.svc-copyall.done`.
pub fn green() -> Background {
  lin(135.0, GREEN, GREEN_DEEP)
}

pub fn header() -> Background {
  lin(180.0, WHITE_A025, hexa(0xffffff, 0.0))
}

pub fn footer() -> Background {
  lin(0.0, BLACK_A25, hexa(0x000000, 0.0))
}

pub fn kofi_card() -> Background {
  lin(135.0, KOFI_CARD_FROM, KOFI_CARD_TO)
}

pub fn revolut_card() -> Background {
  lin(135.0, REVOLUT_CARD_FROM, REVOLUT_CARD_TO)
}

pub fn eth_card() -> Background {
  lin(135.0, ETH_CARD_FROM, ETH_CARD_TO)
}

/// Two-stop stand-ins for the small radial badges (`tokens.rs`).
pub fn orb_disc() -> Background {
  lin(180.0, ORB_DISC_TOP, ORB_DISC_BOTTOM)
}

pub fn svc_badge() -> Background {
  lin(180.0, SVC_BADGE_TOP, SVC_BADGE_BOTTOM)
}

pub fn vault_badge() -> Background {
  lin(180.0, VAULT_BADGE_TOP, VAULT_BADGE_BOTTOM)
}

/// `radial-gradient(130% 90% at 50% -10%, #1b2236 0%, #0a0c12 60%)` at (x, y) of a w x h box.
pub fn body_at(x: f32, y: f32, w: f32, h: f32) -> Rgba {
  let (cx, cy, rx, ry) = (0.5 * w, -0.1 * h, 1.3 * w, 0.9 * h);
  let t = ((((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2)).sqrt() / 0.6).clamp(0.0, 1.0);
  let mix = |a: f32, b: f32| a + (b - a) * t;
  Rgba {
    r: mix(BG_GRAD_FROM.r, BG_GRAD_TO.r),
    g: mix(BG_GRAD_FROM.g, BG_GRAD_TO.g),
    b: mix(BG_GRAD_FROM.b, BG_GRAD_TO.b),
    a: 1.0,
  }
}

fn channel(v: f32) -> u8 {
  (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The body background in device pixels, BGRA as GPUI expects, sampled at pixel centres.
pub fn render_body(width: u32, height: u32) -> RenderImage {
  let (w, h) = (width as f32, height as f32);
  let mut image = RgbaImage::new(width, height);
  for (x, y, pixel) in image.enumerate_pixels_mut() {
    let c = body_at(x as f32 + 0.5, y as f32 + 0.5, w, h);
    pixel.0 = [channel(c.b), channel(c.g), channel(c.r), 255];
  }
  RenderImage::new([Frame::new(image)])
}

thread_local! {
  static BODIES: RefCell<HashMap<(u32, u32), Arc<RenderImage>>> = RefCell::default();
}

/// One image per device size; the three windows and any scale factor each render it once.
pub fn body_background(width: u32, height: u32) -> Arc<RenderImage> {
  BODIES.with_borrow_mut(|bodies| {
    let body = bodies.entry((width, height));
    body.or_insert_with(|| Arc::new(render_body(width, height))).clone()
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  fn rgb(c: Rgba) -> u32 {
    (u32::from(channel(c.r)) << 16) | (u32::from(channel(c.g)) << 8) | u32::from(channel(c.b))
  }

  #[test]
  fn body_matches_the_theme_i18n_values_for_every_window_size() {
    for (w, h) in [MAIN_SIZE, SETTINGS_SIZE, EDITOR_SIZE] {
      assert_eq!(rgb(body_at(w / 2.0, 0.0, w, h)), 0x181e2f, "top centre {w}x{h}");
      assert_eq!(rgb(body_at(0.0, 0.0, w, h)), 0x10131e, "top corner {w}x{h}");
      assert_eq!(rgb(body_at(w / 2.0, 0.44 * h, w, h)), 0x0a0c12, "44% line {w}x{h}");
      assert_ne!(rgb(body_at(w / 2.0, 0.40 * h, w, h)), 0x0a0c12, "above 44% {w}x{h}");
      assert_eq!(rgb(body_at(0.0, h, w, h)), 0x0a0c12, "bottom {w}x{h}");
    }
  }

  #[test]
  fn body_matches_the_1_6_1_screenshot_pixel() {
    assert_eq!(rgb(body_at(60.0, 60.0, 512.0, 874.0)), 0x111521);
  }

  #[test]
  fn rendered_body_is_bgra() {
    let image = render_body(46, 82);
    let bytes = image.as_bytes(0).expect("one frame");
    let top_centre = &bytes[(23 * 4)..(23 * 4 + 4)];
    let c = body_at(23.5, 0.5, 46.0, 82.0);
    assert_eq!(top_centre, [channel(c.b), channel(c.g), channel(c.r), 255]);
  }
}
