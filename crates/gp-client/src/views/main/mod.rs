//! The main window (ui-main, design 1.18 and 5.1): the header, one screen chosen by the app
//! snapshot (boot, gpgui import, backend missing or too old, backend too new, setup, lock or
//! unlocked) and, unlocked, the action footer. What it shows comes from the store, which also runs the
//! calls whose replies it shows; the view keeps its fields and menus, form checks and the smart-card
//! chip scan.

mod backend;
mod header;
mod prompt;
mod status;
mod vault;

#[cfg(all(test, feature = "capture"))]
mod tests;

use std::mem::{Discriminant, discriminant};

use gp_client_core::CertInfo;
use gp_client_core::identity::AuthMethod;
use gp_client_core::session::snapshot::{AppSnapshot, Challenge, IdentitySummary};
use gp_client_core::system::BackendGate;
use gpui_kit::base::Button as BaseButton;
use gpui_kit::base::input::InputEvent;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, AnyView, App, AppContext as _, Context, ElementId, Entity, InteractiveElement, IntoElement,
  ParentElement, Point, Render, RenderOnce, Rgba, ScrollHandle, SharedString, Styled, Subscription, Task, Window, div,
};
use zeroize::Zeroizing;

use crate::i18n;
use crate::store::{self, Store, Typed};
use crate::theme::tokens::{MUTED, WHITE_A04};
use crate::theme::{control_line_height, px, text_px};
use crate::widgets::dropdown::{DropdownEvent, DropdownState};
use crate::widgets::field::{self, FieldState};
use crate::widgets::language;
use crate::widgets::{Mark as _, focus_handle, focus_ring, keyboard_focused};
use crate::windows::Surface;

/// The surface's view inside its window frame.
pub(crate) fn view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
  Some(cx.new(|cx| MainView::new(window, cx)).into())
}

/// A view method a widget handler runs.
type Action = fn(&mut MainView, &mut Window, &mut Context<MainView>);

/// An empty value, as 1.6.1's chips and tiles showed it.
const DASH: &str = "-";

/// What the main window shows, in 1.6.1's startup order (ui-main 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
  /// Before the backend gate is read, and while a remembered PIN is tried: the header alone.
  Boot,
  Import,
  Backend {
    outdated: bool,
  },
  BackendUntrusted,
  BackendTooNew,
  Setup,
  Lock,
  Unlocked,
}

fn screen(app: &AppSnapshot) -> Screen {
  if app.import.available {
    return Screen::Import;
  }
  match app.system.gate {
    None => Screen::Boot,
    Some(BackendGate::TooNew) => Screen::BackendTooNew,
    Some(BackendGate::Missing) => Screen::Backend { outdated: false },
    Some(BackendGate::Untrusted) => Screen::BackendUntrusted,
    Some(BackendGate::TooOld) => Screen::Backend { outdated: true },
    Some(BackendGate::Ok) if !app.vault.exists => Screen::Setup,
    Some(BackendGate::Ok) if app.vault.unlocked => Screen::Unlocked,
    Some(BackendGate::Ok) if app.vault.unlocking => Screen::Boot,
    Some(BackendGate::Ok) => Screen::Lock,
  }
}

/// A field whose text the store keeps across window re-creation (1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Secret {
  Lock,
  Setup,
  Confirm,
  Pin,
  Mfa,
  GatewayPassword,
  Paste,
}

impl Secret {
  const ALL: [Secret; 7] = [
    Secret::Lock,
    Secret::Setup,
    Secret::Confirm,
    Secret::Pin,
    Secret::Mfa,
    Secret::GatewayPassword,
    Secret::Paste,
  ];

  fn typed(self, typed: &Typed) -> &Zeroizing<String> {
    match self {
      Secret::Lock => &typed.lock_pin,
      Secret::Setup => &typed.setup_pin,
      Secret::Confirm => &typed.setup_confirm,
      Secret::Pin => &typed.pin,
      Secret::Mfa => &typed.mfa,
      Secret::GatewayPassword => &typed.gateway_password,
      Secret::Paste => &typed.browser_paste,
    }
  }

  fn typed_mut(self, typed: &mut Typed) -> &mut Zeroizing<String> {
    match self {
      Secret::Lock => &mut typed.lock_pin,
      Secret::Setup => &mut typed.setup_pin,
      Secret::Confirm => &mut typed.setup_confirm,
      Secret::Pin => &mut typed.pin,
      Secret::Mfa => &mut typed.mfa,
      Secret::GatewayPassword => &mut typed.gateway_password,
      Secret::Paste => &mut typed.browser_paste,
    }
  }

  /// The MFA response and the pasted link show their text (5.1, 1.18).
  fn masked(self) -> bool {
    !matches!(self, Secret::Mfa | Secret::Paste)
  }

  /// The setup PINs and the PIN challenge take 63 characters (C9).
  fn max_chars(self) -> Option<usize> {
    matches!(self, Secret::Setup | Secret::Confirm | Secret::Pin).then_some(63)
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupError {
  TooShort,
  Mismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PinError {
  PickCert,
  Enter,
}

/// A status box under a gate screen's main button: the text and its tone.
#[derive(Debug, Clone, PartialEq)]
struct StatusLine {
  text: String,
  tone: crate::widgets::card::Status,
}

/// The certificate of the selected smart-card identity, as the chips show it (ui-main 7.3).
struct Chips {
  identity: IdentitySummary,
  /// `None` while the token is read; then the certificate, or `None` when it is not present.
  found: Option<Option<CertInfo>>,
  _scan: Option<Task<()>>,
}

/// What the view checks and shows by itself.
#[derive(Default)]
struct Local {
  setup_error: Option<SetupError>,
  pin_error: Option<PinError>,
  /// Connect without an identity (ui-main 6.5 E6).
  no_identity: bool,
  /// A pick in the identity picker until the config names it (Q24).
  picked: Option<String>,
  copied_all: bool,
  copied_reset: Option<Task<()>>,
  chips: Option<Chips>,
}

/// What the store showed last, for the edges the view acts on.
#[derive(Default)]
struct Seen {
  identity: Option<IdentitySummary>,
  kind: u8,
  pin: bool,
  mfa: Option<(u64, u64)>,
  question: Option<Discriminant<Challenge>>,
}

pub(crate) struct MainView {
  store: Entity<Store>,
  fields: Vec<Entity<FieldState>>,
  username: Entity<FieldState>,
  identity: Entity<DropdownState>,
  certificate: Entity<DropdownState>,
  system_type: Entity<DropdownState>,
  language: Entity<DropdownState>,
  scroll: ScrollHandle,
  local: Local,
  seen: Seen,
  _subscriptions: Vec<Subscription>,
}

impl MainView {
  fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let store = store::entity(cx);
    let mut subscriptions = Vec::new();
    let fields = Secret::ALL
      .iter()
      .map(|&secret| {
        let value = secret.typed(&store.read(cx).ui.typed).to_string();
        let field = cx.new(|cx| {
          FieldState::new(window, cx, |input| {
            let input = input.masked(secret.masked()).default_value(value);
            match secret.max_chars() {
              Some(max) => input.validate(field::max_chars(max)),
              None => input,
            }
          })
        });
        let input = field.read(cx).input().clone();
        subscriptions.push(cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
          if let InputEvent::Change = event {
            let value = input.read(cx).value().to_string();
            if secret.typed(&this.store.read(cx).ui.typed).as_str() == value {
              return;
            }
            // Typing clears the error its form shows.
            this.store.update(cx, |store, _| {
              *secret.typed_mut(&mut store.ui.typed) = Zeroizing::new(value);
              if secret == Secret::Lock {
                store.ui.vault.error = None;
              }
            });
            if secret == Secret::Pin {
              this.local.pin_error = None;
            }
            cx.notify();
          }
        }));
        field
      })
      .collect::<Vec<_>>();
    let username = cx.new(|cx| FieldState::new(window, cx, |input| input));
    let input = username.read(cx).input().clone();
    subscriptions.push(cx.subscribe_in(&input, window, |this, input, event, _, cx| {
      if let InputEvent::Change = event {
        let value = input.read(cx).value().to_string();
        this.store.update(cx, |store, _| store.ui.prompt.username = Some(value));
        cx.notify();
      }
    }));

    let identity = cx.new(|cx| DropdownState::new(Vec::new(), None, cx));
    subscriptions.push(cx.subscribe(&identity, |this, _, event: &DropdownEvent, cx| {
      let DropdownEvent::Changed(name) = event;
      this.pick_identity(name.to_string(), cx);
    }));
    let certificate = cx.new(|cx| DropdownState::new(Vec::new(), None, cx));
    subscriptions.push(cx.subscribe(&certificate, |this, _, event: &DropdownEvent, cx| {
      let DropdownEvent::Changed(uri) = event;
      let uri = uri.to_string();
      this
        .store
        .update(cx, |store, _| store.ui.prompt.certificate = Some(uri));
      this.local.pin_error = None;
      cx.notify();
    }));
    let system_type = cx.new(|cx| DropdownState::new(Vec::new(), None, cx));
    subscriptions.push(cx.subscribe(&system_type, |this, _, event: &DropdownEvent, cx| {
      let DropdownEvent::Changed(kind) = event;
      let kind = backend::kind_of(kind);
      this.store.update(cx, |store, _| store.ui.install_kind = kind);
      cx.notify();
    }));
    let configured = store.read(cx).app.config.locale.clone();
    let language = language::state(configured.as_deref(), window, cx);
    subscriptions.push(cx.subscribe(&language, |_, _, event: &DropdownEvent, cx| {
      let DropdownEvent::Changed(value) = event;
      store::core(cx).set_locale(language::choice_of(value));
    }));

    subscriptions.push(cx.observe_in(&store, window, |this, _, window, cx| this.on_store(window, cx)));
    subscriptions.push(cx.on_release(|this, cx| {
      if this.store.read(cx).ui.main_route == store::MainRoute::Details
        && let Some(core) = store::try_core(cx)
      {
        core.set_details_open(false);
      }
    }));

    let mut view = Self {
      store,
      fields,
      username,
      identity,
      certificate,
      system_type,
      language,
      scroll: ScrollHandle::new(),
      local: Local::default(),
      seen: Seen::default(),
      _subscriptions: subscriptions,
    };
    view.install_submits(cx);
    if view.store.read(cx).ui.main_route == store::MainRoute::Details
      && let Some(core) = store::try_core(cx)
    {
      core.set_details_open(true);
    }
    view.on_store(window, cx);
    view
  }

  fn field(&self, secret: Secret) -> &Entity<FieldState> {
    &self.fields[secret as usize]
  }

  /// What Enter does in each field (ui-main 14, 1.18).
  fn install_submits(&self, cx: &mut Context<Self>) {
    let submits: [(Secret, Action); 6] = [
      (Secret::Lock, Self::unlock),
      (Secret::Setup, Self::create_vault),
      (Secret::Confirm, Self::create_vault),
      (Secret::Pin, Self::submit_pin),
      (Secret::Mfa, Self::submit_mfa),
      (Secret::Paste, Self::submit_paste),
    ];
    for (secret, submit) in submits {
      let handler = self.act(cx, submit);
      self
        .field(secret)
        .update(cx, |field, _| field.set_on_submit(Some(handler)));
    }
    let handler = self.act(cx, Self::submit_gateway_password);
    self
      .field(Secret::GatewayPassword)
      .update(cx, |field, _| field.set_on_submit(Some(handler.clone())));
    self.username.update(cx, |field, _| field.set_on_submit(Some(handler)));
  }

  /// A widget handler that runs `f` on this view.
  fn act(
    &self,
    cx: &Context<Self>,
    f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
  ) -> crate::widgets::Handler {
    let this = cx.entity().downgrade();
    std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
      let _ = this.update(cx, |this, cx| f(this, window, cx));
    })
  }

  fn secret(&self, secret: Secret, cx: &App) -> Zeroizing<String> {
    Zeroizing::new(secret.typed(&self.store.read(cx).ui.typed).to_string())
  }

  /// Clears a field and its stored text, as a submit does (1.5), after the field has handled its Enter.
  fn clear(&self, secret: Secret, window: &mut Window, cx: &mut Context<Self>) {
    cx.defer_in(window, move |this, window, cx| {
      this.store.update(cx, |store, _| {
        *secret.typed_mut(&mut store.ui.typed) = Zeroizing::default();
      });
      set_value(this.field(secret), "", window, cx);
    });
  }

  /// The identity the picker shows: the pick, else the configured one, else the first (Q24).
  fn selected<'a>(&self, app: &'a AppSnapshot) -> Option<&'a IdentitySummary> {
    let wanted = self.local.picked.as_deref().or(app.config.selected_identity.as_deref());
    wanted
      .and_then(|name| app.identities.iter().find(|i| i.name == name))
      .or_else(|| app.identities.first())
  }

  fn pick_identity(&mut self, name: String, cx: &mut Context<Self>) {
    store::core(cx).select(&name);
    self.local.picked = Some(name);
    self.local.no_identity = false;
    self.scan_chips(true, cx);
    cx.notify();
  }

  /// Follows the store: fields it cleared, the identity the config names, the chips to read again
  /// (Q25) and the MFA prompt to focus (5.1).
  fn on_store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    for secret in Secret::ALL {
      let empty = secret.typed(&self.store.read(cx).ui.typed).is_empty();
      if empty && !self.field(secret).read(cx).value(cx).is_empty() {
        set_value(self.field(secret), "", window, cx);
      }
    }
    let username = self.gateway_username(cx);
    if self.username.read(cx).value(cx).as_ref() != username {
      set_value(&self.username, &username, window, cx);
    }

    let store = self.store.read(cx);
    let (conn, app) = (&store.conn, &store.app);
    if self.local.picked.is_some() && self.local.picked == app.config.selected_identity {
      self.local.picked = None;
    }
    let identity = if screen(app) == Screen::Unlocked {
      self.selected(app).cloned()
    } else {
      None
    };
    let kind = conn.kind();
    let pin = matches!(conn.challenge, Some(Challenge::Pin { .. }));
    let mfa = match &conn.challenge {
      Some(Challenge::Mfa { prompt_id, .. }) => Some((conn.seq, *prompt_id)),
      _ => None,
    };
    // The token may have come or gone during a connection or a PIN prompt (Q25).
    let reread = (kind == 2 && self.seen.kind != 2) || (self.seen.pin && !pin);
    let rescan = reread || identity != self.seen.identity;
    let refocus = mfa.is_some() && mfa != self.seen.mfa;
    let question = conn.challenge.as_ref().map(discriminant);
    // It is in sight, however far the page before it was scrolled.
    if question.is_some() && question != self.seen.question {
      self.scroll.set_offset(Point::default());
    }
    // The card of the identity went in after all.
    let chosen = self.local.pin_error == Some(PinError::PickCert)
      && store.ui.prompt.chosen_cert(conn.challenge.as_ref()).is_some();
    if !pin || chosen {
      self.local.pin_error = None;
    }
    if kind != 0 && kind != 3 {
      self.local.no_identity = false;
    }
    self.seen = Seen {
      identity,
      kind,
      pin,
      mfa,
      question,
    };
    if rescan {
      self.scan_chips(reread, cx);
    }
    if refocus {
      let field = self.field(Secret::Mfa).clone();
      cx.defer_in(window, move |_, window, cx| {
        field.update(cx, |field, cx| field.focus(window, cx))
      });
    }
    cx.notify();
  }

  /// The gateway sign-in username: what the user typed, else the identity's (3.7).
  fn gateway_username(&self, cx: &App) -> String {
    let store = self.store.read(cx);
    store.ui.prompt.username.clone().unwrap_or_else(|| {
      store
        .conn
        .identity
        .as_ref()
        .and_then(|name| store.app.identities.iter().find(|i| &i.name == name))
        .map(|i| i.username.clone())
        .unwrap_or_default()
    })
  }

  /// Reads the selected smart-card identity's certificate from its token, unless the chips already
  /// show it and `force` is off.
  fn scan_chips(&mut self, force: bool, cx: &mut Context<Self>) {
    let identity = {
      let app = &self.store.read(cx).app;
      self.selected(app).cloned()
    };
    let Some(identity) = identity.filter(|i| i.auth_method == AuthMethod::SmartCard && i.smart_card.is_some()) else {
      self.local.chips = None;
      return;
    };
    let same = self
      .local
      .chips
      .as_ref()
      .is_some_and(|chips| chips.identity == identity);
    if same && !force {
      return;
    }
    let Some(card) = identity.smart_card.clone() else {
      return;
    };
    let Some(core) = store::try_core(cx) else {
      self.local.chips = Some(Chips {
        identity,
        found: Some(None),
        _scan: None,
      });
      return;
    };
    let answer = core.scan_certs(&card.module_path);
    let scan = cx.spawn(async move |this, cx| {
      let certs = answer.await.unwrap_or_default();
      let found = certs
        .into_iter()
        .find(|c| c.id == card.cert_id && c.manufacturer == card.cert_manufacturer);
      let _ = this.update(cx, |this, cx| {
        if let Some(chips) = this.local.chips.as_mut() {
          chips.found = Some(found);
        }
        cx.notify();
      });
    });
    self.local.chips = Some(Chips {
      identity,
      found: None,
      _scan: Some(scan),
    });
  }
}

impl Render for MainView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let low = Surface::Main.is_cut(window);
    let (conn, app) = {
      let store = self.store.read(cx);
      (store.conn.clone(), store.app.clone())
    };
    self.sync_language(&app, cx);
    let screen = screen(&app);
    let header = self.header(screen, &conn, &app, cx);
    let body = match screen {
      Screen::Boot => div().into_any_element(),
      Screen::Import => self.import(&app, cx),
      Screen::Backend { outdated } => self.backend(outdated, &app, cx),
      Screen::BackendUntrusted => self.untrusted(cx),
      Screen::BackendTooNew => self.too_new(&app, cx),
      Screen::Setup => self.setup(&app, cx),
      Screen::Lock => self.lock(&app, cx),
      Screen::Unlocked => self.unlocked(&conn, &app, low, cx),
    };
    let footer = (screen == Screen::Unlocked).then(|| self.footer(&conn, &app, cx));
    div()
      .size_full()
      .flex()
      .flex_col()
      .child(header)
      .child(
        div()
          .debug_selector(|| "page".into())
          .flex_1()
          .min_h_0()
          .w_full()
          // Nothing of a page may lie over the footer, whose button ends the connection. In a window of full height
          // the light of the orb reaches into the header.
          .when(low, |page| page.overflow_hidden())
          .child(body),
      )
      .children(footer)
  }
}

impl MainView {
  /// The language pickers show the configured language, also after settings changed it.
  fn sync_language(&self, app: &AppSnapshot, cx: &mut Context<Self>) {
    let want = language::value_of(&i18n::choice(app.config.locale.as_deref()));
    self.language.update(cx, |state, cx| {
      if state.selected_value().as_ref() != Some(&want) {
        state.select(Some(&want), cx);
      }
    });
  }
}

/// A `.link` row of 1.6.1 with a glyph: Manage identities and Re-check. The glyphs follow the
/// label's hover colour through the group named by `id`.
#[derive(IntoElement)]
struct IconLink {
  id: &'static str,
  label: SharedString,
  leading: AnyElement,
  trailing: Option<AnyElement>,
  full: bool,
  pad: (f32, f32),
  gap: f32,
  hover: Rgba,
  on_click: crate::widgets::Handler,
}

impl RenderOnce for IconLink {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let id = ElementId::from(self.id);
    let focus = focus_handle(&id, window, cx);
    let ring = keyboard_focused(&focus, window);
    let selector = format!("button-{}", self.id);
    let hover = self.hover;
    let on_click = self.on_click;
    BaseButton::new(id)
      .track_focus(&focus)
      .accessibility_label(self.label.clone())
      .mark(selector)
      .group(self.id)
      .relative()
      .when(self.full, |this| this.w_full().justify_start())
      .px(px(self.pad.0))
      .py(px(self.pad.1))
      .gap(px(self.gap))
      .rounded(px(8.))
      .text_size(text_px(12.5))
      .line_height(control_line_height(12.5))
      .text_color(MUTED)
      .cursor_pointer()
      .hover(move |s| s.bg(WHITE_A04).text_color(hover))
      .on_click(move |_, window, cx| on_click(window, cx))
      .child(self.leading)
      .child(self.label)
      .children(self.trailing.map(|t| div().ml_auto().child(t)))
      .when(ring, |this| this.child(focus_ring(8.0, 0.0)))
  }
}

fn set_value(field: &Entity<FieldState>, value: &str, window: &mut Window, cx: &mut App) {
  let value = value.to_owned();
  field.update(cx, |field, cx| field.set_value(value, window, cx));
}

/// A value, or [`DASH`] when it is empty.
fn or_dash(value: &str) -> String {
  if value.trim().is_empty() {
    DASH.to_owned()
  } else {
    value.to_owned()
  }
}

/// `HH:MM:SS` since `established_at` (Unix ms), hours not capped (ui-main 6.2, Q23).
fn elapsed(established_at: u64, now_ms: u64) -> String {
  let secs = now_ms.saturating_sub(established_at) / 1000;
  format!("{:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn days_of(date: &str) -> Option<i64> {
  let mut parts = date.trim().splitn(3, '-').map(str::parse::<i64>);
  let (y, m, d) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
  if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
    return None;
  }
  let y = if m <= 2 { y - 1 } else { y };
  let era = y.div_euclid(400);
  let yoe = y - era * 400;
  let mp = (m + 9) % 12;
  let doy = (153 * mp + 2) / 5 + d - 1;
  let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  Some(era * 146_097 + doe - 719_468)
}

/// Fewer than 30 days left on a certificate, expired included (ui-main 7.3).
fn expires_soon(expiry: &str, now_ms: u64) -> bool {
  let today = i64::try_from(now_ms / 86_400_000).unwrap_or(i64::MAX);
  days_of(expiry).is_none_or(|day| day - today < 30)
}

#[cfg(test)]
mod unit {
  use super::*;

  #[test]
  fn dates_count_days_from_the_epoch() {
    assert_eq!(days_of("1970-01-01"), Some(0));
    assert_eq!(days_of("2000-03-01"), Some(11_017));
    assert_eq!(days_of("2026-12-10"), Some(20_797));
    assert_eq!(days_of("2026-13-01"), None);
    assert_eq!(days_of(""), None);
  }

  #[test]
  fn a_certificate_within_30_days_expires_soon() {
    let today = 20_797 * 86_400_000;
    assert!(expires_soon("2026-12-31", today));
    assert!(expires_soon("2026-01-01", today));
    assert!(!expires_soon("2027-01-09", today));
  }

  #[test]
  fn the_elapsed_clock_pads_and_does_not_cap_hours() {
    assert_eq!(elapsed(0, 754_000), "00:12:34");
    assert_eq!(elapsed(0, 100 * 3_600_000 + 5_000), "100:00:05");
    assert_eq!(elapsed(5_000, 1_000), "00:00:00");
  }

  #[test]
  fn screens_follow_the_startup_order() {
    let mut app = AppSnapshot::default();
    assert_eq!(screen(&app), Screen::Boot);
    app.system.gate = Some(BackendGate::Missing);
    assert_eq!(screen(&app), Screen::Backend { outdated: false });
    app.system.gate = Some(BackendGate::Untrusted);
    assert_eq!(screen(&app), Screen::BackendUntrusted);
    app.system.gate = Some(BackendGate::TooOld);
    assert_eq!(screen(&app), Screen::Backend { outdated: true });
    app.system.gate = Some(BackendGate::TooNew);
    assert_eq!(screen(&app), Screen::BackendTooNew);
    app.system.gate = Some(BackendGate::Ok);
    assert_eq!(screen(&app), Screen::Setup);
    app.vault.exists = true;
    assert_eq!(screen(&app), Screen::Lock);
    app.vault.unlocking = true;
    assert_eq!(screen(&app), Screen::Boot);
    app.vault.unlocked = true;
    assert_eq!(screen(&app), Screen::Unlocked);
    app.import.available = true;
    assert_eq!(screen(&app), Screen::Import);
  }
}
