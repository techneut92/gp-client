//! The widget gallery: every component of this module in its states, for the capture cases of
//! tests/golden/cases/widgets.toml (one per [`GalleryPage`]) and the headless tests. Sample texts are
//! data.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::ElementExt as _;
use gpui_kit::{
  AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, InteractiveElement, IntoElement, Keystroke,
  Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels, PlatformInput, Render, ScrollHandle,
  SharedString, Size, Styled, Task, WeakEntity, Window, WindowBounds, WindowOptions, div, point, size,
};

use super::button::{Button, Kind};
use super::card::{self, DetailCard, DetailRow, Pill, Status, TermCard, UpdateRow};
use super::challenge::{self, ChallengeCard, GatewayList, GatewayRow, Ping};
use super::confirm::ConfirmButton;
use super::details::{DetailsView, Section};
use super::dropdown::{Choice, Dropdown, DropdownState, Look as DropdownLook};
use super::field::{Field, FieldState, Look as FieldLook};
use super::header::{self, Header, StatusPill, WindowButton, WindowKind};
use super::hero::Hero;
use super::icons::{self, Art, Icon};
use super::language::{self, LanguagePicker};
use super::rail::{Entry, Rail, Tab};
use super::scroll::ScrollArea;
use super::switch::{CheckRow, OptinRow, RowLook, Switch, SwitchRow};
use super::toast;
use crate::theme;
use crate::theme::px;
use crate::theme::tokens::*;

/// The gallery's content size: four columns.
pub const SIZE: Size<f32> = Size {
  width: 1760.0,
  height: 1240.0,
};

/// What the gallery shows besides every control at rest. A page is staged after the first frame, when
/// the triggers have their bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryPage {
  /// Every control at rest.
  Rest,
  /// The Select menu, open below its trigger.
  Select,
  /// The identity picker's menu.
  Identity,
  /// The certificate picker's menu.
  Certificate,
  /// The menu of the dropdown at the window's bottom edge, flipped above its trigger.
  Flipped,
  /// The portal field's context menu, opened with the right mouse button.
  ContextMenu,
  /// The keyboard focus ring: the second dropdown, reached with Tab from the first.
  Focus,
}

impl GalleryPage {
  pub const ALL: [GalleryPage; 7] = [
    GalleryPage::Rest,
    GalleryPage::Select,
    GalleryPage::Identity,
    GalleryPage::Certificate,
    GalleryPage::Flipped,
    GalleryPage::ContextMenu,
    GalleryPage::Focus,
  ];

  /// The name a capture case gives in its `page` field.
  pub fn name(self) -> &'static str {
    match self {
      GalleryPage::Rest => "rest",
      GalleryPage::Select => "select",
      GalleryPage::Identity => "identity",
      GalleryPage::Certificate => "certificate",
      GalleryPage::Flipped => "flipped",
      GalleryPage::ContextMenu => "context-menu",
      GalleryPage::Focus => "focus",
    }
  }

  pub fn from_name(name: &str) -> Option<GalleryPage> {
    GalleryPage::ALL.into_iter().find(|page| page.name() == name)
  }
}

pub struct Gallery {
  page: GalleryPage,
  staged: bool,
  plain: Entity<FieldState>,
  portal: Rc<Cell<Bounds<Pixels>>>,
  mono: Entity<FieldState>,
  leading: Entity<FieldState>,
  pin: Entity<FieldState>,
  vault: Entity<FieldState>,
  challenge: Entity<FieldState>,
  mfa: Entity<FieldState>,
  select: Entity<DropdownState>,
  search: Entity<DropdownState>,
  identity: Entity<DropdownState>,
  nobody: Entity<DropdownState>,
  certificate: Entity<DropdownState>,
  language: Entity<DropdownState>,
  flip: Entity<DropdownState>,
  switch_on: bool,
  optin_on: bool,
  always: bool,
  gateway: Option<SharedString>,
  tab: SharedString,
  scroll: ScrollHandle,
  this: WeakEntity<Gallery>,
}

fn field(window: &mut Window, cx: &mut Context<Gallery>, masked: bool, value: &str) -> Entity<FieldState> {
  let value = value.to_owned();
  cx.new(|cx| FieldState::new(window, cx, |input| input.masked(masked).default_value(value)))
}

impl Gallery {
  pub fn new(page: GalleryPage, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let identities = vec![
      Choice::new("work", "Work").sub("vpn.example.com").icon(Icon::AuthSaml),
      Choice::new("lab", "Lab")
        .sub("lab.example.org")
        .icon(Icon::AuthSmartCard),
    ];
    let certificates = vec![
      Choice::new("piv", "PIV Authentication").sub("9a \u{b7} expires 2027-03-01"),
      Choice::new("sign", "Digital Signature").sub("9c \u{b7} expires 2027-03-01"),
    ];
    let methods = vec![
      Choice::new("auto", "Auto-detect"),
      Choice::new("saml", "SAML / SSO").sub("Browser or built-in window"),
      Choice::new("card", "Smart card"),
    ];
    Self {
      page,
      staged: false,
      plain: field(window, cx, false, "vpn.example.com"),
      portal: Rc::default(),
      mono: field(window, cx, false, "/usr/lib64/opensc-pkcs11.so"),
      leading: field(window, cx, false, ""),
      pin: field(window, cx, true, "123456"),
      vault: field(window, cx, true, ""),
      challenge: field(window, cx, true, ""),
      mfa: field(window, cx, false, "482913"),
      select: cx.new(|cx| DropdownState::new(methods.clone(), Some("saml"), cx)),
      search: cx.new(|cx| DropdownState::new(methods.clone(), None, cx).searchable(window, cx)),
      flip: cx.new(|cx| DropdownState::new(methods, Some("auto"), cx)),
      identity: cx.new(|cx| DropdownState::new(identities, Some("work"), cx)),
      nobody: cx.new(|cx| DropdownState::new(Vec::new(), None, cx)),
      certificate: cx.new(|cx| DropdownState::new(certificates, Some("piv"), cx)),
      language: language::state(Some("en"), window, cx),
      switch_on: true,
      optin_on: true,
      always: true,
      gateway: Some("ams".into()),
      tab: "general".into(),
      scroll: ScrollHandle::new(),
      this: cx.entity().downgrade(),
    }
  }

  /// Opens the gallery at `page` in a window of [`SIZE`], as the capture runner does. GPUI opens the
  /// window on its next turn, when the task resolves. The page is staged after the first frame, so the
  /// capture needs a second one.
  pub fn open(cx: &mut App, page: GalleryPage) -> Task<anyhow::Result<(gpui_kit::AnyWindowHandle, Entity<Gallery>)>> {
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::new(
        point(px(0.), px(0.)),
        size(px(SIZE.width), px(SIZE.height)),
      ))),
      ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
      cx.new(|cx| Gallery::new(page, window, cx))
    })
  }

  /// The dropdown a page opens.
  pub fn menu(&self, page: GalleryPage) -> Option<&Entity<DropdownState>> {
    match page {
      GalleryPage::Select => Some(&self.select),
      GalleryPage::Identity => Some(&self.identity),
      GalleryPage::Certificate => Some(&self.certificate),
      GalleryPage::Flipped => Some(&self.flip),
      GalleryPage::Rest | GalleryPage::ContextMenu | GalleryPage::Focus => None,
    }
  }

  pub fn portal_field(&self) -> &Entity<FieldState> {
    &self.plain
  }

  /// The dropdowns the focus page tabs from and to.
  pub fn focus_pair(&self) -> (&Entity<DropdownState>, &Entity<DropdownState>) {
    (&self.select, &self.search)
  }

  /// Puts the page's state in place as a user would: a menu opened, a right click on the portal field,
  /// or Tab from the first dropdown to the second.
  fn stage(this: Entity<Gallery>, window: &mut Window, cx: &mut App) {
    let gallery = this.read(cx);
    let page = gallery.page;
    let menu = gallery.menu(page).cloned();
    let portal = gallery.portal.get().center();
    let first = gallery.select.read(cx).trigger_focus().clone();
    if let Some(menu) = menu {
      menu.update(cx, |menu, cx| menu.open(window, cx));
      return;
    }
    match page {
      GalleryPage::ContextMenu => {
        window.dispatch_event(
          PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Right,
            position: portal,
            modifiers: Modifiers::none(),
            click_count: 1,
            first_mouse: false,
          }),
          cx,
        );
        window.dispatch_event(
          PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Right,
            position: portal,
            modifiers: Modifiers::none(),
            click_count: 1,
          }),
          cx,
        );
      }
      GalleryPage::Focus => {
        first.focus(window, cx);
        if let Ok(tab) = Keystroke::parse("tab") {
          window.dispatch_keystroke(tab, cx);
        }
      }
      _ => {}
    }
  }

  fn inputs(&self) -> Div {
    let weak = self.weak();
    let pick_tab = move |value: &SharedString, _: &mut Window, cx: &mut App| {
      let value = value.clone();
      let _ = weak.update(cx, |gallery, cx| {
        gallery.tab = value;
        cx.notify();
      });
    };
    column("inputs")
      .child(heading("Fields"))
      .child({
        let portal = self.portal.clone();
        div()
          .on_prepaint(move |bounds, _, _| portal.set(bounds))
          .child(Field::new(&self.plain, "Portal address", HINT))
      })
      .child(Field::new(&self.mono, "Module path", HINT).look(FieldLook::Mono))
      .child(Field::new(&self.leading, "Search", HINT).leading(Icon::AuthAuto))
      .child(Field::new(&self.pin, "Master PIN", HINT).look(FieldLook::Pin))
      .child(Field::new(&self.vault, "Choose a PIN", PLACEHOLDER_UA).look(FieldLook::Vault))
      .child(Field::new(&self.challenge, "Enter PIN", PLACEHOLDER_UA).look(FieldLook::Challenge))
      .child(Field::new(&self.mfa, "Response", PLACEHOLDER_UA).look(FieldLook::Mfa))
      .child(heading("Dropdowns"))
      .child(Dropdown::new("g-select", &self.select, "Select"))
      .child(Dropdown::new("g-search", &self.search, "Select").search_texts("Search", "No matches"))
      .child(Dropdown::new("g-identity", &self.identity, "No identity").look(DropdownLook::Identity))
      .child(
        Dropdown::new("g-nobody", &self.nobody, "No identity")
          .placeholder_sub("Add one to connect")
          .look(DropdownLook::Identity),
      )
      .child(Dropdown::new("g-certificate", &self.certificate, "No certificate").look(DropdownLook::Certificate))
      .child(LanguagePicker::new(&self.language))
      .child(heading("Rail and details"))
      .child(
        row()
          .h(px(260.))
          .items_start()
          .child(Rail::new(
            "g-rail",
            vec![
              Entry::Tab(Tab::new("general", "General", Icon::Gear)),
              Entry::Tab(Tab::new("connection", "Connection", Icon::Wifi)),
              Entry::Divider,
              Entry::Tab(Tab::new("about", "About", Icon::Info).badge(true)),
            ],
            self.tab.clone(),
            pick_tab,
          ))
          .child(div().flex_1().h_full().child(DetailsView::new(
            "g-details",
            "Back",
            vec![
              Section::new(
                "Tunnel",
                vec![DetailRow::new("Interface", "tun0"), DetailRow::new("MTU", "1400")],
              ),
              Section::new("DNS", vec![DetailRow::new("Servers", "10.0.0.53")]),
            ],
            |_, _| {},
          ))),
      )
  }

  fn toggles(&self) -> Div {
    let weak = self.weak();
    let on = self.switch_on;
    let set = move |f: fn(&mut Gallery, bool)| {
      let weak = weak.clone();
      move |value: bool, _: &mut Window, cx: &mut App| {
        let _ = weak.update(cx, |gallery, cx| {
          f(gallery, value);
          cx.notify();
        });
      }
    };
    div()
      .flex()
      .flex_col()
      .gap(px(10.))
      .child(
        div()
          .flex()
          .gap(px(14.))
          .child(Switch::new("g-switch", on, "Switch").on_toggle(set(|g, v| g.switch_on = v)))
          .child(Switch::new("g-switch-off", false, "Off"))
          .child(Switch::new("g-switch-disabled", true, "Disabled").disabled(true)),
      )
      .child(SwitchRow::new(Switch::new("g-row-item", true, "Item"), "Start minimized").desc("Open to the tray"))
      .child(
        SwitchRow::new(Switch::new("g-row-card", false, "Card"), "Store certificate")
          .desc("Off asks you to pick it at connect")
          .look(RowLook::Card),
      )
      .child(
        OptinRow::new(
          Switch::new("g-optin", self.optin_on, "Unlock automatically").on_toggle(set(|g, v| g.optin_on = v)),
          "Unlock automatically",
          "Uses the system keyring",
        )
        .on(self.optin_on)
        .info("About automatic unlock", std::rc::Rc::new(|_, _| {})),
      )
      .child(
        OptinRow::new(
          Switch::new("g-optin-off", false, "Unavailable"),
          "Unlock automatically",
          "No keyring found",
        )
        .disabled(true),
      )
      .child(CheckRow::new("g-always", self.always, "Always use this gateway").on_toggle(set(|g, v| g.always = v)))
  }

  fn buttons(&self) -> Div {
    column("buttons")
      .child(heading("Toggles"))
      .child(self.toggles())
      .child(heading("Buttons"))
      .child(Button::new("g-action", Kind::Action).label("Connect"))
      .child(
        row()
          .child(Button::new("g-auto", Kind::Action).label("+ Add identity").auto())
          .child(Button::new("g-compact", Kind::Action).label("Update all").compact()),
      )
      .child(Button::new("g-ghost", Kind::Ghost).label("Cancel"))
      .child(Button::new("g-danger", Kind::Danger).label("Disconnect"))
      .child(Button::new("g-challenge", Kind::Challenge).label("Unlock & connect"))
      .child(
        Button::new("g-challenge-off", Kind::Challenge)
          .label("Verify & connect")
          .disabled(true),
      )
      .child(
        Button::new("g-busy", Kind::Challenge)
          .label("Verify & connect")
          .busy(true),
      )
      .child(Button::new("g-action-off", Kind::Action).label("Import").disabled(true))
      .child(
        row()
          .child(Button::new("g-outline-danger", Kind::OutlineDanger).label("Delete"))
          .child(Button::new("g-soft", Kind::Soft).label("Browse"))
          .child(Button::new("g-outline", Kind::Outline).label("Check again"))
          .child(
            Button::new("g-icon", Kind::Icon)
              .icon(Icon::Refresh, 15., 1.8)
              .tooltip("Rescan token"),
          ),
      )
      .child(
        row()
          .child(
            Button::new("g-detect", Kind::Detect)
              .icon(Icon::AuthAuto, 14., 1.9)
              .label("Detect"),
          )
          .child(Button::new("g-link", Kind::Link).label("Forgot PIN?"))
          .child(Button::new("g-banner", Kind::Banner).label("Update"))
          .child(ConfirmButton::new(
            "g-confirm",
            Kind::OutlineDanger,
            "Delete",
            "Click again to delete",
            |_, _| {},
          )),
      )
      .child(
        Button::new("g-secondary", Kind::Secondary)
          .icon(Icon::Copy, 16., 2.0)
          .label("Copy all commands"),
      )
      .child(
        Button::new("g-secondary-done", Kind::Secondary)
          .icon(Icon::Check, 16., 2.0)
          .label("Copied to clipboard")
          .done(true),
      )
  }

  fn challenge(&self, window: &Window) -> Div {
    let weak = self.weak();
    let pick_gateway = move |value: &SharedString, _: &mut Window, cx: &mut App| {
      let value = value.clone();
      let _ = weak.update(cx, |gallery, cx| {
        gallery.gateway = Some(value);
        cx.notify();
      });
    };
    let gateways = vec![
      GatewayRow::new("auto", "Automatic", "Try each gateway until one connects"),
      GatewayRow::new("ams", "Amsterdam", "gw-ams.example.com").ping(Ping::Ms(18)),
      GatewayRow::new("fra", "Frankfurt", "gw-fra.example.com").ping(Ping::Ms(94)),
      GatewayRow::new("nyc", "New York", "gw-nyc.example.com").ping(Ping::Ms(212)),
      GatewayRow::new("sgp", "Singapore", "gw-sgp.example.com").ping(Ping::Pending),
      GatewayRow::new("old", "Legacy", "gw-old.example.com").ping(Ping::Failed),
    ];
    column("challenge")
      .child(heading("Header"))
      .child(
        Header::new()
          .left(header::brand("GP", "Client"))
          .child(StatusPill::new("Connected", GREEN, true))
          .child(
            div()
              .flex()
              .gap(px(2.))
              .child(WindowButton::new("g-kofi", Icon::Kofi, 16., 1.8, "Support on Ko-fi").kind(WindowKind::Kofi))
              .child(WindowButton::new("g-gear", Icon::Gear, 16., 1.6, "Advanced settings").badge(true))
              .child(WindowButton::new("g-min", Icon::Minus, 14., 2.0, "Minimize"))
              .child(WindowButton::new("g-close", Icon::Close, 13., 2.2, "Close").kind(WindowKind::Close)),
          ),
      )
      .child(heading("Hero"))
      .child(
        row()
          .child(Hero::new(2, "Connected").sub("00:12:41").compact(true))
          .child(
            Hero::new(1, "Connecting")
              .sub("Establishing secure tunnel")
              .compact(true),
          ),
      )
      .child(heading("Art"))
      .child(
        row()
          .child(
            div()
              .w(px(120.))
              .h(px(36.))
              .child(icons::art(Art::KofiButton, window).size_full()),
          )
          .child(div().size(px(64.)).child(icons::art(Art::EthQr, window).size_full()))
          .child(toast::pill("Saved")),
      )
      .child(heading("Challenge"))
      .child(
        ChallengeCard::new("g-chal", Icon::GlobeGateway, "Select a gateway")
          .sub("The portal for Work offers several gateways")
          .child(GatewayList::new(
            "g-gateways",
            gateways,
            self.gateway.clone(),
            pick_gateway,
          ))
          .child(
            div()
              .mt(px(10.))
              .child(CheckRow::new("g-always-2", self.always, "Always use this gateway")),
          )
          .child(
            div()
              .mt(px(16.))
              .child(Button::new("g-continue", Kind::Challenge).label("Continue")),
          )
          .child(challenge::error("Incorrect PIN"))
          .child(challenge::links(vec![
            challenge::Link::new("g-link-a", "Use password")
              .accent(true)
              .into_any_element(),
            challenge::Link::new("g-link-b", "Cancel").into_any_element(),
          ])),
      )
      .child(
        div()
          .mt_auto()
          .flex()
          .flex_col()
          .gap(px(12.))
          .child(heading("At the window edge"))
          .child(Dropdown::new("g-flip", &self.flip, "Select")),
      )
  }

  fn cards(&self) -> Div {
    column("cards")
      .child(heading("Cards"))
      .child(card::card().child(card::label("Identity")).child(DetailCard::new(vec![
        DetailRow::new("Portal", "vpn.example.com"),
        DetailRow::new("Auth", "SAML / SSO"),
        DetailRow::new("Expires", "2027-03-01").color(GREEN),
      ])))
      .child(
        row()
          .child(card::tile("Your IP", "10.20.30.40", TILE_IP_VALUE))
          .child(card::tile("Interface", "tun0", TEXT)),
      )
      .child(
        row()
          .child(card::chip("IPv4 only"))
          .child(card::chip("Split tunnel"))
          .child(card::formlog("Wrong PIN", true)),
      )
      .child(card::note(
        "Why a PIN?",
        "It encrypts the identities stored on this computer.",
      ))
      .child(
        TermCard::new("install \u{b7} bash")
          .child(card::term_step(
            1,
            "Install the backend",
            "sudo dnf install gpservice",
            "Copy",
            false,
          ))
          .child(card::term_step(
            2,
            "Start it",
            "sudo systemctl enable --now gpservice",
            "Copy",
            true,
          ))
          .child(card::term_note("Reopen GP Client after it finishes.")),
      )
      .child(
        div()
          .bg(PANEL)
          .border_1()
          .border_color(WHITE_A06)
          .rounded(px(RADIUS))
          .child(
            UpdateRow::new("g-upd-app", Icon::Shield, "GP Client (app)", "v2.0.0")
              .pill(Pill::Available, "v2.0.1 available"),
          )
          .child(
            UpdateRow::new("g-upd-backend", Icon::Backend, "Backend service", "v1.7.0")
              .spinning(true)
              .pill(Pill::Running, "Updating")
              .last(true),
          ),
      )
      .child(card::status_box("Backend installed.", Status::Ok))
      .child(card::status_box("The install failed.", Status::Error))
  }

  fn weak(&self) -> WeakEntity<Gallery> {
    self.this.clone()
  }
}

fn column(name: &'static str) -> Div {
  div()
    .debug_selector(move || format!("gallery-{name}"))
    .flex_1()
    .min_w_0()
    .flex()
    .flex_col()
    .gap(px(12.))
}

fn row() -> Div {
  div().flex().items_center().gap(px(10.))
}

fn heading(text: &'static str) -> AnyElement {
  card::label(text).mt(px(6.)).mb_0().into_any_element()
}

impl Render for Gallery {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    if !self.staged {
      self.staged = true;
      let this = cx.entity();
      window.defer(cx, move |window, cx| Gallery::stage(this, window, cx));
    }
    theme::text_root(div().size_full().bg(BG)).child(
      ScrollArea::new("gallery", &self.scroll).child(
        div()
          .debug_selector(|| "gallery-content".into())
          .w_full()
          .min_h(px(SIZE.height))
          .flex()
          .gap(px(24.))
          .p(px(24.))
          .child(self.inputs())
          .child(self.buttons())
          .child(self.challenge(window))
          .child(self.cards()),
      ),
    )
  }
}
