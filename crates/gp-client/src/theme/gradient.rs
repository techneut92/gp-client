//! Linear gradients (theme-i18n 2.8) and the exact radial body background (theme-i18n 3.1).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gp_client_core::config::InterfaceSize;
use gpui_kit::{App, Background, RenderImage, Rgba, Window, linear_color_stop, linear_gradient};
use image::{Frame, RgbaImage};

use super::interface_size;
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

/// The body background in device pixels, BGRA as GPUI expects, sampled at pixel centres. It is the same on both
/// sides, and one colour from 44 % of the height down.
pub fn render_body(width: u32, height: u32) -> RenderImage {
  let (w, h) = (width as f32, height as f32);
  let at = |x: u32, y: u32| {
    let c = body_at(x as f32 + 0.5, y as f32 + 0.5, w, h);
    image::Rgba([channel(c.b), channel(c.g), channel(c.r), 255])
  };
  let mut image = RgbaImage::from_pixel(width, height, at(0, height - 1));
  for y in 0..((0.44 * h).ceil() as u32 + 1).min(height) {
    for x in 0..width.div_ceil(2) {
      let pixel = at(x, y);
      image.put_pixel(x, y, pixel);
      image.put_pixel(width - 1 - x, y, pixel);
    }
  }
  RenderImage::new([Frame::new(image)])
}

/// By their width and height in device pixels.
type Bodies = HashMap<(u32, u32), Arc<RenderImage>>;

thread_local! {
  /// Of one size of the interface, since a large window takes megabytes.
  static BODIES: RefCell<(InterfaceSize, Bodies)> =
    RefCell::new((InterfaceSize::USUAL, Bodies::new()));
}

/// One image per device size; the three windows and any scale factor each render it once.
pub fn body_background(width: u32, height: u32, window: &mut Window, cx: &mut App) -> Arc<RenderImage> {
  let drawn = interface_size();
  if BODIES.with_borrow(|(size, _)| *size != drawn) {
    let (_, old) = BODIES.replace((drawn, Bodies::new()));
    for image in old.into_values() {
      cx.drop_image(image, Some(window));
    }
  }
  BODIES.with_borrow_mut(|(_, bodies)| {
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
  fn rendered_body_is_the_gradient_in_bgra() {
    for (width, height) in [(46, 82), (325, 577), (1, 1)] {
      let image = render_body(width, height);
      let (pixels, _) = image.as_bytes(0).expect("one frame").as_chunks::<4>();
      assert_eq!(pixels.len(), (width * height) as usize);
      for (i, pixel) in pixels.iter().enumerate() {
        let (x, y) = (i as u32 % width, i as u32 / width);
        let c = body_at(x as f32 + 0.5, y as f32 + 0.5, width as f32, height as f32);
        let bgra = [channel(c.b), channel(c.g), channel(c.r), 255];
        assert_eq!(*pixel, bgra, "{x}, {y} of {width}x{height}");
      }
    }
  }
}
