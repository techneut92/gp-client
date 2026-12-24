//! The unlocked screen (ui-main 7, 1.18): the update banner, the status hero, the challenge card, the
//! identity picker with its chips or the connected card with its details, and the action footer.

use gp_client_core::identity::AuthMethod;
use gp_client_core::protocol::{
  ConnectedInfo, DisconnectReason, Extension, FailureKind, SkipReason, SkippedGateway, TunnelAddress,
  TunnelConfiguration, TunnelEngine, TunnelStatistics, TunnelTransport,
};
use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot, IdentitySummary, Phase};
use gp_client_core::system::RestartKind;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div, relative,
};

use super::{DASH, IconLink, MainView, elapsed, expires_soon, or_dash};
use crate::store::{self, MainRoute, SettingsTab, UiState};
use crate::theme::tokens::*;
use crate::theme::{gradient, px, text_px};
use crate::views::unix_now_ms;
use crate::widgets::button::{Button, Kind};
use crate::widgets::card::{self, DetailCard, DetailRow};
use crate::widgets::details::{DetailsView, Section};
use crate::widgets::dropdown::{Choice, Dropdown, Look};
use crate::widgets::header::WindowButton;
use crate::widgets::hero::Hero;
use crate::widgets::icons::{self, Icon};
use crate::widgets::scroll::ScrollArea;
use crate::{i18n, windows};

/// Routes listed per row before `main_details_more` counts the rest.
const ROUTES_SHOWN: usize = 8;
/// Traffic older than this is not shown (1.18).
const STATISTICS_MAX_AGE_MS: u64 = 4000;

impl MainView {
  pub(super) fn unlocked(&mut self, conn: &ConnSnapshot, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let kind = conn.kind();
    let challenge = if kind == 1 { self.challenge(conn, cx) } else { None };
    let hero = hero(conn, app, challenge.is_some());
    let banner = banner(app);
    let details = self.store.read(cx).ui.main_route == MainRoute::Details && matches!(kind, 2 | 4);
    if details {
      return div()
        .size_full()
        .flex()
        .flex_col()
        .px(px(18.))
        .pt(px(6.))
        .pb(px(14.))
        .children(banner)
        .child(hero)
        .child(div().flex_1().min_h_0().child(self.details(conn, cx)))
        .into_any_element();
    }
    let body: Vec<AnyElement> = match kind {
      0 | 3 => vec![
        self.identity_card(app, banner.is_some(), cx),
        manage_link().into_any_element(),
      ],
      2 | 4 => self.connected_card(conn, banner.is_some(), cx),
      _ => challenge.into_iter().collect(),
    };
    ScrollArea::new("main", &self.scroll)
      .child(
        div()
          .w_full()
          .px(px(18.))
          .pt(px(6.))
          // Less below a full screen lets one more line of the compact design fit without scrolling.
          .pb(px(if COMPACT { 6. } else { 14. }))
          .flex()
          .flex_col()
          .children(banner)
          .child(hero)
          .children(body),
      )
      .into_any_element()
  }

  /// The picker with the rows of the chosen identity; `banner` says that the update banner is above it.
  fn identity_card(&mut self, app: &AppSnapshot, banner: bool, cx: &mut Context<Self>) -> AnyElement {
    let Some(selected) = self.selected(app).cloned() else {
      return empty_card();
    };
    let choices: Vec<Choice> = app
      .identities
      .iter()
      .map(|i| {
        Choice::new(i.name.clone(), i.name.clone())
          .sub(i.portal.clone())
          .icon(auth_icon(i.auth_method))
      })
      .collect();
    self.identity.update(cx, |state, cx| {
      if state.choices() != choices.as_slice() {
        state.set_choices(choices, cx);
      }
      if state.selected_value().as_deref() != Some(selected.name.as_str()) {
        state.select(Some(&selected.name), cx);
      }
    });
    let chips = self.chips(&selected);
    // The texts of the compact design leave no space for the banner, a refused script (two lines) or the five
    // rows of a smart card.
    let tight = COMPACT && (banner || selected.vpnc_script_rejected || chips.len() > 4);
    card::card()
      .child(card::label(i18n::main_identity()))
      .child(
        div().mb(px(14.)).child(
          Dropdown::new("identity", &self.identity, i18n::main_no_identity())
            .look(Look::Identity)
            .placeholder_sub(i18n::main_add_one_to_connect()),
        ),
      )
      .child(DetailCard::new(chips).tight(tight))
      .into_any_element()
  }

  /// The identity's detail rows (ui-main 7.3, 1.18).
  fn chips(&self, identity: &IdentitySummary) -> Vec<DetailRow> {
    let mut rows = vec![
      DetailRow::new(i18n::main_portal(), or_dash(&identity.portal)),
      DetailRow::new(i18n::main_auth(), auth_name(identity.auth_method)),
      DetailRow::new(
        i18n::main_gateway(),
        if identity.as_gateway {
          i18n::main_gateway_direct()
        } else {
          i18n::main_gateway_via_portal()
        },
      ),
    ];
    match identity.auth_method {
      AuthMethod::CertFile => rows.push(DetailRow::new(
        i18n::main_cert_file(),
        or_dash(identity.cert_file_name.as_deref().unwrap_or_default()),
      )),
      AuthMethod::Password => rows.push(DetailRow::new(i18n::main_username(), or_dash(&identity.username))),
      AuthMethod::SmartCard => {
        if let Some(card) = identity.smart_card.as_ref().filter(|c| !c.cert_id.is_empty()) {
          let found = self
            .local
            .chips
            .as_ref()
            .filter(|chips| chips.identity.name == identity.name)
            .and_then(|chips| chips.found.as_ref());
          match found {
            None => rows.push(DetailRow::new(i18n::main_certificate(), i18n::main_reading_token())),
            Some(Some(cert)) => {
              let slot = if cert.from_windows() {
                cert.cn().to_owned()
              } else if cert.slot.is_empty() {
                i18n::main_cert_id(&cert.id)
              } else {
                cert.slot.clone()
              };
              rows.push(DetailRow::new(i18n::main_certificate(), slot));
              if !cert.expiry.is_empty() {
                let color = if expires_soon(&cert.expiry, unix_now_ms()) {
                  YELLOW
                } else {
                  GREEN
                };
                rows.push(DetailRow::new(i18n::main_expires(), cert.expiry.clone()).color(color));
              }
            }
            // The name of a container says nothing to people.
            Some(None) if cfg!(windows) => {
              rows.push(DetailRow::new(i18n::main_certificate(), i18n::main_token_not_present()).color(MUTED));
            }
            Some(None) => {
              rows.push(DetailRow::new(
                i18n::main_certificate(),
                i18n::main_cert_id(&card.cert_id),
              ));
              rows.push(DetailRow::new("", i18n::main_token_not_present()).color(MUTED));
            }
          }
        }
      }
      AuthMethod::Auto | AuthMethod::Saml => {}
    }
    if identity.vpnc_script_rejected {
      rows.push(DetailRow::new(i18n::main_vpnc_script(), i18n::main_vpnc_script_rejected()).color(RED));
    }
    rows
  }

  /// The tiles and the detail card of a connection (ui-main 7.4) with the session row and the
  /// Details link (1.18). `banner` says that the update banner is above it.
  fn connected_card(&self, conn: &ConnSnapshot, banner: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
    let info = conn.connected.as_deref();
    let ip = info
      .and_then(|i| i.tunnel.ipv4.as_ref().or(i.tunnel.ipv6.as_ref()))
      .map_or_else(|| DASH.to_owned(), |a| a.address.clone());
    let interface = info.map_or_else(|| DASH.to_owned(), |i| or_dash(&i.tunnel.interface));
    let notices = [self.skipped_notice(info, cx), self.advice_notice(info, cx)];
    // With two of these and the banner the texts of the compact design leave a little too little of the window.
    let tight = COMPACT && notices.iter().flatten().count() + usize::from(banner) > 1;
    let gap = |size: f32, less: f32| px(if tight { less } else { size });
    let tiles = div()
      .flex()
      .gap(px(10.))
      .mb(gap(12., 8.))
      .child(card::tile(i18n::main_your_ip(), ip, TILE_IP_VALUE))
      .child(card::tile(i18n::main_interface(), interface, TEXT));
    let portal = info.map_or_else(|| DASH.to_owned(), |i| or_dash(&i.portal));
    let gateway = info.map_or_else(|| DASH.to_owned(), gateway_label);
    let rows = [
      card::detail_row(DetailRow::new(i18n::main_portal(), portal)),
      card::detail_row(DetailRow::new(i18n::main_gateway(), gateway)),
      self.session_row(info, cx),
    ];
    // The banner is the highest of the three.
    let rows = rows.map(|row| row.when(tight && banner, |row| row.py(px(8.))));
    let open = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| {
        store.ui.main_route = MainRoute::Details;
        cx.notify();
      });
      store::core(cx).set_details_open(true);
    });
    let mut card: Vec<AnyElement> = notices
      .into_iter()
      .flatten()
      .map(|notice| notice.py(gap(10., 7.)).mb(gap(12., 7.)).into_any_element())
      .collect();
    card.extend([
      tiles.into_any_element(),
      frame(rows.into()).into_any_element(),
      div()
        .flex()
        .justify_end()
        .mt(gap(4., 0.))
        .child(
          Button::new("details", Kind::Link)
            .label(i18n::main_details())
            .on_click(move |window, cx| open(window, cx)),
        )
        .into_any_element(),
    ]);
    card
  }

  /// The gateways automatic mode skipped because the native engine cannot serve them, until the user
  /// closes it for this connection. The details give the reasons.
  fn skipped_notice(&self, info: Option<&ConnectedInfo>, cx: &mut Context<Self>) -> Option<Div> {
    if self.store.read(cx).ui.skipped_closed {
      return None;
    }
    let text = i18n::main_engine_skipped(unsupported_names(info?)?);
    let close = |ui: &mut UiState| ui.skipped_closed = true;
    Some(self.notice(["engine-skipped", "engine-skipped-close"], text, close, cx))
  }

  /// The engine of this connection is going to be removed, until the user closes it for this connection.
  /// Whether there is such advice is up to the backend.
  fn advice_notice(&self, info: Option<&ConnectedInfo>, cx: &mut Context<Self>) -> Option<Div> {
    if self.store.read(cx).ui.advice_closed || info?.advised_engine != Some(TunnelEngine::Native) {
      return None;
    }
    let text = i18n::main_engine_deprecated();
    let close = |ui: &mut UiState| ui.advice_closed = true;
    Some(self.notice(["engine-advice", "engine-advice-close"], text, close, cx))
  }

  /// A notice beside the connection, with the ids of its box and its close button.
  fn notice(
    &self,
    [id, close_id]: [&'static str; 2],
    text: impl Into<SharedString>,
    close: fn(&mut UiState),
    cx: &mut Context<Self>,
  ) -> Div {
    let close = self.act(cx, move |this, _, cx| {
      this.store.update(cx, |store, cx| {
        close(&mut store.ui);
        cx.notify();
      });
    });
    strip()
      .debug_selector(move || id.into())
      .child(div().flex_1().min_w_0().child(text.into()))
      .child(
        WindowButton::new(close_id, Icon::Close, 11., 2.2, i18n::common_close())
          .on_click(move |window, cx| close(window, cx)),
      )
  }

  /// "Session expires": the time left, and Extend while the portal allows it (1.18, Q4).
  fn session_row(&self, info: Option<&ConnectedInfo>, cx: &mut Context<Self>) -> Div {
    let session = info.and_then(|i| i.session.as_ref());
    let now = unix_now_ms() / 1000;
    let value = session
      .and_then(|s| s.expires_at)
      .map_or_else(|| DASH.to_owned(), |at| i18n::duration(at.saturating_sub(now)));
    let result = self.store.read(cx).ui.extension_result;
    let action: Option<AnyElement> = match (result, session) {
      (Some(true), _) => Some(inline(i18n::main_session_extended(), GREEN)),
      (Some(false), _) => Some(inline(i18n::main_session_extend_failed(), RED)),
      (None, Some(s)) if s.extension == Extension::InProgress => Some(
        Button::new("extend", Kind::Link)
          .label(i18n::main_session_extending())
          .pad(6., 0.)
          .disabled(true)
          .into_any_element(),
      ),
      (None, Some(s)) if s.can_extend => Some(
        Button::new("extend", Kind::Link)
          .label(i18n::main_extend_session())
          .pad(6., 0.)
          .on_click(|_, cx| store::core(cx).extend_session())
          .into_any_element(),
      ),
      _ => None,
    };
    div()
      .flex()
      .items_center()
      .justify_between()
      .gap(px(12.))
      .py(px(11.))
      .text_size(text_px(12.5))
      .child(div().flex_none().text_color(MUTED).child(i18n::main_session_expires()))
      .child(
        div()
          .min_w_0()
          .flex()
          .items_center()
          .gap(px(8.))
          .children(action)
          .child(
            div()
              .text_right()
              .font_features(tabular_nums())
              .text_color(TEXT_SOFT)
              .child(value),
          ),
      )
  }

  /// The connection details in the frame of the connected card (1.18).
  fn details(&self, conn: &ConnSnapshot, cx: &mut Context<Self>) -> DetailsView {
    let back = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| {
        store.ui.main_route = MainRoute::Status;
        cx.notify();
      });
      store::core(cx).set_details_open(false);
    });
    let sections = conn
      .connected
      .as_deref()
      .map(|info| details_sections(info, conn.statistics.as_ref()))
      .unwrap_or_default();
    DetailsView::new(
      "details-view",
      i18n::main_details_back(),
      sections,
      move |window, cx| back(window, cx),
    )
  }

  /// The footer (ui-main 7.5): the log line and the action of the connection's state.
  pub(super) fn footer(
    &self,
    conn: &ConnSnapshot,
    app: &AppSnapshot,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let kind = conn.kind();
    let (log, error) = self.footer_log(conn);
    let connect = self.act(cx, Self::connect);
    let action = match (kind, &conn.phase) {
      (0, _) if app.identities.is_empty() => None,
      (0, _) => Some(
        Button::new("action", Kind::Action)
          .label(i18n::main_connect())
          .on_click(move |window, cx| connect(window, cx)),
      ),
      (3, _) if restart_helps(conn, app) => Some(
        Button::new("action", Kind::Action)
          .label(i18n::settings_restart_app())
          .on_click(|_, cx| store::core(cx).restart(RestartKind::App)),
      ),
      (3, _) => Some(
        Button::new("action", Kind::Action)
          .label(i18n::main_try_again())
          .on_click(move |window, cx| connect(window, cx)),
      ),
      (1, Phase::Disconnecting { .. }) => Some(
        Button::new("action", Kind::Ghost)
          .label(i18n::common_cancel())
          .disabled(true),
      ),
      (1, _) => Some(
        Button::new("action", Kind::Ghost)
          .label(i18n::common_cancel())
          .on_click(|_, cx| store::core(cx).disconnect()),
      ),
      _ => Some(
        Button::new("action", Kind::Danger)
          .label(i18n::main_disconnect())
          .on_click(|_, cx| store::core(cx).disconnect()),
      ),
    };
    div()
      .flex_none()
      .w_full()
      .px(px(18.))
      .pt(px(12.))
      .pb(px(16.))
      .border_t_1()
      .border_color(LINE)
      .bg(gradient::footer())
      .child(
        div()
          .w_full()
          .min_h(px(15.))
          .mb(px(9.))
          .text_center()
          .text_size(text_px(11.5))
          .text_color(if error { RED } else { FAINT })
          .when(!log.is_empty(), |this| this.child(log)),
      )
      .children(action)
  }

  /// The log line: the step while connecting, the failure's detail unless the hero already gives its
  /// reason, the gateway's message when it ended the session, the card-removed notice (1.18, Q5).
  pub(super) fn footer_log(&self, conn: &ConnSnapshot) -> (SharedString, bool) {
    if self.local.no_identity {
      return (i18n::main_add_identity_first().into(), true);
    }
    match (conn.kind(), &conn.ended) {
      (3, _) if conn.proxy_refused.is_some() => (SharedString::default(), false),
      (1, _) => (conn.step.as_ref().map(i18n::progress).unwrap_or_default(), false),
      (
        3,
        Some(
          DisconnectReason::Failed { failure }
          | DisconnectReason::Dropped {
            failure: Some(failure), ..
          },
        ),
      ) if i18n::unsupported(failure, conn.has_proxy).is_some() => (SharedString::default(), false),
      (3, Some(DisconnectReason::Failed { failure })) => (failure.detail.clone().into(), true),
      (3, Some(DisconnectReason::Dropped { failure, .. })) => (
        failure.as_ref().map(|f| f.detail.clone()).unwrap_or_default().into(),
        true,
      ),
      (0, Some(DisconnectReason::SessionEnded { message })) => (
        message.as_deref().map(str::trim).unwrap_or_default().to_owned().into(),
        false,
      ),
      (0, Some(DisconnectReason::SmartCardRemoved)) => (i18n::notify_card_removed().into(), false),
      _ => (SharedString::default(), false),
    }
  }

  /// Connect and Try again: the selected identity (ui-main 6.3).
  fn connect(&mut self, _: &mut Window, cx: &mut Context<Self>) {
    let name = {
      let app = &self.store.read(cx).app;
      self.selected(app).map(|i| i.name.clone())
    };
    match name {
      Some(name) => {
        self.local.no_identity = false;
        store::core(cx).connect(&name);
      }
      None => self.local.no_identity = true,
    }
    cx.notify();
  }
}

/// The sign-in window crashed twice in an app that was updated while it ran.
fn restart_helps(conn: &ConnSnapshot, app: &AppSnapshot) -> bool {
  app.system.updated_while_running
    && matches!(&conn.ended, Some(DisconnectReason::Failed { failure }) if failure.kind == FailureKind::SignInCrashed)
}

/// The hero's title and sub-line per state (ui-main 6.3, 1.18, Q1).
fn hero(conn: &ConnSnapshot, app: &AppSnapshot, compact: bool) -> Hero {
  let kind = conn.kind();
  let (title, sub): (SharedString, Option<SharedString>) = match (kind, &conn.phase, &conn.ended) {
    (1, Phase::Disconnecting { .. }, _) => (i18n::status_disconnecting().into(), None),
    (1, _, _) => (
      i18n::status_connecting().into(),
      Some(i18n::main_sub_establishing().into()),
    ),
    (2, _, _) => {
      let since = conn.connected.as_ref().map_or(0, |c| c.established_at);
      let since = if since == 0 { unix_now_ms() } else { since };
      (
        i18n::main_status_protected().into(),
        Some(i18n::main_sub_connected(elapsed(since, unix_now_ms())).into()),
      )
    }
    (4, Phase::Reconnecting { retry, .. }, _) => (
      i18n::status_reconnecting().into(),
      Some(i18n::main_sub_reconnecting_attempt(retry).into()),
    ),
    (4, _, _) => (i18n::status_reconnecting().into(), None),
    (3, _, Some(DisconnectReason::Dropped { retries, failure })) => (
      i18n::main_status_dropped().into(),
      i18n::dropped_sub(*retries, failure.as_ref(), conn.has_proxy),
    ),
    (3, _, _) if restart_helps(conn, app) => (
      i18n::main_status_failed().into(),
      Some(i18n::err_sign_in_crashed_updated().into()),
    ),
    (3, _, _) if let Some(refusal) = &conn.proxy_refused => (
      i18n::main_status_failed().into(),
      Some(i18n::proxy_refused(refusal).into()),
    ),
    (3, _, Some(DisconnectReason::Failed { failure })) => (
      i18n::main_status_failed().into(),
      Some(i18n::failed(failure, conn.has_proxy)),
    ),
    (_, _, Some(DisconnectReason::SessionEnded { .. })) => (
      i18n::main_status_session_ended().into(),
      Some(i18n::main_sub_session_ended().into()),
    ),
    _ => (
      i18n::main_status_not_connected().into(),
      Some(i18n::main_sub_not_encrypted().into()),
    ),
  };
  let hero = Hero::new(kind, title).compact(compact);
  match sub {
    Some(sub) => hero.sub(sub),
    None => hero,
  }
}

/// The accent-tinted box of the update banner and of a notice beside the connection.
fn strip() -> Div {
  div()
    .flex()
    .items_center()
    .gap(px(11.))
    .px(px(12.))
    .py(px(10.))
    .rounded(px(11.))
    .bg(ACCENT_A10)
    .border_1()
    .border_color(hexa(0x54a8ff, 0.28))
    .text_size(text_px(12.))
    .line_height(relative(1.35))
    .text_color(ACCENT_PALE)
}

/// The update banner above the hero (ui-main 7.1): its button opens Settings on About.
fn banner(app: &AppSnapshot) -> Option<Div> {
  let app_update = app.app_update().map(|r| r.version.clone());
  let backend_update = app.backend_update().map(|r| r.version.clone());
  if app_update.is_none() && backend_update.is_none() {
    return None;
  }
  let title = if app_update.is_some() && backend_update.is_some() {
    i18n::main_updates_available()
  } else {
    i18n::main_update_available_one()
  };
  let sub = app_update
    .map(i18n::main_update_sub_app)
    .into_iter()
    .chain(backend_update.map(i18n::main_update_sub_backend))
    .collect::<Vec<_>>()
    .join(" · ");
  Some(
    strip()
      .mt(px(8.))
      .child(
        div()
          .flex_none()
          .size(px(30.))
          .rounded(px(9.))
          .bg(gradient::accent())
          .flex()
          .items_center()
          .justify_center()
          .child(icons::icon(Icon::ArrowUp, 15., 2.2, ON_ACCENT)),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .child(div().font_weight(W640).text_color(BANNER_TITLE).child(title))
          .when(!sub.is_empty(), |this| {
            this.child(
              div()
                .mt(px(1.))
                .truncate()
                .text_size(text_px(11.))
                .text_color(MUTED)
                .child(sub),
            )
          }),
      )
      .child(
        Button::new("banner-update", Kind::Banner)
          .label(i18n::main_update_btn())
          .on_click(|_, cx| windows::open_settings(SettingsTab::About, cx)),
      ),
  )
}

/// `#emptyCard`: no identities yet, and the button that adds one (Q15: as wide as its label).
fn empty_card() -> AnyElement {
  card::card()
    .flex()
    .flex_col()
    .items_center()
    .child(
      div()
        .mt(px(2.))
        .mb(px(12.))
        .text_center()
        .text_size(text_px(12.5))
        .line_height(relative(1.5))
        .text_color(MUTED)
        .child(i18n::main_no_identities()),
    )
    .child(
      Button::new("add-identity", Kind::Action)
        .auto()
        .label(i18n::main_add_identity())
        .on_click(|_, cx| windows::open_settings(SettingsTab::Identities, cx)),
    )
    .into_any_element()
}

/// `.manage-link`: a full-width `.link` row with the people glyph and a trailing chevron.
fn manage_link() -> Div {
  let glyph = |icon: Icon, size: f32, stroke: f32| {
    icons::icon(icon, size, stroke, MUTED)
      .group_hover("manage-link", |s| s.text_color(TEXT_SOFT))
      .into_any_element()
  };
  div().mt(px(6.)).child(IconLink {
    id: "manage-link",
    label: i18n::main_manage_identities().into(),
    leading: glyph(Icon::People, 15., 1.8),
    trailing: Some(glyph(Icon::ChevronRight, 13., 2.)),
    full: true,
    pad: (10., 11.),
    gap: 8.,
    hover: TEXT_SOFT,
    on_click: std::rc::Rc::new(|_, cx| windows::open_settings(SettingsTab::Identities, cx)),
  })
}

/// `.detail-card` around rows that are not all plain key and value pairs.
fn frame(rows: Vec<Div>) -> Div {
  let last = rows.len().saturating_sub(1);
  div()
    .w_full()
    .bg(PANEL)
    .border_1()
    .border_color(WHITE_A06)
    .rounded(px(RADIUS))
    .px(px(16.))
    .py(px(2.))
    .children(
      rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| row.when(i != last, |this| this.border_b_1().border_color(LINE2))),
    )
}

fn inline(text: &'static str, color: gpui_kit::Rgba) -> AnyElement {
  div().text_color(color).child(text).into_any_element()
}

fn auth_icon(method: AuthMethod) -> Icon {
  match method {
    AuthMethod::Auto => Icon::AuthAuto,
    AuthMethod::SmartCard => Icon::AuthSmartCard,
    AuthMethod::CertFile => Icon::AuthCertFile,
    AuthMethod::Saml => Icon::AuthSaml,
    AuthMethod::Password => Icon::AuthPassword,
  }
}

fn auth_name(method: AuthMethod) -> &'static str {
  match method {
    AuthMethod::Auto => i18n::main_auth_auto(),
    AuthMethod::SmartCard => i18n::main_auth_smart_card(),
    AuthMethod::CertFile => i18n::main_auth_cert_file(),
    AuthMethod::Saml => i18n::main_auth_saml(),
    AuthMethod::Password => i18n::main_auth_password(),
  }
}

/// "name (address)", or the address alone when the name is empty or the same (ui-main 6.6).
fn gateway_label(info: &ConnectedInfo) -> String {
  let gateway = &info.gateway;
  if gateway.name.trim().is_empty() || gateway.name == gateway.address {
    or_dash(&gateway.address)
  } else {
    format!("{} ({})", gateway.name, gateway.address)
  }
}

fn address(address: Option<&TunnelAddress>) -> String {
  address.map_or_else(|| DASH.to_owned(), |a| format!("{}/{}", a.address, a.prefix_length))
}

fn list(items: &[String]) -> String {
  if items.is_empty() {
    return DASH.to_owned();
  }
  let mut text = items.iter().take(ROUTES_SHOWN).cloned().collect::<Vec<_>>().join("\n");
  if items.len() > ROUTES_SHOWN {
    text.push('\n');
    text.push_str(&i18n::main_details_more(items.len() - ROUTES_SHOWN));
  }
  text
}

/// The route lists; when the service cut them to fit its message, a row says more are applied (1.18).
fn route_rows(tunnel: &TunnelConfiguration) -> Vec<DetailRow> {
  let mut rows = vec![
    DetailRow::new(i18n::main_details_included(), list(&tunnel.included_routes)),
    DetailRow::new(i18n::main_details_excluded(), list(&tunnel.excluded_routes)),
  ];
  if tunnel.truncated {
    rows.push(DetailRow::new("", i18n::main_details_truncated()).color(MUTED));
  }
  rows
}

/// The gateway's name, or its address without one.
fn skipped_name(skipped: &SkippedGateway) -> String {
  let gateway = &skipped.gateway;
  if gateway.name.trim().is_empty() {
    gateway.address.clone()
  } else {
    gateway.name.clone()
  }
}

/// Why the native engine cannot serve the skipped gateway; `None` when it was skipped for another reason.
fn unsupported(skipped: &SkippedGateway) -> Option<String> {
  skipped.unsupported.as_deref().and_then(i18n::reason)
}

/// The skipped gateways the native engine cannot serve, as the notice names them.
fn unsupported_names(info: &ConnectedInfo) -> Option<String> {
  let names: Vec<String> = info
    .skipped
    .iter()
    .filter(|skipped| unsupported(skipped).is_some())
    .filter_map(|skipped| i18n::reason(&skipped_name(skipped)))
    .collect();
  i18n::reason(&names.join(", "))
}

/// Why the gateway was skipped: the backend's reason when the native engine cannot serve it.
fn skipped_reason(skipped: &SkippedGateway) -> SharedString {
  if let Some(reason) = unsupported(skipped) {
    return reason.into();
  }
  match skipped.reason {
    SkipReason::Rejected => i18n::err_gateway_rejected(),
    SkipReason::Unreachable => i18n::err_network(),
    SkipReason::TunnelFailed => i18n::err_tunnel_failed(),
  }
  .into()
}

/// Bytes in the units 1.6.1's diagnostics used.
fn bytes(count: u64) -> String {
  const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
  if count < 1024 {
    return format!("{count} B");
  }
  let mut value = count as f64 / 1024.0;
  let mut unit = 0;
  while value >= 1024.0 && unit + 1 < UNITS.len() {
    value /= 1024.0;
    unit += 1;
  }
  format!("{value:.1} {}", UNITS[unit])
}

fn details_sections(info: &ConnectedInfo, statistics: Option<&TunnelStatistics>) -> Vec<Section> {
  let tunnel = &info.tunnel;
  let transport = match info.transport {
    TunnelTransport::Esp => i18n::main_details_transport_esp(),
    TunnelTransport::Tls => i18n::main_details_transport_tls(),
    TunnelTransport::Negotiating => i18n::main_details_transport_negotiating(),
  };
  let mut tunnel_rows = vec![
    DetailRow::new(i18n::main_details_interface(), or_dash(&tunnel.interface)),
    DetailRow::new("IPv4", address(tunnel.ipv4.as_ref())),
  ];
  if tunnel.ipv6.is_some() {
    tunnel_rows.push(DetailRow::new("IPv6", address(tunnel.ipv6.as_ref())));
  }
  tunnel_rows.extend([
    DetailRow::new(i18n::main_details_gateway_ip(), or_dash(&tunnel.gateway_ip)),
    DetailRow::new(i18n::main_details_mtu(), tunnel.mtu.to_string()),
    DetailRow::new(i18n::main_details_transport(), transport),
  ]);
  tunnel_rows.extend(
    info
      .engine
      .map(|engine| DetailRow::new(i18n::settings_engine(), i18n::engine(engine))),
  );
  let fresh = statistics.filter(|s| s.age_ms <= STATISTICS_MAX_AGE_MS);
  let traffic = |count: fn(&TunnelStatistics) -> u64| fresh.map_or_else(|| DASH.to_owned(), |s| bytes(count(s)));
  let mut sections = vec![
    Section::new(i18n::main_details_tunnel(), tunnel_rows),
    Section::new(
      i18n::main_details_dns(),
      vec![
        DetailRow::new(i18n::main_details_dns(), list(&tunnel.dns)),
        DetailRow::new(i18n::main_details_search(), list(&tunnel.search_domains)),
        DetailRow::new(i18n::main_details_scoped(), list(&tunnel.split_dns)),
      ],
    ),
    Section::new(i18n::main_details_routes(), route_rows(tunnel)),
    Section::new(
      i18n::main_details_traffic(),
      vec![
        DetailRow::new(i18n::main_details_received(), traffic(|s| s.rx_bytes)),
        DetailRow::new(i18n::main_details_sent(), traffic(|s| s.tx_bytes)),
      ],
    ),
  ];
  if !info.skipped.is_empty() {
    let rows = info
      .skipped
      .iter()
      .map(|skipped| DetailRow::new(skipped_name(skipped), skipped_reason(skipped)))
      .collect();
    sections.push(Section::new(i18n::main_details_skipped(), rows));
  }
  sections
}

#[cfg(test)]
mod tests {
  use gp_client_core::protocol::{Gateway, SignInUse};

  use super::*;

  #[test]
  fn bytes_use_binary_units_with_one_decimal() {
    assert_eq!(bytes(512), "512 B");
    assert_eq!(bytes(1536), "1.5 KB");
    assert_eq!(bytes(5 * 1024 * 1024), "5.0 MB");
  }

  #[test]
  fn long_route_lists_count_the_rest() {
    let routes: Vec<String> = (0..10).map(|i| format!("10.{i}.0.0/16")).collect();
    let text = i18n::with_locale(i18n::Locale::En, || list(&routes));
    assert_eq!(text.lines().count(), ROUTES_SHOWN + 1);
    assert!(text.ends_with("+2 more"), "{text}");
    assert_eq!(list(&[]), DASH);
  }

  /// The value of the details row `key`, if there is one.
  fn value(info: &ConnectedInfo, key: &str) -> Option<String> {
    let rows = details_sections(info, None)
      .into_iter()
      .flat_map(|section| section.rows);
    rows
      .into_iter()
      .find(|row| row.key == key)
      .map(|row| row.value.to_string())
  }

  fn skipped(name: &str, reason: SkipReason, unsupported: Option<&str>) -> SkippedGateway {
    SkippedGateway {
      gateway: Gateway {
        name: name.into(),
        address: "gw2.example.com".into(),
      },
      reason,
      unsupported: unsupported.map(str::to_owned),
    }
  }

  fn connected(skipped: Vec<SkippedGateway>) -> ConnectedInfo {
    ConnectedInfo {
      portal: "vpn.example.com".into(),
      gateway: Gateway {
        name: "EU-West".into(),
        address: "gw1.example.com".into(),
      },
      gateways: Vec::new(),
      established_at: 0,
      session: None,
      tunnel: tunnel(),
      transport: TunnelTransport::Esp,
      skipped,
      sign_in: SignInUse::Interactive,
      engine: None,
      advised_engine: None,
    }
  }

  #[test]
  fn the_details_name_the_engine_and_why_a_gateway_was_skipped() {
    let failed = SkipReason::TunnelFailed;
    let mut info = connected(vec![
      skipped("US-East", failed, Some("no common\nTLS version")),
      skipped("", failed, None),
      skipped("AP-South", failed, Some(" ")),
    ]);
    for locale in i18n::Locale::ALL {
      i18n::with_locale(locale, || {
        let engine = i18n::settings_engine();
        info.engine = None;
        assert_eq!(value(&info, engine), None, "the backend does not say");
        info.engine = Some(TunnelEngine::Native);
        assert_eq!(value(&info, engine).as_deref(), Some("Native"));
        info.engine = Some(TunnelEngine::Openconnect);
        assert_eq!(value(&info, engine).as_deref(), Some("openconnect"));
        assert_eq!(value(&info, "US-East").as_deref(), Some("no common TLS version"));
        for other in ["gw2.example.com", "AP-South"] {
          assert_eq!(value(&info, other).as_deref(), Some(i18n::err_tunnel_failed()));
        }
      });
    }
  }

  #[test]
  fn the_notice_names_only_the_gateways_the_native_engine_cannot_serve() {
    let reason = Some("no common TLS version");
    let others = [
      skipped("AP-South", SkipReason::Unreachable, None),
      skipped("SA-East", SkipReason::Rejected, None),
      skipped("AF-North", SkipReason::TunnelFailed, Some(" ")),
    ];
    let mut mixed = others.to_vec();
    mixed.insert(1, skipped("US-East", SkipReason::TunnelFailed, reason));
    mixed.push(skipped("", SkipReason::TunnelFailed, reason));
    let names = unsupported_names(&connected(mixed)).expect("two gateways have a reason");
    for (locale, text) in [
      (
        i18n::Locale::En,
        "Skipped: the native tunnel engine cannot serve US-East, gw2.example.com.",
      ),
      (
        i18n::Locale::Nl,
        "Overgeslagen: de native tunnelengine kan US-East, gw2.example.com niet bedienen.",
      ),
      (
        i18n::Locale::Fy,
        "Oerslein: de native tunnelengine kin US-East, gw2.example.com net betsjinje.",
      ),
    ] {
      let shown = i18n::with_locale(locale, || i18n::main_engine_skipped(&names));
      assert_eq!(shown, text);
    }
    assert_eq!(unsupported_names(&connected(others.to_vec())), None);
    assert_eq!(unsupported_names(&connected(Vec::new())), None);
  }

  fn tunnel() -> TunnelConfiguration {
    TunnelConfiguration {
      interface: "tun0".into(),
      ipv4: None,
      ipv6: None,
      gateway_ip: String::new(),
      dns: Vec::new(),
      search_domains: Vec::new(),
      split_dns: Vec::new(),
      included_routes: vec!["10.0.0.0/8".into()],
      excluded_routes: Vec::new(),
      mtu: 1400,
      truncated: false,
    }
  }

  #[test]
  fn routes_the_service_cut_say_so_however_few_arrived() {
    let mut tunnel = tunnel();
    assert_eq!(route_rows(&tunnel).len(), 2);
    tunnel.truncated = true;
    assert_eq!(route_rows(&tunnel).len(), 3);
  }
}
