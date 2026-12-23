//! Every 1.6.1 `box-shadow` (theme-i18n 2.7) and the focus ring.

use gpui_kit::{BoxShadow, Div, Rgba, Styled, div};

use super::tokens::{RING_WIDTH, SHADOW_BLUE, SHADOW_BLUE_BTN, hexa};
use super::{exact, px};

/// A CSS `box-shadow: x y blur spread color`. GPUI's blur is the Gaussian sigma; CSS's blur radius is 2 sigma.
pub fn css_shadow(x: f32, y: f32, blur: f32, spread: f32, color: Rgba) -> BoxShadow {
  BoxShadow::new(px(x), px(y), color.into())
    .blur_radius(px(blur / 2.0))
    .spread_radius(px(spread))
}

/// A 1 px line drawn as a shadow, which is no thinner in the compact design.
fn line(y: f32, spread: f32, color: Rgba) -> BoxShadow {
  BoxShadow::new(exact(0.), exact(y), color.into()).spread_radius(exact(spread))
}

pub fn css_inset(x: f32, y: f32, blur: f32, spread: f32, color: Rgba) -> BoxShadow {
  css_shadow(x, y, blur, spread, color).inset()
}

/// The 3 px `0 0 0 3px` ring as an absolute child, so its corners get `radius + 3` as in CSS.
/// The parent must be `relative()` and must not clip.
pub fn focus_ring(radius: f32, color: Rgba) -> Div {
  div()
    .absolute()
    .top(px(-RING_WIDTH))
    .left(px(-RING_WIDTH))
    .right(px(-RING_WIDTH))
    .bottom(px(-RING_WIDTH))
    .rounded(px(radius + RING_WIDTH))
    .border(px(RING_WIDTH))
    .border_color(color)
}

/// `inset 0 0 0 1px c`: a 1 px inner ring that keeps the layout (`.settings-nav.active`, `.id-item.active`).
pub fn inner_ring(color: Rgba) -> Vec<BoxShadow> {
  vec![line(0., 1., color).inset()]
}

pub fn brand_mark() -> Vec<BoxShadow> {
  vec![css_shadow(0., 4., 14., -4., hexa(SHADOW_BLUE, 0.7))]
}

pub fn switch_knob() -> Vec<BoxShadow> {
  vec![css_shadow(0., 1., 3., 0., hexa(0, 0.4))]
}

pub fn btn_action() -> Vec<BoxShadow> {
  vec![css_shadow(0., 10., 26., -10., hexa(SHADOW_BLUE_BTN, 0.8))]
}

/// `.dd-menu` and `.pin-menu`.
pub fn menu() -> Vec<BoxShadow> {
  vec![
    css_shadow(0., 18., 50., -12., hexa(0, 0.75)),
    line(0., 1., hexa(0, 0.4)),
  ]
}

pub fn id_add_btn() -> Vec<BoxShadow> {
  vec![css_shadow(0., 8., 20., -10., hexa(SHADOW_BLUE_BTN, 0.8))]
}

/// `.kofi-logo`, `.revolut-logo`, `.eth-logo` and `.about-icon`: `0 6px 18px -6px` in the brand colour.
pub fn logo(rgb: u32, alpha: f32) -> Vec<BoxShadow> {
  vec![css_shadow(0., 6., 18., -6., hexa(rgb, alpha))]
}

/// `.kofi-btn` and `.revolut-btn`.
pub fn brand_btn(rgb: u32) -> Vec<BoxShadow> {
  vec![css_shadow(0., 12., 26., -10., hexa(rgb, 0.8))]
}

pub fn chal_card() -> Vec<BoxShadow> {
  vec![css_shadow(0., 20., 50., -28., hexa(0xfbbf24, 0.5))]
}

pub fn chal_btn() -> Vec<BoxShadow> {
  vec![css_shadow(0., 12., 28., -12., hexa(0xfbbf24, 0.8))]
}

pub fn svc_badge() -> Vec<BoxShadow> {
  vec![
    line(1., 0., hexa(0xffffff, 0.05)).inset(),
    css_shadow(0., 16., 38., -20., hexa(0xfbbf24, 0.55)),
  ]
}

/// `.svc-copyall.done`.
pub fn copy_all_done() -> Vec<BoxShadow> {
  vec![css_shadow(0., 10., 26., -10., hexa(0x10b981, 0.7))]
}

/// The "Saved" toast.
pub fn saved() -> Vec<BoxShadow> {
  vec![css_shadow(0., 10., 26., -8., hexa(0x10b981, 0.7))]
}

pub fn vault_badge() -> Vec<BoxShadow> {
  vec![
    line(1., 0., hexa(0xffffff, 0.06)).inset(),
    css_shadow(0., 18., 40., -22., hexa(SHADOW_BLUE, 0.7)),
  ]
}

pub fn avatar() -> Vec<BoxShadow> {
  vec![css_shadow(0., 6., 16., -8., hexa(SHADOW_BLUE, 0.8))]
}

pub fn orb_disc(scale: f32) -> Vec<BoxShadow> {
  vec![
    line(scale, 0., hexa(0xffffff, 0.06)).inset(),
    css_inset(0., -10. * scale, 24. * scale, -12. * scale, hexa(0, 0.9)),
  ]
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn css_blur_is_halved_into_sigma_and_spread_kept() {
    let s = css_shadow(0., 10., 26., -10., hexa(0x3b6cf6, 0.8));
    assert_eq!(s.blur_radius, px(13.));
    assert_eq!(s.spread_radius, px(-10.));
    assert_eq!(s.offset.y, px(10.));
    assert!(!s.inset);
    assert!(css_inset(0., 1., 0., 0., hexa(0xffffff, 0.06)).inset);
  }
}
