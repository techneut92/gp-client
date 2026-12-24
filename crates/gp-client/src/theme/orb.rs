//! The status orb of the main hero (theme-i18n 3.2, 3.3): glow, ring, the spinning conic ring while
//! connecting, and the disc with its shield glyph.

use std::fmt::Write as _;
use std::sync::LazyLock;

use gpui_kit::{
  Animation, AnimationExt, App, BoxShadow, IntoElement, ParentElement, RenderOnce, Rgba, Styled, Transformation,
  Window, div, percentage, point, svg,
};

use super::tokens::{LINE, state_color};
use super::{gradient, motion, px, shadow};

pub const CONIC_PATH: &str = "gp/orb-conic.svg";
pub const GLYPH_OK_PATH: &str = "gp/orb-shield-check.svg";
pub const GLYPH_ALERT_PATH: &str = "gp/orb-shield-alert.svg";

const SIZE: f32 = 148.0;
const GLOW: f32 = 138.0;
const DISC: f32 = 106.0;
const GLYPH: f32 = 40.0;
const SMALL: f32 = 0.6;
/// The conic ring turns in a square with room around it, and what is outside `CLIP` is cut off. The
/// renderer reads a little past the edge of a turned image, which showed as loose dots beside the ring.
const CLIP: f32 = SIZE + 4.0;
const SQUARE: f32 = 216.0;
const _: () = assert!(
  SQUARE >= CLIP * std::f32::consts::SQRT_2,
  "the corners of the clip show the edge of the turned square"
);
const WEDGES: usize = 180;

/// 180 wedges of the annulus r 52 to 74 whose opacity rises clockwise from 12 o'clock: an alpha mask
/// of `conic-gradient(from 0deg, transparent, c)` that `svg()` tints with the state colour.
fn conic_svg() -> String {
  let (c, inner, outer) = (SQUARE / 2.0, 52.0_f32, 74.0_f32);
  let overlap = 0.5_f32.to_radians();
  let at = |r: f32, a: f32| (c + r * a.sin(), c - r * a.cos());
  let mut out = format!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SQUARE}" height="{SQUARE}" viewBox="0 0 {SQUARE} {SQUARE}">"#
  );
  for i in 0..WEDGES {
    let a0 = std::f32::consts::TAU * i as f32 / WEDGES as f32;
    let a1 = std::f32::consts::TAU * (i + 1) as f32 / WEDGES as f32 + overlap;
    let (p0, p1, p2, p3) = (at(outer, a0), at(outer, a1), at(inner, a1), at(inner, a0));
    let opacity = (i as f32 + 0.5) / WEDGES as f32;
    write!(
      out,
      r##"<path fill="#000" fill-opacity="{opacity:.4}" d="M{:.3} {:.3}A{outer} {outer} 0 0 1 {:.3} {:.3}L{:.3} {:.3}A{inner} {inner} 0 0 0 {:.3} {:.3}Z"/>"##,
      p0.0, p0.1, p1.0, p1.1, p2.0, p2.1, p3.0, p3.1
    )
    .expect("writing to a String");
  }
  out.push_str("</svg>");
  out
}

fn glyph_svg(inner: &str) -> String {
  format!(
    r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l7 3v5c0 4.4-3 7.4-7 9-4-1.6-7-4.6-7-9V6l7-3z"/><path d="{inner}"/></svg>"##
  )
}

static CONIC: LazyLock<Vec<u8>> = LazyLock::new(|| conic_svg().into_bytes());
static GLYPH_OK: LazyLock<Vec<u8>> = LazyLock::new(|| glyph_svg("M9 12l2 2 4-4").into_bytes());
static GLYPH_ALERT: LazyLock<Vec<u8>> = LazyLock::new(|| glyph_svg("M12 8v4M12 15.5h.01").into_bytes());

/// The orb's SVGs, served by the app's asset source.
pub fn asset(path: &str) -> Option<&'static [u8]> {
  match path {
    CONIC_PATH => Some(CONIC.as_slice()),
    GLYPH_OK_PATH => Some(GLYPH_OK.as_slice()),
    GLYPH_ALERT_PATH => Some(GLYPH_ALERT.as_slice()),
    _ => None,
  }
}

const fn alpha(c: Rgba, a: f32) -> Rgba {
  Rgba { a, ..c }
}

/// The orb for a `ConnSnapshot::kind()`. `compact` is `.hero.compact`: the orb at 0.6 in a 148x106 box.
#[derive(IntoElement)]
pub struct Orb {
  kind: u8,
  compact: bool,
}

impl Orb {
  pub fn new(kind: u8, compact: bool) -> Self {
    Self { kind, compact }
  }
}

impl RenderOnce for Orb {
  fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
    let s = if self.compact { SMALL } else { 1.0 };
    let c = state_color(self.kind);
    let connecting = matches!(self.kind, 1 | 4);
    let connected = self.kind == 2;
    let looping = motion::looping(cx);

    let glow = div()
      .absolute()
      .top(px((SIZE - GLOW) / 2.0 * s))
      .left(px((SIZE - GLOW) / 2.0 * s))
      .size(px(GLOW * s))
      .rounded_full()
      .shadow(vec![BoxShadow {
        color: c.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(24. * s),
        spread_radius: px(3. * s),
        inset: false,
      }]);
    let glow = match (connecting, connected, looping) {
      (true, _, true) => glow
        .with_animation(
          "orb-glow",
          Animation::new(motion::T_BREATHE_CONNECTING).repeat(),
          |el, t| el.opacity(motion::breathe(t)),
        )
        .into_any_element(),
      (_, true, true) => glow
        .with_animation(
          "orb-glow",
          Animation::new(motion::T_BREATHE_CONNECTED).repeat(),
          |el, t| el.opacity(motion::breathe(t)),
        )
        .into_any_element(),
      (true, _, false) => glow.opacity(0.42).into_any_element(),
      (_, true, false) => glow.opacity(0.5).into_any_element(),
      _ => glow.opacity(0.16).into_any_element(),
    };

    let ring = div()
      .absolute()
      .top_0()
      .left_0()
      .size(px(SIZE * s))
      .rounded_full()
      .shadow(shadow::inner_ring(alpha(c, 0.34)));
    let ring = if connecting {
      let conic = svg()
        .path(CONIC_PATH)
        .absolute()
        .top(px((CLIP - SQUARE) / 2.0 * s))
        .left(px((CLIP - SQUARE) / 2.0 * s))
        .size(px(SQUARE * s))
        .text_color(c);
      let conic = if looping {
        conic
          .with_animation("orb-spin", Animation::new(motion::T_ORB_SPIN).repeat(), |el, t| {
            el.with_transformation(Transformation::rotate(percentage(t)))
          })
          .into_any_element()
      } else {
        conic.into_any_element()
      };
      ring.child(
        div()
          .absolute()
          .top(px((SIZE - CLIP) / 2.0 * s))
          .left(px((SIZE - CLIP) / 2.0 * s))
          .size(px(CLIP * s))
          .overflow_hidden()
          .child(conic),
      )
    } else {
      ring.bg(alpha(c, 0.12))
    };

    let disc = div()
      .relative()
      .size(px(DISC * s))
      .rounded_full()
      .bg(gradient::orb_disc())
      .border_1()
      .border_color(LINE)
      .shadow(shadow::orb_disc(s))
      .flex()
      .items_center()
      .justify_center()
      .child(
        svg()
          .path(if connected { GLYPH_OK_PATH } else { GLYPH_ALERT_PATH })
          .size(px(GLYPH * s))
          .text_color(c),
      );

    let orb = div()
      .relative()
      .size(px(SIZE * s))
      .flex()
      .items_center()
      .justify_center()
      .child(glow)
      .child(ring)
      .child(disc);

    if self.compact {
      let box_h = SIZE - 22.0 - 20.0;
      div().relative().w(px(SIZE)).h(px(box_h)).child(
        div()
          .absolute()
          .left(px((SIZE - SIZE * s) / 2.0))
          .top(px(52.0 - SIZE * s / 2.0))
          .child(orb),
      )
    } else {
      div().child(orb)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn conic_ring_has_every_wedge_with_rising_opacity() {
    let svg = conic_svg();
    assert_eq!(svg.matches("<path").count(), WEDGES);
    assert!(svg.contains(r#"fill-opacity="0.0028""#));
    assert!(svg.contains(r#"fill-opacity="0.9972""#));
    for path in [CONIC_PATH, GLYPH_OK_PATH, GLYPH_ALERT_PATH] {
      assert!(asset(path).is_some_and(|b| b.starts_with(b"<svg")), "{path}");
    }
    assert!(asset("gp/other.svg").is_none());
  }
}
