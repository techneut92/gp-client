//! Every (text, surface) colour pair the views draw, one entry per pair, named after the 1.6.1 rules
//! that draw it (theme-i18n 2.12 to 2.15). Views take their text colour from these entries, and the
//! contrast test (design 7.6) checks every entry of [`ALL`] with [`contrast`].
//!
//! Left out: the dead rules of theme-i18n 2.11, the 1.6.1 MFA code boxes and push wait that the 5.1
//! card replaces, borders, and decoration (terminal dots, tray previews, brand art). A translucent
//! fill is composited over what it sits on; body text is measured on the gradient top, its lightest
//! colour, and a gradient fill at its end with the least contrast.

use gpui_kit::Rgba;

use super::tokens::*;

/// Text size class for the WCAG threshold: below 18 px (14 px bold) needs 4.5:1, larger 3:1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
  Normal,
  Large,
  /// A component boundary or a non-text indicator: 3:1.
  Boundary,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
  pub name: &'static str,
  pub text: Rgba,
  pub surface: Rgba,
  pub size: Size,
}

const fn pair(name: &'static str, text: Rgba, surface: Rgba, size: Size) -> Usage {
  Usage {
    name,
    text,
    surface,
    size,
  }
}

const fn mix(top: f32, bottom: f32, alpha: f32) -> f32 {
  top * alpha + bottom * (1.0 - alpha)
}

/// `top` painted over the opaque `bottom`, as the browser composites a translucent fill.
pub const fn over(top: Rgba, bottom: Rgba) -> Rgba {
  Rgba {
    r: mix(top.r, bottom.r, top.a),
    g: mix(top.g, bottom.g, top.a),
    b: mix(top.b, bottom.b, top.a),
    a: 1.0,
  }
}

/// The body gradient's top colour, the lightest surface the body text sits on.
pub const GRADIENT_TOP: Rgba = BG_GRAD_FROM;
/// Footers sit low enough for the gradient's end colour, under a black fade transparent at the top.
pub const FOOTER: Rgba = BG_GRAD_TO;
pub const HEADER: Rgba = over(WHITE_A025, GRADIENT_TOP);
pub const PILL: Rgba = over(BLACK_A28, HEADER);
pub const KOFI_CARD: Rgba = over(KOFI_CARD_TO, GRADIENT_TOP);
pub const REVOLUT_CARD: Rgba = over(REVOLUT_CARD_FROM, GRADIENT_TOP);
pub const ETH_CARD: Rgba = over(ETH_CARD_FROM, GRADIENT_TOP);
const NAV_ACTIVE: Rgba = over(ACCENT_A12, GRADIENT_TOP);
const MENU_SELECTED_BG: Rgba = over(ACCENT_A14, MENU_BG);

// Header (`header`, `.pill`, `.wbtn`).
pub const BRAND: Usage = pair(".brand .title", TEXT, HEADER, Size::Normal);
pub const HEADER_ACCENT: Usage = pair(".brand .title .ng, settings gear", ACCENT_SOFT, HEADER, Size::Normal);
pub const HEADER_HINT_ICON: Usage = pair("editor header globe", HINT, HEADER, Size::Boundary);
pub const WINDOW_BUTTON: Usage = pair(".wbtn", MUTED, HEADER, Size::Boundary);
pub const WINDOW_BUTTON_HOVER: Usage = pair(".wbtn:hover", TEXT_SOFT, over(WHITE_A08, HEADER), Size::Boundary);
pub const CLOSE_HOVER: Usage = pair(".wbtn.close:hover", WHITE, CLOSE, Size::Boundary);
pub const KOFI_BUTTON_HOVER: Usage = pair(".wbtn.kofi:hover", KOFI, over(KOFI_A16, HEADER), Size::Boundary);
pub const PILL_TEXT: Usage = pair(".pill", TEXT_PILL, PILL, Size::Normal);
pub const DOT_IDLE: Usage = pair(".dot idle", GREY, PILL, Size::Boundary);
pub const DOT_BUSY: Usage = pair(".dot busy", YELLOW, PILL, Size::Boundary);
pub const DOT_CONNECTED: Usage = pair(".dot connected", GREEN, PILL, Size::Boundary);
pub const DOT_FAILED: Usage = pair(".dot failed", RED, PILL, Size::Boundary);

// Hero orb.
pub const ORB_IDLE: Usage = pair(".orb-disc svg idle", GREY, ORB_DISC_TOP, Size::Boundary);
pub const ORB_BUSY: Usage = pair(".orb-disc svg busy", YELLOW, ORB_DISC_TOP, Size::Boundary);
pub const ORB_CONNECTED: Usage = pair(".orb-disc svg connected", GREEN, ORB_DISC_TOP, Size::Boundary);
pub const ORB_FAILED: Usage = pair(".orb-disc svg failed", RED, ORB_DISC_TOP, Size::Boundary);

// Body: the main, setup, lock, import and backend views, the settings and editor panes.
pub const BODY: Usage = pair("body", TEXT, GRADIENT_TOP, Size::Normal);
pub const HEADING: Usage = pair(
  ".status-title, .svc-title, .vault .h2",
  TEXT_HEADING,
  GRADIENT_TOP,
  Size::Large,
);
pub const HEADING_SMALL: Usage = pair(
  ".h2, .settings-sec h2, .about-name",
  TEXT_HEADING,
  GRADIENT_TOP,
  Size::Normal,
);
pub const BODY_SOFT: Usage = pair(
  ".settings-nav:hover, .switch-row .t, .toggle-item .t, .empty-state .h2",
  TEXT_SOFT,
  GRADIENT_TOP,
  Size::Normal,
);
pub const BODY_MUTED: Usage = pair(
  ".status-sub, .sub, .link, .settings-nav, .settings-sec .desc, .about-ver, .svc-sub, .svc-recheck, \
   .id-item, .empty-state",
  MUTED,
  GRADIENT_TOP,
  Size::Normal,
);
pub const BODY_HELP: Usage = pair(".settings-sec .help", TEXT_HELP, GRADIENT_TOP, Size::Normal);
pub const BODY_FAINT: Usage = pair(
  ".lbl and .vault-lbl outside cards, .cert-detail, .switch-row .d, .toggle-item .d, .idn-sub, .id-item .pt, \
   .svc-or, .formlog, language picker sub-line",
  FAINT,
  GRADIENT_TOP,
  Size::Normal,
);
pub const BODY_HINT: Usage = pair(".hint-inline, .bknew-arrow", HINT, GRADIENT_TOP, Size::Normal);
pub const BODY_SEPARATOR: Usage = pair(".cert-detail .sep", SEPARATOR_DOT, GRADIENT_TOP, Size::Boundary);
pub const BODY_WARN: Usage = pair(".cert-detail .exp.soon", YELLOW, GRADIENT_TOP, Size::Normal);
pub const BODY_ERROR: Usage = pair(".formlog.err, DNS domain error", RED, GRADIENT_TOP, Size::Normal);
pub const BODY_OK_ICON: Usage = pair("setup check icon", GREEN, GRADIENT_TOP, Size::Boundary);
pub const BODY_ACCENT_ICON: Usage = pair("editor SSO icon", ACCENT_SOFT, GRADIENT_TOP, Size::Boundary);
pub const BODY_STEP_LABEL: Usage = pair(".bknew-cmd-title", STEP_LABEL, GRADIENT_TOP, Size::Normal);
pub const BODY_HOVER: Usage = pair(
  ".link:hover, .id-item:hover, .svc-secondary:hover",
  TEXT_SOFT,
  over(WHITE_A04, GRADIENT_TOP),
  Size::Normal,
);
pub const RECHECK_HOVER: Usage = pair(
  ".svc-recheck:hover",
  TEXT_DIM,
  over(WHITE_A04, GRADIENT_TOP),
  Size::Normal,
);
pub const DNS_WARNING: Usage = pair(".dns-chrome-warn", DNS_WARN, GRADIENT_TOP, Size::Normal);
pub const DNS_WARNING_LINK: Usage = pair(".dns-chrome-warn a", DNS_WARN_LINK, GRADIENT_TOP, Size::Normal);
pub const DNS_WARNING_LINK_HOVER: Usage = pair(
  ".dns-chrome-warn a:hover",
  DNS_WARN_LINK_HOVER,
  GRADIENT_TOP,
  Size::Normal,
);
pub const CHIP: Usage = pair(".chip", TEXT_SOFT, over(WHITE_A05, GRADIENT_TOP), Size::Normal);
pub const NOTE_HEAD: Usage = pair(".note .h", TEXT_SOFT, over(ACCENT_A07, GRADIENT_TOP), Size::Normal);
pub const NOTE_TEXT: Usage = pair(".note .p", MUTED, over(ACCENT_A07, GRADIENT_TOP), Size::Normal);

// Settings rail and editor rail.
pub const NAV_ACTIVE_TEXT: Usage = pair(
  ".settings-nav.active, .id-item.active",
  ACCENT_PALE,
  NAV_ACTIVE,
  Size::Normal,
);
pub const NAV_ACTIVE_SUB: Usage = pair(".id-item.active .pt", FAINT, NAV_ACTIVE, Size::Normal);
pub const ID_ITEM_ICON: Usage = pair(
  ".id-item .ico",
  ACCENT_SOFT,
  over(WHITE_A05, GRADIENT_TOP),
  Size::Boundary,
);
pub const ID_ITEM_ACTIVE_ICON: Usage = pair(
  ".id-item.active .ico",
  ACCENT_SOFT,
  over(ACCENT_A18, NAV_ACTIVE),
  Size::Boundary,
);

// Top banner.
pub const BANNER_TEXT: Usage = pair(
  ".topbanner.info",
  ACCENT_PALE,
  over(ACCENT_A10, GRADIENT_TOP),
  Size::Normal,
);
pub const BANNER_TITLE_TEXT: Usage = pair(
  ".banner-title",
  BANNER_TITLE,
  over(ACCENT_A10, GRADIENT_TOP),
  Size::Normal,
);
pub const BANNER_SUB: Usage = pair(".banner-sub", MUTED, over(ACCENT_A10, GRADIENT_TOP), Size::Normal);

// Footers (`footer`, `.idn-footer`).
pub const FOOTER_LOG: Usage = pair("footer .log", FAINT, FOOTER, Size::Normal);
pub const FOOTER_ERROR: Usage = pair(
  "footer .log.err, .btn-action.danger, .btn.danger",
  RED,
  FOOTER,
  Size::Normal,
);
pub const FOOTER_DANGER_HOVER: Usage = pair(".btn.danger:hover", RED, over(RED_A08, FOOTER), Size::Normal);
pub const GHOST_BUTTON: Usage = pair(".btn-action.ghost", TEXT_DIM, FOOTER, Size::Normal);

// Filled buttons; dark text is measured on the gradient's darker end.
pub const ON_ACCENT_BUTTON: Usage = pair(
  ".btn-action, .id-add-btn, .idn-avatar, .avatar, .banner-icon, .banner-btn, .tray-card .check",
  ON_ACCENT,
  ACCENT_GRAD_TO,
  Size::Normal,
);
pub const ON_AMBER_BUTTON: Usage = pair(".chal-btn", ON_AMBER, AMBER_DEEP, Size::Normal);
pub const DISABLED_BUTTON: Usage = pair(".chal-btn:disabled", GREY, DISABLED_BG, Size::Normal);
pub const ON_GREEN_BUTTON: Usage = pair(".svc-copyall.done, .saved", ON_GREEN, GREEN_DEEP, Size::Normal);
pub const SWITCH_KNOB_OFF: Usage = pair(".switch .knob", WHITE, SWITCH_OFF, Size::Boundary);
pub const SWITCH_KNOB_ON: Usage = pair(".switch.on .knob", WHITE, ACCENT_GRAD_FROM, Size::Boundary);

// Raised controls.
pub const RAISE_SOFT: Usage = pair(".btn-soft", TEXT_SOFT, RAISE, Size::Normal);
pub const RAISE_HOVER_SOFT: Usage = pair(".btn-soft:hover, .iconbtn:hover", TEXT_SOFT, RAISE_HOVER, Size::Normal);
pub const RAISE_DIM: Usage = pair(".iconbtn", TEXT_DIM, RAISE, Size::Normal);
pub const DETECT: Usage = pair(".detect-btn", ACCENT_SOFT, RAISE, Size::Normal);
pub const DETECT_HOVER: Usage = pair(".detect-btn:hover", ACCENT_SOFT, RAISE_HOVER, Size::Normal);

// Cards (`--panel`): the identity, connected, details, challenge, list and update cards.
pub const PANEL_TEXT: Usage = pair(".tile .v, .id-list-nm, .upd-comp", TEXT, PANEL, Size::Normal);
pub const PANEL_HEADING: Usage = pair(".chal-title", TEXT_HEADING, PANEL, Size::Normal);
pub const PANEL_SOFT: Usage = pair(".drow .v", TEXT_SOFT, PANEL, Size::Normal);
pub const PANEL_MUTED: Usage = pair(
  ".drow .k, .sub and .link in a card, .id-list-pt, .upd-ver, .upd-pill.muted, .chal-hint",
  MUTED,
  PANEL,
  Size::Normal,
);
pub const PANEL_HOVER: Usage = pair(".link:hover in a card", TEXT_SOFT, over(WHITE_A04, PANEL), Size::Normal);
pub const LABEL: Usage = pair(".lbl, .tile .k", FAINT, PANEL, Size::Normal);
pub const TILE_IP: Usage = pair(".tile.ip .v", TILE_IP_VALUE, PANEL, Size::Normal);
pub const PANEL_PILL: Usage = pair(".chal-sub", TEXT_PILL, PANEL, Size::Normal);
pub const PANEL_SUBTLE: Usage = pair(".id-empty-txt, .chal-link", TEXT_SUBTLE, PANEL, Size::Normal);
pub const PANEL_DIM: Usage = pair(
  ".chal-link:hover, .update-actions .btn-soft",
  TEXT_DIM,
  PANEL,
  Size::Normal,
);
pub const PANEL_ACCENT_LINK: Usage = pair(".chal-link.accent", ACCENT_SOFT, PANEL, Size::Normal);
pub const PANEL_ACCENT_LINK_HOVER: Usage = pair(".chal-link.accent:hover", ACCENT_LINK_HOVER, PANEL, Size::Normal);
pub const PANEL_SEPARATOR: Usage = pair(".chal-dot", SEPARATOR_DOT, PANEL, Size::Boundary);
pub const PANEL_CHEVRON: Usage = pair(".id-list-chev", HINT, PANEL, Size::Boundary);
pub const OK_TEXT: Usage = pair(
  ".drow .v certificate valid, about check icon",
  GREEN,
  PANEL,
  Size::Normal,
);
pub const UPDATE_READY: Usage = pair("about Update ready", GREEN_LIGHT, PANEL, Size::Normal);
pub const WARN: Usage = pair(".drow .v expiring soon, .upd-pill.run", YELLOW, PANEL, Size::Normal);
pub const ERROR: Usage = pair(
  ".drow .v VPNC script rejected, .chal-err, browser paste error",
  RED,
  PANEL,
  Size::Normal,
);
pub const ROW_HOVER_TEXT: Usage = pair(".id-list-row:hover .id-list-nm", TEXT, ROW_HOVER, Size::Normal);
pub const ROW_HOVER_MUTED: Usage = pair(".id-list-row:hover .id-list-pt", MUTED, ROW_HOVER, Size::Normal);
pub const LIST_BADGE: Usage = pair(
  ".id-list-badge, .upd-ico",
  TEXT_PILL,
  over(WHITE_A05, PANEL),
  Size::Normal,
);
pub const LIST_ICON: Usage = pair(".id-list-ico", ACCENT_SOFT, over(ACCENT_A12, PANEL), Size::Boundary);
pub const CHALLENGE_ICON: Usage = pair(".chal-ico", YELLOW, over(AMBER_A14, PANEL), Size::Boundary);
pub const UPDATE_AVAILABLE: Usage = pair(".upd-pill.avail", ACCENT_PALE, over(ACCENT_A14, PANEL), Size::Normal);
pub const UPDATE_OK: Usage = pair(".upd-pill.ok", GREEN_SOFT, over(GREEN_A14, PANEL), Size::Normal);
pub const UPDATE_FAILED: Usage = pair(".upd-pill.fail", RED, over(RED_A12, PANEL), Size::Normal);

// Fields and field-coloured cards (`--field`).
pub const FIELD_TEXT: Usage = pair(
  ".field, .dd-label, .dd-search, .tray-foot, .gw-name, .pin-card-label, .id-trigger .name, .bknew-ver",
  TEXT,
  FIELD,
  Size::Normal,
);
pub const FIELD_HEADING: Usage = pair(".chal-input, .vault-input", TEXT_HEADING, FIELD, Size::Normal);
pub const FIELD_SOFT: Usage = pair(
  ".bk-status, .svc-secondary, .optin-label",
  TEXT_SOFT,
  FIELD,
  Size::Normal,
);
pub const FIELD_MUTED: Usage = pair(
  ".gw-host, .pin-card-sub, .id-trigger .portal, .copy-btn, .optin-info, gateway ping placeholder",
  MUTED,
  FIELD,
  Size::Normal,
);
pub const FIELD_FAINT: Usage = pair(".optin-help, .bknew-lbl", FAINT, FIELD, Size::Normal);
pub const FIELD_HELP: Usage = pair(".term-note", TEXT_HELP, FIELD, Size::Normal);
pub const FIELD_STEP_LABEL: Usage = pair(".step-label", STEP_LABEL, FIELD, Size::Normal);
pub const FIELD_PLACEHOLDER: Usage = pair("input.field::placeholder, .dd-label.ph", HINT, FIELD, Size::Normal);
pub const UA_PLACEHOLDER: Usage = pair(
  "PIN, MFA and dropdown search placeholders",
  PLACEHOLDER_UA,
  FIELD,
  Size::Normal,
);
pub const FIELD_CHEVRON: Usage = pair(
  ".dd-chev, .pin-card-chev, .id-trigger .dd-chev",
  TEXT_SUBTLE,
  FIELD,
  Size::Boundary,
);
pub const FIELD_OK_ICON: Usage = pair(".copy-btn.done", GREEN, FIELD, Size::Boundary);
pub const FIELD_INFO_HOVER: Usage = pair(".optin-info:hover", ACCENT_SOFT, FIELD, Size::Normal);
pub const COPY_HOVER: Usage = pair(".copy-btn:hover", TEXT_SOFT, over(WHITE_A06, FIELD), Size::Boundary);
pub const PIN_CARD_ICON: Usage = pair(".pin-card-ico", TEXT_PILL, over(WHITE_A05, FIELD), Size::Boundary);
pub const GATEWAY_SELECTED: Usage = pair(".gw-row.sel .gw-name", TEXT, GW_ROW_SELECTED, Size::Normal);
pub const GATEWAY_SELECTED_MUTED: Usage = pair(".gw-row.sel .gw-host", MUTED, GW_ROW_SELECTED, Size::Normal);
pub const PING_FAST: Usage = pair(".gw-ping under 60 ms", GREEN_LIGHT, GW_ROW_SELECTED, Size::Normal);
pub const PING_MEDIUM: Usage = pair(".gw-ping under 120 ms", YELLOW, GW_ROW_SELECTED, Size::Normal);
pub const PING_SLOW: Usage = pair(".gw-ping from 120 ms", RED, GW_ROW_SELECTED, Size::Normal);
pub const TERMINAL_LABEL: Usage = pair(".term-label", TEXT_HELP, over(WHITE_A015, FIELD), Size::Normal);
pub const STEP_NUMBER: Usage = pair(".step-num", STEP_NUM, over(ACCENT_A13, FIELD), Size::Normal);
pub const CODE: Usage = pair(".cmd code, .bknew-cmd code", CODE_TEXT, CODE_BG, Size::Normal);
pub const AVATAR_PLACEHOLDER: Usage = pair("picker placeholder avatar", TEXT_SUBTLE, SWITCH_OFF, Size::Normal);
pub const DEEP_TEXT: Usage = pair(".idn-toggle .t", TEXT_SOFT, SURFACE_DEEP, Size::Normal);
pub const DEEP_SUB: Usage = pair(".idn-toggle .d", FAINT, SURFACE_DEEP, Size::Normal);

// Dropdown and PIN certificate menus (`.dd-menu`, `.pin-menu`).
pub const MENU_OPTION: Usage = pair(".dd-opt-l", MENU_OPTION_TEXT, MENU_BG, Size::Normal);
pub const MENU_SUB: Usage = pair(".dd-opt-s, .dd-empty", TEXT_HELP, MENU_BG, Size::Normal);
pub const MENU_HOVER: Usage = pair(
  ".dd-opt:hover .dd-opt-l",
  MENU_OPTION_TEXT,
  over(WHITE_A05, MENU_BG),
  Size::Normal,
);
pub const MENU_HOVER_SUB: Usage = pair(
  ".dd-opt:hover .dd-opt-s",
  TEXT_HELP,
  over(WHITE_A05, MENU_BG),
  Size::Normal,
);
pub const MENU_SELECTED: Usage = pair(
  ".dd-opt.sel .dd-opt-l",
  MENU_OPTION_TEXT,
  MENU_SELECTED_BG,
  Size::Normal,
);
pub const MENU_SELECTED_SUB: Usage = pair(".dd-opt.sel .dd-opt-s", TEXT_HELP, MENU_SELECTED_BG, Size::Normal);
pub const MENU_CHECK: Usage = pair(".dd-check, PIN option check", ACCENT, MENU_SELECTED_BG, Size::Boundary);
pub const PIN_OPTION: Usage = pair(".pin-opt .pin-card-label", TEXT, MENU_BG, Size::Normal);
pub const PIN_OPTION_SUB: Usage = pair(".pin-opt .pin-card-sub", MUTED, MENU_BG, Size::Normal);
pub const PIN_OPTION_SELECTED_SUB: Usage = pair(".pin-opt.sel .pin-card-sub", MUTED, MENU_SELECTED_BG, Size::Normal);
pub const PIN_OPTION_ICON: Usage = pair(
  ".pin-opt .pin-card-ico",
  TEXT_PILL,
  over(WHITE_A05, MENU_BG),
  Size::Boundary,
);

// Backend screens.
pub const SVC_BADGE_ICON: Usage = pair(".svc-badge", YELLOW, SVC_BADGE_TOP, Size::Boundary);
pub const SVC_ALERT_GLYPH: Usage = pair(".svc-badge .alert glyph", BG_GRAD_TO, YELLOW, Size::Boundary);
pub const STATUS_OK: Usage = pair(".bk-status.ok", GREEN_SOFT, over(GREEN_A07, GRADIENT_TOP), Size::Normal);
pub const STATUS_ERROR: Usage = pair(".bk-status.err", ERR_TEXT, over(RED_A07, GRADIENT_TOP), Size::Normal);
pub const HOT_LABEL: Usage = pair(
  ".bknew-card.hot .bknew-lbl",
  BKNEW_HOT_LABEL,
  over(AMBER_A08, GRADIENT_TOP),
  Size::Normal,
);
pub const HOT_VERSION: Usage = pair(
  ".bknew-card.hot .bknew-ver",
  YELLOW,
  over(AMBER_A08, GRADIENT_TOP),
  Size::Normal,
);

// Vault setup and unlock.
pub const VAULT_BADGE: Usage = pair(".vault-badge", ACCENT_SOFT, VAULT_BADGE_TOP, Size::Boundary);
pub const OPTIN_ON_LABEL: Usage = pair(
  ".vault-optin.on .optin-label",
  TEXT_SOFT,
  over(ACCENT_A06, GRADIENT_TOP),
  Size::Normal,
);
pub const OPTIN_ON_HELP: Usage = pair(
  ".vault-optin.on .optin-help",
  GREEN_SOFT,
  over(ACCENT_A06, GRADIENT_TOP),
  Size::Normal,
);
pub const OPTIN_NOTE: Usage = pair(".optin-note", MUTED, over(WHITE_A025, GRADIENT_TOP), Size::Normal);
pub const RESET_WARN: Usage = pair(
  ".reset-warn .warn-text",
  RESET_WARN_TEXT,
  over(RED_A07, GRADIENT_TOP),
  Size::Normal,
);
pub const RESET_WARN_STRONG: Usage = pair(
  ".reset-warn .warn-text strong",
  RED,
  over(RED_A07, GRADIENT_TOP),
  Size::Normal,
);

// Support cards.
pub const KOFI_TITLE: Usage = pair(".kofi-title on the Ko-fi card", TEXT_HEADING, KOFI_CARD, Size::Normal);
pub const KOFI_SUB: Usage = pair(".kofi-sub on the Ko-fi card", TEXT_PILL, KOFI_CARD, Size::Normal);
pub const KOFI_BUTTON: Usage = pair(".kofi-btn", WHITE, KOFI, Size::Normal);
pub const KOFI_CARD_BUTTON_HOVER: Usage = pair(".kofi-btn:hover", WHITE, KOFI_HOVER, Size::Normal);
pub const REVOLUT_TITLE: Usage = pair(
  ".kofi-title on the Revolut card",
  TEXT_HEADING,
  REVOLUT_CARD,
  Size::Normal,
);
pub const REVOLUT_SUB: Usage = pair(
  ".kofi-sub and .revolut-qr-cap on the Revolut card",
  TEXT_PILL,
  REVOLUT_CARD,
  Size::Normal,
);
pub const REVOLUT_BUTTON: Usage = pair(".revolut-btn", WHITE, REVOLUT, Size::Normal);
pub const REVOLUT_BUTTON_HOVER: Usage = pair(".revolut-btn:hover", WHITE, REVOLUT_HOVER, Size::Normal);
pub const ETH_TITLE: Usage = pair(".kofi-title on the Ethereum card", TEXT_HEADING, ETH_CARD, Size::Normal);
pub const ETH_SUB: Usage = pair(
  ".kofi-sub and .eth-net on the Ethereum card",
  TEXT_PILL,
  ETH_CARD,
  Size::Normal,
);
pub const ETH_ADDRESS: Usage = pair(".eth-addr", ETH_ADDR_TEXT, over(WHITE_A05, ETH_CARD), Size::Normal);
pub const ETH_COPY: Usage = pair(".eth-copy", WHITE, ETH, Size::Normal);
pub const ETH_COPY_HOVER: Usage = pair(".eth-copy:hover", WHITE, ETH_HOVER, Size::Normal);
pub const ETH_COPIED: Usage = pair(".eth-copy.copied", ON_GREEN, GREEN, Size::Normal);
pub const ETH_COPIED_HOVER: Usage = pair(".eth-copy.copied:hover", ON_GREEN, GREEN_HOVER, Size::Normal);

pub const ALL: &[Usage] = &[
  BRAND,
  HEADER_ACCENT,
  HEADER_HINT_ICON,
  WINDOW_BUTTON,
  WINDOW_BUTTON_HOVER,
  CLOSE_HOVER,
  KOFI_BUTTON_HOVER,
  PILL_TEXT,
  DOT_IDLE,
  DOT_BUSY,
  DOT_CONNECTED,
  DOT_FAILED,
  ORB_IDLE,
  ORB_BUSY,
  ORB_CONNECTED,
  ORB_FAILED,
  BODY,
  HEADING,
  HEADING_SMALL,
  BODY_SOFT,
  BODY_MUTED,
  BODY_HELP,
  BODY_FAINT,
  BODY_HINT,
  BODY_SEPARATOR,
  BODY_WARN,
  BODY_ERROR,
  BODY_OK_ICON,
  BODY_ACCENT_ICON,
  BODY_STEP_LABEL,
  BODY_HOVER,
  RECHECK_HOVER,
  DNS_WARNING,
  DNS_WARNING_LINK,
  DNS_WARNING_LINK_HOVER,
  CHIP,
  NOTE_HEAD,
  NOTE_TEXT,
  NAV_ACTIVE_TEXT,
  NAV_ACTIVE_SUB,
  ID_ITEM_ICON,
  ID_ITEM_ACTIVE_ICON,
  BANNER_TEXT,
  BANNER_TITLE_TEXT,
  BANNER_SUB,
  FOOTER_LOG,
  FOOTER_ERROR,
  FOOTER_DANGER_HOVER,
  GHOST_BUTTON,
  ON_ACCENT_BUTTON,
  ON_AMBER_BUTTON,
  DISABLED_BUTTON,
  ON_GREEN_BUTTON,
  SWITCH_KNOB_OFF,
  SWITCH_KNOB_ON,
  RAISE_SOFT,
  RAISE_HOVER_SOFT,
  RAISE_DIM,
  DETECT,
  DETECT_HOVER,
  PANEL_TEXT,
  PANEL_HEADING,
  PANEL_SOFT,
  PANEL_MUTED,
  PANEL_HOVER,
  LABEL,
  TILE_IP,
  PANEL_PILL,
  PANEL_SUBTLE,
  PANEL_DIM,
  PANEL_ACCENT_LINK,
  PANEL_ACCENT_LINK_HOVER,
  PANEL_SEPARATOR,
  PANEL_CHEVRON,
  OK_TEXT,
  UPDATE_READY,
  WARN,
  ERROR,
  ROW_HOVER_TEXT,
  ROW_HOVER_MUTED,
  LIST_BADGE,
  LIST_ICON,
  CHALLENGE_ICON,
  UPDATE_AVAILABLE,
  UPDATE_OK,
  UPDATE_FAILED,
  FIELD_TEXT,
  FIELD_HEADING,
  FIELD_SOFT,
  FIELD_MUTED,
  FIELD_FAINT,
  FIELD_HELP,
  FIELD_STEP_LABEL,
  FIELD_PLACEHOLDER,
  UA_PLACEHOLDER,
  FIELD_CHEVRON,
  FIELD_OK_ICON,
  FIELD_INFO_HOVER,
  COPY_HOVER,
  PIN_CARD_ICON,
  GATEWAY_SELECTED,
  GATEWAY_SELECTED_MUTED,
  PING_FAST,
  PING_MEDIUM,
  PING_SLOW,
  TERMINAL_LABEL,
  STEP_NUMBER,
  CODE,
  AVATAR_PLACEHOLDER,
  DEEP_TEXT,
  DEEP_SUB,
  MENU_OPTION,
  MENU_SUB,
  MENU_HOVER,
  MENU_HOVER_SUB,
  MENU_SELECTED,
  MENU_SELECTED_SUB,
  MENU_CHECK,
  PIN_OPTION,
  PIN_OPTION_SUB,
  PIN_OPTION_SELECTED_SUB,
  PIN_OPTION_ICON,
  SVC_BADGE_ICON,
  SVC_ALERT_GLYPH,
  STATUS_OK,
  STATUS_ERROR,
  HOT_LABEL,
  HOT_VERSION,
  VAULT_BADGE,
  OPTIN_ON_LABEL,
  OPTIN_ON_HELP,
  OPTIN_NOTE,
  RESET_WARN,
  RESET_WARN_STRONG,
  KOFI_TITLE,
  KOFI_SUB,
  KOFI_BUTTON,
  KOFI_CARD_BUTTON_HOVER,
  REVOLUT_TITLE,
  REVOLUT_SUB,
  REVOLUT_BUTTON,
  REVOLUT_BUTTON_HOVER,
  ETH_TITLE,
  ETH_SUB,
  ETH_ADDRESS,
  ETH_COPY,
  ETH_COPY_HOVER,
  ETH_COPIED,
  ETH_COPIED_HOVER,
];

fn luminance(c: Rgba) -> f32 {
  let lin = |v: f32| {
    if v <= 0.04045 {
      v / 12.92
    } else {
      ((v + 0.055) / 1.055).powf(2.4)
    }
  };
  0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG 2.x contrast ratio of two opaque colours.
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
  let (la, lb) = (luminance(a), luminance(b));
  (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

pub const fn minimum(size: Size) -> f32 {
  match size {
    Size::Normal => 4.5,
    Size::Large | Size::Boundary => 3.0,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn contrast_matches_the_design_table() {
    let close = |a: Rgba, b: Rgba, want: f32| (contrast(a, b) - want).abs() < 0.01;
    assert!(close(TEXT, BG, 16.80));
    let [(muted, _), (faint, _), (hint, _), ..] = TEXT_GREYS;
    assert!(close(muted, GRADIENT_TOP, 4.29));
    assert!(close(faint, RAISE, 3.67));
    assert!(close(hint, FIELD, 3.21));
    assert!(close(PLACEHOLDER_UA, PANEL, 7.53));
    assert!((contrast(WHITE, hex(0)) - 21.0).abs() < 1e-3);
  }

  #[test]
  fn usages_are_named_once_listed_once_and_opaque() {
    let mut names: Vec<&str> = ALL.iter().map(|u| u.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), ALL.len());
    for (i, a) in ALL.iter().enumerate() {
      assert!(a.text.a == 1.0 && a.surface.a == 1.0, "{}", a.name);
      let twin = ALL[i + 1..]
        .iter()
        .find(|b| b.text == a.text && b.surface == a.surface && b.size == a.size);
      assert!(
        twin.is_none(),
        "{} and {} are one pair",
        a.name,
        twin.map_or("", |b| b.name)
      );
    }
  }

  #[test]
  fn the_compact_greys_have_the_contrast_that_was_chosen_for_them() {
    let ratios = TEXT_GREYS.map(|(_, compact)| (contrast(compact, GRADIENT_TOP) * 100.0).round() / 100.0);
    assert_eq!(ratios, [6.81, 5.85, 5.10, 7.98, 7.21, 6.20]);
  }

  /// 1.6.1 draws the small `#737a90` help text below 4.5:1 on every surface it uses; the compact design
  /// does not.
  #[test]
  fn the_help_text_pairs_are_below_the_limit_in_the_full_design_only() {
    let [.., (full, compact)] = TEXT_GREYS;
    let help: Vec<&Usage> = ALL.iter().filter(|u| u.text == TEXT_HELP).collect();
    assert_eq!(help.len(), 6);
    for usage in help {
      let minimum = minimum(usage.size);
      assert!(contrast(full, usage.surface) < minimum, "{}", usage.name);
      assert!(contrast(compact, usage.surface) >= minimum, "{}", usage.name);
    }
    for (usage, want) in [(MENU_SUB, 4.03), (BODY_HELP, 3.70), (FIELD_HELP, 4.48)] {
      assert!((contrast(full, usage.surface) - want).abs() < 0.01, "{}", usage.name);
    }
  }

  #[test]
  fn translucent_fills_composite_like_the_browser() {
    assert_eq!(over(hexa(0xffffff, 1.0), BG), WHITE);
    assert_eq!(over(hexa(0xffffff, 0.0), BG), BG);
    let half = over(hexa(0xffffff, 0.5), hex(0));
    assert!((half.r - 0.5).abs() < 1e-6 && half.a == 1.0);
  }

  /// A gradient fill is measured at its end with the least contrast: the lighter end under light
  /// text, the darker end under dark text.
  #[test]
  fn gradient_fills_use_their_worst_end() {
    let l = |c| luminance(c);
    assert!(l(KOFI_CARD) >= l(over(KOFI_CARD_FROM, GRADIENT_TOP)));
    assert!(l(REVOLUT_CARD) >= l(over(REVOLUT_CARD_TO, GRADIENT_TOP)));
    assert!(l(ETH_CARD) >= l(over(ETH_CARD_TO, GRADIENT_TOP)));
    assert!(l(ACCENT_GRAD_TO) <= l(ACCENT_GRAD_FROM));
    assert!(l(AMBER_DEEP) <= l(YELLOW));
    assert!(l(GREEN_DEEP) <= l(GREEN));
    assert!(l(FOOTER) <= l(GRADIENT_TOP));
  }

  /// 1.6.1 links are `--muted`, never `--accent`, and the header dot sits on the pill.
  #[test]
  fn links_and_the_header_dot_use_their_1_6_1_pairs() {
    assert!(ALL.iter().all(|u| u.text != ACCENT || u.size == Size::Boundary));
    for usage in [BODY_MUTED, PANEL_MUTED] {
      assert!(usage.name.contains(".link"), "{}", usage.name);
    }
    assert_eq!(DOT_IDLE.surface, PILL);
  }
}
