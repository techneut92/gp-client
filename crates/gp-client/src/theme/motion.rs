//! Durations and easings of theme-i18n 2.9. Hover colour changes are instant; the switch, chevrons,
//! toast, entrances and the orb animate.

use std::time::Duration;

use gpui_kit::App;
use gpui_kit::base::animation::cubic_bezier;

pub const T_FAST: Duration = Duration::from_millis(120);
pub const T_CHEVRON: Duration = Duration::from_millis(150);
pub const T_OPTIN: Duration = Duration::from_millis(150);
pub const T_SWITCH: Duration = Duration::from_millis(180);
pub const T_SAVED: Duration = Duration::from_millis(200);
pub const T_CHAL_FADE: Duration = Duration::from_millis(220);
pub const T_IDN_SLIDE: Duration = Duration::from_millis(340);
pub const T_RECHECK_ROTATE: Duration = Duration::from_millis(600);
pub const T_SPIN_SMALL: Duration = Duration::from_millis(700);
pub const T_SPIN_RECHECK: Duration = Duration::from_millis(1000);
pub const T_ORB_SPIN: Duration = Duration::from_millis(1050);
pub const T_BREATHE_CONNECTING: Duration = Duration::from_millis(1300);
pub const T_PULSE: Duration = Duration::from_millis(1800);
pub const T_BREATHE_CONNECTED: Duration = Duration::from_millis(2800);
pub const SAVED_TOAST_VISIBLE: Duration = Duration::from_millis(1300);
/// How long the session row shows an extension result (1.18).
pub const EXTENSION_RESULT_VISIBLE: Duration = Duration::from_millis(2000);
pub const COPY_FEEDBACK: Duration = Duration::from_millis(1500);
pub const ETH_COPY_FEEDBACK: Duration = Duration::from_millis(1600);
pub const RECHECK_RESET: Duration = Duration::from_millis(800);
pub const ELAPSED_TICK: Duration = Duration::from_millis(1000);

/// CSS `ease`.
pub fn ease() -> impl Fn(f32) -> f32 {
  cubic_bezier(0.25, 0.1, 0.25, 1.0)
}

pub fn ease_in_out() -> impl Fn(f32) -> f32 {
  cubic_bezier(0.42, 0.0, 0.58, 1.0)
}

pub fn ease_out() -> impl Fn(f32) -> f32 {
  cubic_bezier(0.0, 0.0, 0.58, 1.0)
}

/// `.idn-reveal`.
pub fn idn_slide() -> impl Fn(f32) -> f32 {
  cubic_bezier(0.22, 0.61, 0.36, 1.0)
}

/// The `breathe` keyframes: opacity .3 at 0% and 100%, .6 at 50%, `ease-in-out` per half.
pub fn breathe(t: f32) -> f32 {
  let segment = if t < 0.5 { 2.0 * t } else { 2.0 - 2.0 * t };
  0.3 + 0.3 * ease_in_out()(segment)
}

/// `dotPulse` and `chal-pulse`: the spread grows and fades until 70% of the cycle, then nothing.
/// Returns (spread progress, remaining alpha), or `None` for the rest of the cycle.
pub fn pulse(t: f32, easing: impl Fn(f32) -> f32) -> Option<(f32, f32)> {
  (t < 0.7).then(|| {
    let p = easing(t / 0.7);
    (p, 1.0 - p)
  })
}

/// Looping motion (orb spin, pulses, breathing) stops while the desktop asks for reduced motion.
pub fn looping(cx: &App) -> bool {
  !cx.reduce_motion()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn breathe_runs_between_the_keyframes() {
    assert!((breathe(0.0) - 0.3).abs() < 1e-4);
    assert!((breathe(0.5) - 0.6).abs() < 1e-4);
    assert!((breathe(1.0) - 0.3).abs() < 1e-4);
    assert!(breathe(0.25) > 0.3 && breathe(0.25) < 0.6);
  }

  #[test]
  fn pulse_is_off_after_seventy_percent() {
    assert_eq!(pulse(0.0, ease()), Some((0.0, 1.0)));
    assert!(pulse(0.69, ease()).is_some());
    assert_eq!(pulse(0.7, ease()), None);
  }
}
