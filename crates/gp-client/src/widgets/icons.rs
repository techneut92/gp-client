//! The 1.6.1 inline SVG icons (ui-main 18, ui-settings B) and the multi-colour art PNGs, served by the
//! app's asset source. An icon's stroke width is part of its asset path, so every (paths, stroke) pair
//! of 1.6.1 is one asset: `gp/icon/<name>@<stroke>.svg`.

use std::borrow::Cow;

use gpui_kit::{Div, ObjectFit, ParentElement, Rgba, SharedString, Styled, StyledImage, Svg, Window, div, img, svg};

use crate::theme::{px, zoom};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
  Shield,
  Kofi,
  People,
  Gear,
  Minus,
  Close,
  ArrowUp,
  ChevronDown,
  ChevronRight,
  AuthSmartCard,
  AuthCertFile,
  AuthSaml,
  AuthPassword,
  AuthAuto,
  SmartCard,
  Check,
  MfaLock,
  Phone,
  GlobeGateway,
  GlobeLanguage,
  Padlock,
  Copy,
  Info,
  Refresh,
  ArrowRight,
  Plus,
  Person,
  Wifi,
  /// The top quarter of a ring: the turning part of `.upd-spin`.
  Spinner,
  /// UA: the narrow up arrow of the too-new alert and the Update button.
  ArrowUpNarrow,
  /// SL: the shield with a lock, the setup badge.
  ShieldLock,
  /// SW: the shield with an exclamation mark, the too-new badge.
  ShieldAlert,
  /// DL: the import badge's download arrow, three paths.
  Download,
  /// DL2: the install button's download arrow, one path.
  Install,
  /// SR: the server rack of the backend badge.
  ServerRack,
  /// EX: the exclamation mark of the backend alert dot.
  Exclaim,
  /// The About tab's backend row (`BE_ICON`).
  Backend,
  /// The settings header's gear, its hub r 3.2.
  GearSettings,
  /// The settings rail's General tab.
  Sliders,
  /// The settings rail's Support tab.
  Heart,
  /// The settings rail's About tab: the info circle with its stem up.
  InfoAbout,
  /// The editor's portal field.
  GlobePortal,
  /// The editor rail's Authentication tab: the lock without a dot.
  Lock,
  /// The DNS domains warning.
  Warning,
  /// The ETH address copy button: the front sheet rounded.
  CopyRounded,
}

/// The 1.6.1 shield outline (S1), then `$inner`.
macro_rules! shield {
  ($($inner:literal)?) => {
    concat!(r#"<path d="M12 3l7 3v5c0 4.4-3 7.4-7 9-4-1.6-7-4.6-7-9V6l7-3z"/>"# $(, $inner)?)
  };
}

/// The 1.6.1 gear (G1) around a hub of radius `$hub`.
macro_rules! gear {
  ($hub:literal) => {
    concat!(
      r#"<circle cx="12" cy="12" r=""#,
      $hub,
      r#""/><path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/>"#
    )
  };
}

impl Icon {
  pub const ALL: [Icon; 45] = [
    Icon::Shield,
    Icon::Kofi,
    Icon::People,
    Icon::Gear,
    Icon::Minus,
    Icon::Close,
    Icon::ArrowUp,
    Icon::ChevronDown,
    Icon::ChevronRight,
    Icon::AuthSmartCard,
    Icon::AuthCertFile,
    Icon::AuthSaml,
    Icon::AuthPassword,
    Icon::AuthAuto,
    Icon::SmartCard,
    Icon::Check,
    Icon::MfaLock,
    Icon::Phone,
    Icon::GlobeGateway,
    Icon::GlobeLanguage,
    Icon::Padlock,
    Icon::Copy,
    Icon::Info,
    Icon::Refresh,
    Icon::ArrowRight,
    Icon::Plus,
    Icon::Person,
    Icon::Wifi,
    Icon::Spinner,
    Icon::ArrowUpNarrow,
    Icon::ShieldLock,
    Icon::ShieldAlert,
    Icon::Download,
    Icon::Install,
    Icon::ServerRack,
    Icon::Exclaim,
    Icon::Backend,
    Icon::GearSettings,
    Icon::Sliders,
    Icon::Heart,
    Icon::InfoAbout,
    Icon::GlobePortal,
    Icon::Lock,
    Icon::Warning,
    Icon::CopyRounded,
  ];

  fn name(self) -> &'static str {
    match self {
      Icon::Shield => "shield",
      Icon::Kofi => "kofi",
      Icon::People => "people",
      Icon::Gear => "gear",
      Icon::Minus => "minus",
      Icon::Close => "close",
      Icon::ArrowUp => "arrow-up",
      Icon::ChevronDown => "chevron-down",
      Icon::ChevronRight => "chevron-right",
      Icon::AuthSmartCard => "auth-smart-card",
      Icon::AuthCertFile => "auth-cert-file",
      Icon::AuthSaml => "auth-saml",
      Icon::AuthPassword => "auth-password",
      Icon::AuthAuto => "auth-auto",
      Icon::SmartCard => "smart-card",
      Icon::Check => "check",
      Icon::MfaLock => "mfa-lock",
      Icon::Phone => "phone",
      Icon::GlobeGateway => "globe-gateway",
      Icon::GlobeLanguage => "globe-language",
      Icon::Padlock => "padlock",
      Icon::Copy => "copy",
      Icon::Info => "info",
      Icon::Refresh => "refresh",
      Icon::ArrowRight => "arrow-right",
      Icon::Plus => "plus",
      Icon::Person => "person",
      Icon::Wifi => "wifi",
      Icon::Spinner => "spinner",
      Icon::ArrowUpNarrow => "arrow-up-narrow",
      Icon::ShieldLock => "shield-lock",
      Icon::ShieldAlert => "shield-alert",
      Icon::Download => "download",
      Icon::Install => "install",
      Icon::ServerRack => "server-rack",
      Icon::Exclaim => "exclaim",
      Icon::Backend => "backend",
      Icon::GearSettings => "gear-settings",
      Icon::Sliders => "sliders",
      Icon::Heart => "heart",
      Icon::InfoAbout => "info-about",
      Icon::GlobePortal => "globe-portal",
      Icon::Lock => "lock",
      Icon::Warning => "warning",
      Icon::CopyRounded => "copy-rounded",
    }
  }

  /// The view box and the stroked and filled shapes.
  fn shapes(self) -> (&'static str, &'static str, &'static str) {
    const BOX: &str = "0 0 24 24";
    match self {
      Icon::Shield => (BOX, shield!(), ""),
      Icon::Kofi => (
        BOX,
        r#"<path d="M5 8h11v5a4 4 0 0 1-4 4H9a4 4 0 0 1-4-4z"/><path d="M16 9h1.5a2.5 2.5 0 0 1 0 5H16"/><path d="M8 3v2M11 3v2"/>"#,
        "",
      ),
      Icon::People => (
        BOX,
        r#"<circle cx="9" cy="8" r="3.2"/><path d="M3.5 20a5.5 5.5 0 0 1 11 0"/><path d="M16 4.5a3 3 0 0 1 0 6M18 20a5.5 5.5 0 0 0-3-4.9"/>"#,
        "",
      ),
      Icon::Gear => (BOX, gear!("3"), ""),
      Icon::Minus => (BOX, r#"<path d="M5 12h14"/>"#, ""),
      Icon::Close => (BOX, r#"<path d="M5 5l14 14M19 5L5 19"/>"#, ""),
      Icon::ArrowUp => (BOX, r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#, ""),
      Icon::ChevronDown => ("0 0 12 8", r#"<path d="M1 1.5l5 5 5-5"/>"#, ""),
      Icon::ChevronRight => (BOX, r#"<path d="M9 6l6 6-6 6"/>"#, ""),
      Icon::AuthSmartCard => (
        BOX,
        r#"<rect x="2" y="5" width="20" height="14" rx="2.5"/><path d="M2 10h20"/>"#,
        "",
      ),
      Icon::AuthCertFile => (
        BOX,
        r#"<path d="M14 3v4a1 1 0 0 0 1 1h4"/><path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z"/>"#,
        "",
      ),
      Icon::AuthSaml => (
        BOX,
        r#"<path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4"/><path d="M10 17l5-5-5-5M15 12H3"/>"#,
        "",
      ),
      Icon::AuthPassword => (
        BOX,
        r#"<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>"#,
        "",
      ),
      Icon::AuthAuto => (BOX, r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.2-3.2"/>"#, ""),
      Icon::SmartCard => (
        BOX,
        r#"<rect x="2.5" y="5" width="19" height="14" rx="2.5"/><rect x="5.5" y="9" width="5" height="6" rx="1"/><path d="M14 10h4M14 14h4"/>"#,
        "",
      ),
      Icon::Check => (BOX, r#"<path d="M5 12l5 5L20 6"/>"#, ""),
      Icon::MfaLock => (
        BOX,
        r#"<rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/>"#,
        r#"<circle cx="12" cy="15.5" r="1.3"/>"#,
      ),
      Icon::Phone => (
        BOX,
        r#"<rect x="7" y="3" width="10" height="18" rx="2.5"/><path d="M11 18h2"/>"#,
        "",
      ),
      Icon::GlobeGateway => (
        BOX,
        r#"<circle cx="12" cy="12" r="9.5"/><path d="M2.5 12h19M12 2.5c2.7 2.6 4 6 4 9.5s-1.3 6.9-4 9.5c-2.7-2.6-4-6-4-9.5s1.3-6.9 4-9.5z"/>"#,
        "",
      ),
      Icon::GlobeLanguage => (
        BOX,
        r#"<circle cx="12" cy="12" r="10"/><path d="M2 12h20"/><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"/>"#,
        "",
      ),
      Icon::Padlock => (
        BOX,
        r#"<rect x="4" y="10" width="16" height="11" rx="2.5"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/><circle cx="12" cy="15.5" r="1.4"/>"#,
        "",
      ),
      Icon::Copy => (BOX, r#"<path d="M9 9h11v11H9z M5 15V5a2 2 0 0 1 2-2h10"/>"#, ""),
      Icon::Info => (
        BOX,
        r#"<circle cx="12" cy="12" r="9"/><path d="M12 8h.01M11 12h1v4h1"/>"#,
        "",
      ),
      Icon::Refresh => (
        BOX,
        r#"<path d="M3 12a9 9 0 0 1 15.5-6.2L21 8"/><path d="M21 4v4h-4"/><path d="M21 12a9 9 0 0 1-15.5 6.2L3 16"/><path d="M3 20v-4h4"/>"#,
        "",
      ),
      Icon::ArrowRight => (BOX, r#"<path d="M5 12h14M13 6l6 6-6 6"/>"#, ""),
      Icon::Plus => (BOX, r#"<path d="M12 5v14M5 12h14"/>"#, ""),
      Icon::Person => (
        BOX,
        r#"<circle cx="12" cy="8" r="3.4"/><path d="M5 20a7 7 0 0 1 14 0"/>"#,
        "",
      ),
      Icon::Wifi => (
        BOX,
        r#"<path d="M5 12.5a7 7 0 0 1 14 0"/><path d="M8.5 15a3.5 3.5 0 0 1 7 0"/>"#,
        r#"<circle cx="12" cy="18.5" r="1.3"/>"#,
      ),
      Icon::Spinner => (BOX, r#"<path d="M4.93 4.93A10 10 0 0 1 19.07 4.93"/>"#, ""),
      Icon::ArrowUpNarrow => (BOX, r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#, ""),
      Icon::ShieldLock => (
        BOX,
        shield!(r#"<rect x="9" y="11" width="6" height="5" rx="1"/><path d="M10.5 11V9.5a1.5 1.5 0 0 1 3 0V11"/>"#),
        "",
      ),
      Icon::ShieldAlert => (BOX, shield!(r#"<path d="M12 8.5v4M12 15.6h.01"/>"#), ""),
      Icon::Download => (
        BOX,
        r#"<path d="M12 3v12"/><path d="M8 11l4 4 4-4"/><path d="M5 21h14"/>"#,
        "",
      ),
      Icon::Install => (BOX, r#"<path d="M12 3v12M8 11l4 4 4-4M5 21h14"/>"#, ""),
      Icon::ServerRack => (
        BOX,
        r#"<rect x="3" y="4" width="18" height="6" rx="1.6"/><rect x="3" y="14" width="18" height="6" rx="1.6"/><path d="M7 7h.01M7 17h.01"/><path d="M11 7h6M11 17h6"/>"#,
        "",
      ),
      Icon::Exclaim => (BOX, r#"<path d="M12 8v5M12 16.5h.01"/>"#, ""),
      Icon::Backend => (BOX, r#"<path d="M4 5h16v6H4zM4 13h16v6H4zM8 8h.01M8 16h.01"/>"#, ""),
      Icon::GearSettings => (BOX, gear!("3.2"), ""),
      Icon::Sliders => (
        BOX,
        r#"<path d="M4 7h9M19 7h1M4 17h5M15 17h5"/><circle cx="15" cy="7" r="2"/><circle cx="11" cy="17" r="2"/>"#,
        "",
      ),
      Icon::Heart => (
        BOX,
        r#"<path d="M19 14c1.5-1.5 3-3.3 3-5.5A3.5 3.5 0 0 0 18.5 5c-1.3 0-2.6.7-3.5 2-.9-1.3-2.2-2-3.5-2A3.5 3.5 0 0 0 8 8.5c0 2.2 1.5 4 3 5.5l4 4z"/>"#,
        "",
      ),
      Icon::InfoAbout => (
        BOX,
        r#"<circle cx="12" cy="12" r="9"/><path d="M12 16v-4M12 8h.01"/>"#,
        "",
      ),
      Icon::GlobePortal => (
        BOX,
        r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.5 2.5 15 0 18M12 3c-2.5 2.5-2.5 15 0 18"/>"#,
        "",
      ),
      Icon::Lock => (
        BOX,
        r#"<rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/>"#,
        "",
      ),
      Icon::Warning => (
        BOX,
        r#"<path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><path d="M12 9v4M12 17h.01"/>"#,
        "",
      ),
      Icon::CopyRounded => (
        BOX,
        r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5a2 2 0 0 1 2-2h10"/>"#,
        "",
      ),
    }
  }

  fn from_name(name: &str) -> Option<Icon> {
    Icon::ALL.into_iter().find(|icon| icon.name() == name)
  }

  /// The asset path of this icon drawn with `stroke`.
  pub fn path(self, stroke: f32) -> SharedString {
    format!("{ICON_PREFIX}{}@{stroke}.svg", self.name()).into()
  }

  fn svg(self, stroke: f32) -> String {
    let (view_box, stroked, filled) = self.shapes();
    let fills = if filled.is_empty() {
      String::new()
    } else {
      format!(r##"<g fill="#000" stroke="none">{filled}</g>"##)
    };
    format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" fill="none" stroke="#000" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round">{stroked}{fills}</svg>"##
    )
  }
}

const ICON_PREFIX: &str = "gp/icon/";
const ART_PREFIX: &str = "gp/art/";

/// An icon `size` px square (the chevron keeps its 12x8 box), tinted with `color`.
pub fn icon(icon: Icon, size: f32, stroke: f32, color: Rgba) -> Svg {
  let element = svg().path(icon.path(stroke)).text_color(color).flex_none();
  if icon == Icon::ChevronDown {
    element.w(px(size)).h(px(size * 8.0 / 12.0))
  } else {
    element.size(px(size))
  }
}

/// The multi-colour art of 1.6.1 (gpui-capabilities Q13): PNG at 1x, 2x and 4x, and the tray style
/// previews of the General tab as their 1.6.1 SVG (`GeneralTab.svelte:53-63`), which have no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Art {
  Kofi,
  KofiButton,
  Revolut,
  RevolutButton,
  RevolutQr,
  Eth,
  EthQr,
  UpdateBadge,
  TrayShieldIdle,
  TrayShieldBusy,
  TrayShieldOn,
  TrayRingIdle,
  TrayRingBusy,
  TrayRingOn,
}

enum Data {
  Png([&'static [u8]; 3]),
  /// The shapes of an SVG.
  Svg(&'static str),
}

impl Data {
  /// The files there are: up to how many pixels for a length of 1 each is sharp, and the end of its name.
  /// GPUI rasterizes an SVG at twice its own size, and draws that at any other.
  fn files(&self) -> &'static [(f32, &'static str)] {
    match self {
      Data::Png(_) => &[(1.0, ".png"), (2.0, "@2x.png"), (4.0, "@4x.png")],
      Data::Svg(_) => &[(2.0, ".svg"), (4.0, "@2x.svg")],
    }
  }

  /// The bytes of the file at `index` of [`Data::files`].
  fn file(&self, index: usize) -> Cow<'static, [u8]> {
    match self {
      Data::Png(files) => Cow::Borrowed(files[index]),
      Data::Svg(shapes) => {
        let side = TRAY_SIDE * (index + 1);
        let svg = format!(
          r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}" viewBox="0 0 24 24" fill="none">{shapes}</svg>"#
        );
        Cow::Owned(svg.into_bytes())
      }
    }
  }
}

const TRAY_SIDE: usize = 26;

macro_rules! png {
  (@file $name:literal, $end:literal) => {
    include_bytes!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../assets/art/",
      $name,
      $end,
      ".png"
    ))
    .as_slice()
  };
  ($name:literal) => {
    Data::Png([png!(@file $name, ""), png!(@file $name, "@2x"), png!(@file $name, "@4x")])
  };
}

macro_rules! tray {
  ($($shapes:tt)+) => {
    Data::Svg($($shapes)+)
  };
}

macro_rules! tray_shield {
  ($fill:literal, $mark:literal) => {
    tray!(concat!(
      r#"<path d="M12 2.5 L20 5.2 V12 C20 17.2 16.5 21 12 22.5 C7.5 21 4 17.2 4 12 V5.2 Z" fill=""#,
      $fill,
      r#""/>"#,
      $mark
    ))
  };
}

impl Art {
  pub const ALL: [Art; 14] = [
    Art::Kofi,
    Art::KofiButton,
    Art::Revolut,
    Art::RevolutButton,
    Art::RevolutQr,
    Art::Eth,
    Art::EthQr,
    Art::UpdateBadge,
    Art::TrayShieldIdle,
    Art::TrayShieldBusy,
    Art::TrayShieldOn,
    Art::TrayRingIdle,
    Art::TrayRingBusy,
    Art::TrayRingOn,
  ];

  fn name(self) -> &'static str {
    match self {
      Art::Kofi => "kofi",
      Art::KofiButton => "kofi-button",
      Art::Revolut => "revolut",
      Art::RevolutButton => "revolut-button",
      Art::RevolutQr => "revolut-qr",
      Art::Eth => "eth",
      Art::EthQr => "eth-qr",
      Art::UpdateBadge => "update-badge",
      Art::TrayShieldIdle => "tray-shield-idle",
      Art::TrayShieldBusy => "tray-shield-busy",
      Art::TrayShieldOn => "tray-shield-on",
      Art::TrayRingIdle => "tray-ring-idle",
      Art::TrayRingBusy => "tray-ring-busy",
      Art::TrayRingOn => "tray-ring-on",
    }
  }

  fn data(self) -> Data {
    match self {
      Art::Kofi => png!("kofi"),
      Art::KofiButton => png!("kofi-button"),
      Art::Revolut => png!("revolut"),
      Art::RevolutButton => png!("revolut-button"),
      Art::RevolutQr => png!("revolut-qr"),
      Art::Eth => png!("eth"),
      Art::EthQr => png!("eth-qr"),
      Art::UpdateBadge => png!("update-badge"),
      Art::TrayShieldIdle => tray_shield!(
        "#6b7286",
        r##"<path d="M12 8.6 V12.4 M12 15.7 h0.01" stroke="#0a0c12" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##
      ),
      Art::TrayShieldBusy => tray_shield!(
        "#fbbf24",
        r##"<circle cx="8.7" cy="12.7" r="1.15" fill="#0a0c12"/><circle cx="12" cy="12.7" r="1.15" fill="#0a0c12"/><circle cx="15.3" cy="12.7" r="1.15" fill="#0a0c12"/>"##
      ),
      Art::TrayShieldOn => tray_shield!(
        "#34d399",
        r##"<path d="M8.4 12.2 l2.5 2.5 l4.7-4.9" stroke="#0a0c12" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##
      ),
      Art::TrayRingIdle => tray!(
        r##"<path d="M7.4 17.6 A7 7 0 1 1 16.6 17.6" stroke="#6b7286" stroke-width="2.1" stroke-linecap="round" fill="none"/><circle cx="12" cy="12" r="1.6" fill="#6b7286"/>"##
      ),
      Art::TrayRingBusy => tray!(
        r##"<circle cx="12" cy="12" r="7" stroke="#fbbf24" stroke-width="2.1" fill="none" opacity="0.28"/><path d="M12 5 A7 7 0 0 1 19 12" stroke="#fbbf24" stroke-width="2.1" stroke-linecap="round" fill="none"/><circle cx="12" cy="12" r="1.6" fill="#fbbf24"/>"##
      ),
      Art::TrayRingOn => tray!(
        r##"<circle cx="12" cy="12" r="7" stroke="#34d399" stroke-width="2.1" fill="none"/><circle cx="12" cy="12" r="5" fill="#34d399"/><path d="M9.4 12.1 l1.9 1.9 l3.4-3.6" stroke="#0a0c12" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"##
      ),
    }
  }

  /// The file for the screen of `window` and the size of the interface.
  pub fn path(self, window: &Window) -> SharedString {
    self.path_at(window.scale_factor() * zoom()).into()
  }

  /// The smallest file that is sharp with `density` pixels for a length of 1, else the largest.
  pub(super) fn path_at(self, density: f32) -> String {
    let files = self.data().files();
    let sharp = files.iter().find(|(limit, _)| density <= *limit);
    self.named(sharp.unwrap_or(&files[files.len() - 1]).1)
  }

  fn named(self, end: &str) -> String {
    format!("{ART_PREFIX}{}{end}", self.name())
  }

  /// The bytes served at `path`, when it is one of this art's paths.
  fn served(self, path: &str) -> Option<Cow<'static, [u8]>> {
    let data = self.data();
    let index = data.files().iter().position(|(_, end)| self.named(end) == path)?;
    Some(data.file(index))
  }
}

/// Multi-colour art (S19): the file for [`Art::path`], drawn whole and centred in the box the
/// caller gives the returned element, in its own aspect ratio. Out of the flow, as in it GPUI sizes an
/// image by its aspect ratio, past a box of another shape.
pub fn art(art: Art, window: &Window) -> Div {
  div().relative().flex_none().child(
    img(art.path(window))
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .object_fit(ObjectFit::Contain),
  )
}

/// Our icons and art, for the app's asset source.
pub fn asset(path: &str) -> Option<Cow<'static, [u8]>> {
  if let Some(rest) = path.strip_prefix(ICON_PREFIX) {
    let (name, stroke) = rest.strip_suffix(".svg")?.split_once('@')?;
    let stroke: f32 = stroke.parse().ok().filter(|s: &f32| s.is_finite() && *s > 0.0)?;
    return Some(Cow::Owned(Icon::from_name(name)?.svg(stroke).into_bytes()));
  }
  path.strip_prefix(ART_PREFIX)?;
  Art::ALL.into_iter().find_map(|art| art.served(path))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_icon_is_served_with_its_stroke() {
    for icon in Icon::ALL {
      let path = icon.path(1.8);
      let bytes = asset(&path).unwrap_or_else(|| panic!("{path} is served"));
      let text = std::str::from_utf8(&bytes).expect("utf-8");
      assert!(
        text.starts_with("<svg") && text.contains(r#"stroke-width="1.8""#),
        "{path}"
      );
    }
    assert_eq!(Icon::ChevronDown.path(1.8), "gp/icon/chevron-down@1.8.svg");
    assert!(asset("gp/icon/nothing@1.8.svg").is_none());
    assert!(asset("gp/icon/check@0.svg").is_none());
    assert!(asset("gp/icon/check.svg").is_none());
  }

  #[test]
  fn filled_dots_are_filled_not_stroked() {
    let lock = String::from_utf8(asset(&Icon::MfaLock.path(1.9)).unwrap().into_owned()).unwrap();
    assert!(lock.contains(r##"<g fill="#000" stroke="none"><circle cx="12" cy="15.5" r="1.3"/></g>"##));
    let padlock = String::from_utf8(asset(&Icon::Padlock.path(1.6)).unwrap().into_owned()).unwrap();
    assert!(!padlock.contains("<g fill"));
  }

  /// One 1.6.1 shape of each glyph the 2.0 views draw (ui-main 18, ui-settings B, ui-manager 6 and 7).
  const GLYPHS: [(Icon, &str); 45] = [
    (Icon::Shield, "M12 3l7 3v5c0 4.4-3 7.4-7 9-4-1.6-7-4.6-7-9V6l7-3z"),
    (Icon::Kofi, "M16 9h1.5a2.5 2.5 0 0 1 0 5H16"),
    (Icon::People, "M16 4.5a3 3 0 0 1 0 6M18 20a5.5 5.5 0 0 0-3-4.9"),
    (Icon::Gear, r#"<circle cx="12" cy="12" r="3"/><path d="M12.22 2h-.44"#),
    (Icon::Minus, "M5 12h14"),
    (Icon::Close, "M5 5l14 14M19 5L5 19"),
    (Icon::ArrowUp, "M12 19V5M5 12l7-7 7 7"),
    (Icon::ChevronDown, "M1 1.5l5 5 5-5"),
    (Icon::ChevronRight, "M9 6l6 6-6 6"),
    (
      Icon::AuthSmartCard,
      r#"<rect x="2" y="5" width="20" height="14" rx="2.5"/>"#,
    ),
    (Icon::AuthCertFile, "M14 3v4a1 1 0 0 0 1 1h4"),
    (Icon::AuthSaml, "M10 17l5-5-5-5M15 12H3"),
    (Icon::AuthPassword, "M4 21a8 8 0 0 1 16 0"),
    (Icon::AuthAuto, "m20 20-3.2-3.2"),
    (Icon::SmartCard, r#"<rect x="5.5" y="9" width="5" height="6" rx="1"/>"#),
    (Icon::Check, "M5 12l5 5L20 6"),
    (Icon::MfaLock, r#"<circle cx="12" cy="15.5" r="1.3"/>"#),
    (Icon::Phone, r#"<rect x="7" y="3" width="10" height="18" rx="2.5"/>"#),
    (Icon::GlobeGateway, "M2.5 12h19M12 2.5c2.7 2.6 4 6 4 9.5"),
    (Icon::GlobeLanguage, "M12 2a15.3 15.3 0 0 1 4 10"),
    (Icon::Padlock, r#"<circle cx="12" cy="15.5" r="1.4"/>"#),
    (Icon::Copy, "M9 9h11v11H9z M5 15V5a2 2 0 0 1 2-2h10"),
    (Icon::Info, "M12 8h.01M11 12h1v4h1"),
    (Icon::Refresh, "M3 12a9 9 0 0 1 15.5-6.2L21 8"),
    (Icon::ArrowRight, "M5 12h14M13 6l6 6-6 6"),
    (Icon::Plus, "M12 5v14M5 12h14"),
    (Icon::Person, r#"<circle cx="12" cy="8" r="3.4"/>"#),
    (Icon::Wifi, "M8.5 15a3.5 3.5 0 0 1 7 0"),
    (Icon::Spinner, "M4.93 4.93A10 10 0 0 1 19.07 4.93"),
    (Icon::ArrowUpNarrow, "M12 19V5M6 11l6-6 6 6"),
    (Icon::ShieldLock, "M10.5 11V9.5a1.5 1.5 0 0 1 3 0V11"),
    (Icon::ShieldAlert, "M12 8.5v4M12 15.6h.01"),
    (
      Icon::Download,
      r#"<path d="M12 3v12"/><path d="M8 11l4 4 4-4"/><path d="M5 21h14"/>"#,
    ),
    (Icon::Install, "M12 3v12M8 11l4 4 4-4M5 21h14"),
    (Icon::ServerRack, "M11 7h6M11 17h6"),
    (Icon::Exclaim, "M12 8v5M12 16.5h.01"),
    (Icon::Backend, "M4 5h16v6H4zM4 13h16v6H4zM8 8h.01M8 16h.01"),
    (
      Icon::GearSettings,
      r#"<circle cx="12" cy="12" r="3.2"/><path d="M12.22 2h-.44"#,
    ),
    (Icon::Sliders, "M4 7h9M19 7h1M4 17h5M15 17h5"),
    (Icon::Heart, "M19 14c1.5-1.5 3-3.3 3-5.5A3.5 3.5 0 0 0 18.5 5"),
    (Icon::InfoAbout, "M12 16v-4M12 8h.01"),
    (
      Icon::GlobePortal,
      "M3 12h18M12 3c2.5 2.5 2.5 15 0 18M12 3c-2.5 2.5-2.5 15 0 18",
    ),
    (
      Icon::Lock,
      r#"<rect x="4" y="10" width="16" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/>"#,
    ),
    (
      Icon::Warning,
      "M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z",
    ),
    (
      Icon::CopyRounded,
      r#"<rect x="9" y="9" width="11" height="11" rx="2"/>"#,
    ),
  ];

  #[test]
  fn every_glyph_keeps_its_1_6_1_shapes() {
    for (icon, shape) in GLYPHS {
      let svg = icon.svg(2.0);
      assert!(svg.contains(shape), "{icon:?} lacks {shape}");
    }
    let listed: Vec<Icon> = GLYPHS.iter().map(|(icon, _)| *icon).collect();
    assert_eq!(listed, Icon::ALL, "every icon is in the list once, in order");
    let lock = Icon::Lock.svg(1.9);
    assert!(!lock.contains("<circle"), "the rail lock has no dot");
  }

  #[test]
  fn art_is_served_at_every_scale() {
    for art in Art::ALL {
      let paths = [1.0, 1.75, 2.0, 2.5, 4.0, 6.0].map(|density| art.path_at(density));
      let files = paths.each_ref().map(|path| match asset(path) {
        Some(file) => file,
        None => panic!("{path} is served"),
      });
      let [single, _, double, _, fourfold, _] = &files;
      assert_eq!((&files[1], &files[3], &files[5]), (double, fourfold, fourfold));
      match art.data() {
        Data::Png(_) => {
          let [one, two, four] = [single, double, fourfold].map(|file| {
            let picture = image::load_from_memory(file).expect("a PNG");
            assert!(file.starts_with(b"\x89PNG"), "{art:?}");
            [picture.width(), picture.height()]
          });
          for side in 0..2 {
            assert!(two[side].abs_diff(2 * one[side]) <= 1, "{art:?}: {one:?} {two:?}");
            assert_eq!(four[side], 2 * two[side], "{art:?}: {two:?} {four:?}");
          }
        }
        Data::Svg(_) => {
          assert_eq!(single, double, "GPUI draws an SVG at twice its size");
          assert!(single.starts_with(b"<svg xmlns="), "{art:?}");
          assert_ne!(double, fourfold, "{art:?}");
        }
      }
    }
    assert!(asset("gp/art/nothing.png").is_none());
    assert!(asset("gp/art/kofi.svg").is_none());
    assert!(asset("gp/art/tray-ring-on@2x.png").is_none());
  }

  #[test]
  fn the_tray_previews_keep_their_1_6_1_colours() {
    let svg = |art: Art| String::from_utf8(asset(&art.path_at(1.0)).unwrap().into_owned()).unwrap();
    for (art, fill) in [
      (Art::TrayShieldIdle, "#6b7286"),
      (Art::TrayShieldBusy, "#fbbf24"),
      (Art::TrayShieldOn, "#34d399"),
    ] {
      let svg = svg(art);
      assert!(svg.contains(&format!(r#"V5.2 Z" fill="{fill}"/>"#)), "{art:?}");
      assert!(svg.contains("#0a0c12"), "{art:?} marks its state in the dark ink");
    }
    assert!(svg(Art::TrayRingBusy).contains(r#"opacity="0.28""#));
    assert!(svg(Art::TrayRingIdle).contains(r##"stroke="#6b7286""##));
    assert!(svg(Art::TrayRingOn).contains(r##"<circle cx="12" cy="12" r="5" fill="#34d399"/>"##));
  }
}
