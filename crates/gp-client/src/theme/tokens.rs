//! Design tokens, from theme-i18n 5: those of GP Client 1.6.1 (`ui/src/theme.css` at v1.6.1), with lighter
//! greys for the texts. The sizes are those of the full design, and the app draws them smaller
//! (`super::size`).

use std::sync::Arc;

use gpui_kit::{FontFeatures, FontWeight, Rgba};

/// Opaque colour from `0xRRGGBB`.
pub const fn hex(rgb: u32) -> Rgba {
  hexa(rgb, 1.0)
}

/// `0xRRGGBB` with the exact CSS alpha.
pub const fn hexa(rgb: u32, a: f32) -> Rgba {
  Rgba {
    r: ((rgb >> 16) & 0xff) as f32 / 255.0,
    g: ((rgb >> 8) & 0xff) as f32 / 255.0,
    b: (rgb & 0xff) as f32 / 255.0,
    a,
  }
}

/// How much smaller than the full design, that of 1.6.1, the app is (`super::size`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Design {
  /// Halfway between the full design and that of Windows.
  Linux,
  /// Three quarters of the full design, with texts that shrink less.
  Windows,
}

/// The design of the system that the app is made for; nothing else decides this. The feature
/// `windows-design` is there to check on Linux what Windows draws.
pub const DESIGN: Design = if cfg!(any(windows, feature = "windows-design")) {
  Design::Windows
} else {
  Design::Linux
};

/// The greys of the texts. Those of 1.6.1 were darker and fall below the WCAG minimum in places; these meet
/// it everywhere (`tests/contrast.rs`), as the texts are smaller now.
pub const TEXT_GREYS: [Rgba; 6] = [MUTED, FAINT, HINT, TEXT_PILL, TEXT_SUBTLE, TEXT_HELP];

// :root custom properties (theme.css:1-25).
pub const BG: Rgba = hex(0x0d1019);
pub const BG_GRAD_FROM: Rgba = hex(0x1b2236);
pub const BG_GRAD_TO: Rgba = hex(0x0a0c12);
pub const PANEL: Rgba = hex(0x131826);
pub const FIELD: Rgba = hex(0x0b0f1a);
pub const RAISE: Rgba = hex(0x1a2132);
pub const LINE: Rgba = hexa(0xffffff, 0.07);
pub const LINE2: Rgba = hexa(0xffffff, 0.05);
pub const TEXT: Rgba = hex(0xeef1f8);
pub const TEXT_SOFT: Rgba = hex(0xdfe3ee);
pub const MUTED: Rgba = hex(0xa3aabd);
pub const FAINT: Rgba = hex(0x969db3);
pub const HINT: Rgba = hex(0x8b92a8);
pub const ACCENT: Rgba = hex(0x54a8ff);
pub const ACCENT_SOFT: Rgba = hex(0x6fb6ff);
pub const ACCENT_GRAD_FROM: Rgba = hex(0x38bdf8);
pub const ACCENT_GRAD_TO: Rgba = hex(0x3b6cf6);
pub const GREEN: Rgba = hex(0x34d399);
pub const YELLOW: Rgba = hex(0xfbbf24);
pub const RED: Rgba = hex(0xfb7185);
pub const GREY: Rgba = hex(0x6b7286);
pub const CLOSE: Rgba = hex(0xe5484d);
pub const RADIUS: f32 = 16.0;
pub const RADIUS_SM: f32 = 11.0;

// Literal palette (theme-i18n 2.3).
pub const WHITE: Rgba = hex(0xffffff);
pub const TEXT_HEADING: Rgba = hex(0xf2f4fa);
pub const TEXT_PILL: Rgba = hex(0xb2b8ca);
pub const TEXT_DIM: Rgba = hex(0xaeb4c6);
pub const TEXT_SUBTLE: Rgba = hex(0xa8afc2);
pub const TEXT_HELP: Rgba = hex(0x9ba2b6);
pub const SEPARATOR_DOT: Rgba = hex(0x4a5066);
pub const STEP_LABEL: Rgba = hex(0xc2c8d8);
pub const STEP_NUM: Rgba = hex(0x9fc6ff);
pub const CODE_BG: Rgba = hex(0x070a10);
pub const CODE_TEXT: Rgba = hex(0xdbe7f5);
pub const MENU_BG: Rgba = hex(0x151b29);
pub const MENU_OPTION_TEXT: Rgba = hex(0xeaedf6);
pub const ROW_HOVER: Rgba = hex(0x151b2a);
pub const RAISE_HOVER: Rgba = hex(0x222a3d);
pub const SURFACE_DEEP: Rgba = hex(0x0e1119);
pub const SWITCH_OFF: Rgba = hex(0x2a3142);
pub const DISABLED_BG: Rgba = hex(0x242a38);
pub const GW_ROW_SELECTED: Rgba = hex(0x182034);
pub const ACCENT_PALE: Rgba = hex(0xcfe4ff);
pub const ACCENT_LINK_HOVER: Rgba = hex(0x8fc6ff);
pub const BANNER_TITLE: Rgba = hex(0xeaf1ff);
pub const TILE_IP_VALUE: Rgba = hex(0xeaf6ee);
pub const ON_ACCENT: Rgba = hex(0x06121f);
pub const GREEN_LIGHT: Rgba = hex(0x6ee7b7);
pub const GREEN_SOFT: Rgba = hex(0x86d5ab);
pub const GREEN_DEEP: Rgba = hex(0x10b981);
pub const ON_GREEN: Rgba = hex(0x06281c);
pub const AMBER_DEEP: Rgba = hex(0xf59e0b);
pub const ON_AMBER: Rgba = hex(0x2a1c02);
pub const WARN_TEXT: Rgba = hex(0xf4d58a);
pub const BKNEW_HOT_LABEL: Rgba = hex(0xb79246);
pub const ERR_TEXT: Rgba = hex(0xf7a8a8);
pub const RESET_WARN_TEXT: Rgba = hex(0xf1b8bf);
pub const TERM_RED: Rgba = hex(0xfb6f6c);
pub const DNS_WARN: Rgba = hex(0xd8a24a);
pub const DNS_WARN_LINK: Rgba = hex(0xe6b866);
pub const DNS_WARN_LINK_HOVER: Rgba = hex(0xf2c980);
pub const ETH_ADDR_TEXT: Rgba = hex(0xcfd6ea);
pub const KOFI: Rgba = hex(0xff5e5b);
pub const REVOLUT: Rgba = hex(0x0666eb);
pub const ETH: Rgba = hex(0x627eea);
// Hover fills: CSS `filter: brightness(x)` precomputed, each sRGB channel times x, clamped
// (theme-i18n 2.9).
/// `.btn-action:hover`, `.id-add-btn:hover`: the accent gradient at 1.05.
pub const ACCENT_GRAD_FROM_HOVER: Rgba = hex(0x3bc6ff);
pub const ACCENT_GRAD_TO_HOVER: Rgba = hex(0x3e71ff);
/// `.chal-btn:hover`: the amber gradient at 1.04.
pub const YELLOW_HOVER: Rgba = hex(0xffc725);
pub const AMBER_DEEP_HOVER: Rgba = hex(0xffa40b);
/// `.kofi-btn:hover` at 1.07.
pub const KOFI_HOVER: Rgba = hex(0xff6561);
/// `.revolut-btn:hover` at 1.08.
pub const REVOLUT_HOVER: Rgba = hex(0x066efe);
/// `.eth-copy:hover` at 1.08.
pub const ETH_HOVER: Rgba = hex(0x6a88fd);
/// `.eth-copy.copied:hover` at 1.08.
pub const GREEN_HOVER: Rgba = hex(0x38e4a5);
pub const SHADOW_BLUE: u32 = 0x386cf6;
pub const SHADOW_BLUE_BTN: u32 = 0x3b6cf6;
/// WebKitGTK's default placeholder colour: setup PINs, the PIN challenge, the dropdown search (C13).
pub const PLACEHOLDER_UA: Rgba = hex(0xa9a9a9);
pub const SELECTION: Rgba = hexa(0x54a8ff, 0.30);
pub const SCROLL_THUMB: Rgba = hexa(0xffffff, 0.09);
pub const SCROLL_THUMB_HOVER: Rgba = hexa(0xffffff, 0.16);

// Translucent fills that text sits on, named by base colour and CSS alpha (theme-i18n 2.3).
pub const WHITE_A015: Rgba = hexa(0xffffff, 0.015);
pub const WHITE_A025: Rgba = hexa(0xffffff, 0.025);
pub const WHITE_A04: Rgba = hexa(0xffffff, 0.04);
pub const WHITE_A05: Rgba = hexa(0xffffff, 0.05);
pub const WHITE_A06: Rgba = hexa(0xffffff, 0.06);
pub const WHITE_A08: Rgba = hexa(0xffffff, 0.08);
pub const BLACK_A25: Rgba = hexa(0x000000, 0.25);
pub const BLACK_A28: Rgba = hexa(0x000000, 0.28);
pub const ACCENT_A06: Rgba = hexa(0x54a8ff, 0.06);
pub const ACCENT_A07: Rgba = hexa(0x54a8ff, 0.07);
pub const ACCENT_A10: Rgba = hexa(0x54a8ff, 0.10);
pub const ACCENT_A12: Rgba = hexa(0x54a8ff, 0.12);
pub const ACCENT_A13: Rgba = hexa(0x54a8ff, 0.13);
pub const ACCENT_A14: Rgba = hexa(0x54a8ff, 0.14);
pub const ACCENT_A18: Rgba = hexa(0x54a8ff, 0.18);
pub const AMBER_A08: Rgba = hexa(0xfbbf24, 0.08);
pub const AMBER_A14: Rgba = hexa(0xfbbf24, 0.14);
pub const RED_A07: Rgba = hexa(0xfb7185, 0.07);
pub const RED_A08: Rgba = hexa(0xfb7185, 0.08);
pub const RED_A12: Rgba = hexa(0xfb7185, 0.12);
pub const GREEN_A07: Rgba = hexa(0x34d399, 0.07);
pub const GREEN_A14: Rgba = hexa(0x34d399, 0.14);
pub const KOFI_A16: Rgba = hexa(0xff5e5b, 0.16);
pub const KOFI_CARD_FROM: Rgba = hexa(0xff5e5b, 0.12);
pub const KOFI_CARD_TO: Rgba = hexa(0x29abe0, 0.10);
pub const REVOLUT_CARD_FROM: Rgba = hexa(0x0666eb, 0.14);
pub const REVOLUT_CARD_TO: Rgba = hexa(0x7856ff, 0.10);
pub const ETH_CARD_FROM: Rgba = hexa(0x627eea, 0.14);
pub const ETH_CARD_TO: Rgba = hexa(0x3c426e, 0.12);

// The small radial badges as two-stop stand-ins: the CSS colour at their top and bottom.
pub const ORB_DISC_TOP: Rgba = hex(0x181d2b);
pub const ORB_DISC_BOTTOM: Rgba = hex(0x121722);
pub const SVC_BADGE_TOP: Rgba = hex(0x26210f);
pub const SVC_BADGE_BOTTOM: Rgba = hex(0x1c180c);
pub const VAULT_BADGE_TOP: Rgba = hex(0x192031);
pub const VAULT_BADGE_BOTTOM: Rgba = hex(0x131723);

// Focus rings, drawn as ring children (theme-i18n 2.7).
pub const RING_ACCENT: Rgba = hexa(0x54a8ff, 0.15);
pub const RING_ACCENT_STRONG: Rgba = hexa(0x54a8ff, 0.16);
pub const RING_AMBER: Rgba = hexa(0xfbbf24, 0.18);
pub const FOCUS_BORDER: Rgba = hexa(0x54a8ff, 0.55);
pub const RING_WIDTH: f32 = 3.0;

// Typography.
pub const FONT_SIZE_BASE: f32 = 13.0;
pub const LINE_HEIGHT_TEXT: f32 = 1.45;
pub const LINE_HEIGHT_CONTROL: f32 = 1.21;
pub const W400: FontWeight = FontWeight(400.0);
pub const W500: FontWeight = FontWeight(500.0);
pub const W550: FontWeight = FontWeight(550.0);
pub const W560: FontWeight = FontWeight(560.0);
pub const W600: FontWeight = FontWeight(600.0);
pub const W620: FontWeight = FontWeight(620.0);
pub const W640: FontWeight = FontWeight(640.0);
pub const W650: FontWeight = FontWeight(650.0);
pub const W680: FontWeight = FontWeight(680.0);
pub const W700: FontWeight = FontWeight(700.0);
/// Every weight 1.6.1 uses; the bundled faces cover exactly these (1.11).
pub const WEIGHTS: [FontWeight; 10] = [W400, W500, W550, W560, W600, W620, W640, W650, W680, W700];

pub fn tabular_nums() -> FontFeatures {
  FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// Window content boxes (1.8), before the scale of the design, which makes whole pixels of them: Wayland
/// does not round every half pixel the same way. The editor and the settings are larger than in 1.6.1, as
/// their texts shrink less than the window, and most on Windows.
pub const MAIN_SIZE: (f32, f32) = match DESIGN {
  Design::Linux => (464.0, 824.0),
  Design::Windows => (460.0, 824.0),
};
pub const EDITOR_SIZE: (f32, f32) = match DESIGN {
  Design::Linux => (704.0, 768.0),
  Design::Windows => (712.0, 800.0),
};
pub const SETTINGS_SIZE: (f32, f32) = match DESIGN {
  Design::Linux => (656.0, 776.0),
  Design::Windows => (664.0, 800.0),
};

/// Orb, header dot and tray state colour by `ConnSnapshot::kind()` (`index/App.svelte:29`).
pub const fn state_color(kind: u8) -> Rgba {
  match kind {
    1 | 4 => YELLOW,
    2 => GREEN,
    3 => RED,
    _ => GREY,
  }
}

/// Gateway latency colour (`index/GatewayChallenge.svelte:42`).
pub const fn ping_color(ms: u32) -> Rgba {
  if ms < 60 {
    GREEN_LIGHT
  } else if ms < 120 {
    YELLOW
  } else {
    RED
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn bytes(c: Rgba) -> [u8; 3] {
    [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
  }

  fn brightness(c: Rgba, x: f32) -> [u8; 3] {
    [c.r, c.g, c.b].map(|v| (v * 255.0 * x).round().min(255.0) as u8)
  }

  #[test]
  fn hover_fills_are_their_base_brightened_as_in_1_6_1() {
    for (hover, base, x) in [
      (ACCENT_GRAD_FROM_HOVER, ACCENT_GRAD_FROM, 1.05),
      (ACCENT_GRAD_TO_HOVER, ACCENT_GRAD_TO, 1.05),
      (YELLOW_HOVER, YELLOW, 1.04),
      (AMBER_DEEP_HOVER, AMBER_DEEP, 1.04),
      (KOFI_HOVER, KOFI, 1.07),
      (REVOLUT_HOVER, REVOLUT, 1.08),
      (ETH_HOVER, ETH, 1.08),
      (GREEN_HOVER, GREEN, 1.08),
    ] {
      assert_eq!(bytes(hover), brightness(base, x), "{base:?} at {x}");
    }
  }
}
