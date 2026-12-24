//! Headless checks of the main window: what its controls send to core and what they change in the
//! store, on the GPUI test platform with an unserved core.

use std::sync::Arc;

use gp_client_core::identity::AuthMethod;
use gp_client_core::protocol::{
  ConnectedInfo, DisconnectReason, Failure, FailureKind, Gateway, SignInUse, SkipReason, SkippedGateway,
  TunnelConfiguration, TunnelEngine, TunnelTransport,
};
use gp_client_core::session::ProxyRefusal;
use gp_client_core::session::snapshot::{
  AppSnapshot, Challenge, ConnSnapshot, GatewayRow, IdentitySummary, Latency, Phase, SmartCardRef,
};
use gp_client_core::system::{BackendGate, InstallOutcome, Release};
use gp_client_core::{CertInfo, Sent};
use gpui_kit::{Entity, Modifiers, TestAppContext, TextRun, VisualTestContext, font};

use super::{MainView, PinError, Secret, SetupError};
use crate::i18n::{self, Locale, with_locale};
use crate::store::headless::{Core, english, real_text, start_with};
use crate::store::{GatewayChoice, Install, MainRoute};
use crate::theme::fonts::UI_FAMILY;
use crate::theme::motion::{RECHECK_RESET, T_RECHECK_ROTATE};
use crate::theme::tokens::{COMPACT, LINE_HEIGHT_TEXT};
use crate::theme::{exact, text_px, text_size};
use crate::views::SurfaceView;
use crate::windows::{self, Surface};

fn unlocked() -> AppSnapshot {
  let mut app = english();
  app.system.gate = Some(BackendGate::Ok);
  app.vault.exists = true;
  app.vault.unlocked = true;
  app.identities = vec![IdentitySummary {
    name: "Work".into(),
    portal: "vpn.example.com".into(),
    auth_method: AuthMethod::Saml,
    as_gateway: false,
    username: "alice".into(),
    cert_file_name: None,
    smart_card: None,
    vpnc_script_rejected: false,
    tunnel_engine: None,
    tunnel_rekey: None,
    proxy: Ok(None),
  }];
  app
}

fn connected() -> ConnSnapshot {
  ConnSnapshot {
    seq: 1,
    identity: Some("Work".into()),
    phase: Phase::Connected,
    connected: Some(Arc::new(ConnectedInfo {
      portal: "vpn.example.com".into(),
      gateway: Gateway {
        name: "EU-West".into(),
        address: "gw1.example.com".into(),
      },
      gateways: Vec::new(),
      established_at: 0,
      session: None,
      tunnel: TunnelConfiguration {
        interface: "tun0".into(),
        ipv4: None,
        ipv6: None,
        gateway_ip: String::new(),
        dns: Vec::new(),
        search_domains: Vec::new(),
        split_dns: Vec::new(),
        included_routes: Vec::new(),
        excluded_routes: Vec::new(),
        mtu: 1400,
        truncated: false,
      },
      transport: TunnelTransport::Esp,
      skipped: Vec::new(),
      sign_in: SignInUse::Interactive,
      engine: None,
      advised_engine: None,
    })),
    ..ConnSnapshot::default()
  }
}

/// Connected after a gateway that automatic mode skipped, with the backend's `unsupported` for it.
fn skipped(unsupported: Option<&str>) -> ConnSnapshot {
  let mut conn = connected();
  let info = Arc::make_mut(conn.connected.as_mut().expect("it is connected"));
  info.skipped = vec![SkippedGateway {
    gateway: Gateway {
      name: "US-East".into(),
      address: "gw2.example.com".into(),
    },
    reason: SkipReason::TunnelFailed,
    unsupported: unsupported.map(str::to_owned),
  }];
  conn
}

/// `conn` on openconnect, with the engine the backend advises instead.
fn advises(mut conn: ConnSnapshot, advised: Option<TunnelEngine>) -> ConnSnapshot {
  let info = Arc::make_mut(conn.connected.as_mut().expect("it is connected"));
  info.engine = Some(TunnelEngine::Openconnect);
  info.advised_engine = advised;
  conn
}

fn challenge(challenge: Challenge) -> ConnSnapshot {
  ConnSnapshot {
    seq: 1,
    identity: Some("Work".into()),
    phase: Phase::Authenticating,
    challenge: Some(challenge),
    ..ConnSnapshot::default()
  }
}

/// Opens the main window as a window manager would, active, and draws it.
fn open(conn: ConnSnapshot, app: AppSnapshot, cx: &mut TestAppContext) -> (Core, VisualTestContext) {
  open_in(Locale::En, conn, app, cx)
}

/// `open` in a language. It is the one of this thread only, so the caller draws within `with_locale` too.
fn open_in(locale: Locale, conn: ConnSnapshot, app: AppSnapshot, cx: &mut TestAppContext) -> (Core, VisualTestContext) {
  let core = start_with(conn, app, cx);
  let vcx = show_in(locale, cx);
  (core, vcx)
}

/// Shows the main window, re-creating it when it is not active as on Wayland, and draws it.
fn show(cx: &mut TestAppContext) -> VisualTestContext {
  show_in(Locale::En, cx)
}

fn show_in(locale: Locale, cx: &mut TestAppContext) -> VisualTestContext {
  with_locale(locale, || cx.update(|cx| windows::show(Surface::Main, cx)));
  cx.run_until_parked();
  let window = cx
    .update(|cx| cx.windows())
    .into_iter()
    .next()
    .expect("the main window is open");
  window
    .update(cx, |_, window, _| window.activate_window())
    .expect("the window is open");
  let mut vcx = VisualTestContext::from_window(window, cx);
  draw(&mut vcx);
  vcx
}

/// Moves the focus away and shows the main window again, which re-creates it with a new view.
fn recreate(vcx: &mut VisualTestContext, cx: &mut TestAppContext) -> VisualTestContext {
  let before = view(vcx).entity_id();
  vcx.deactivate_window();
  vcx.run_until_parked();
  let mut vcx = show(cx);
  assert_ne!(view(&mut vcx).entity_id(), before, "the window was re-created");
  vcx
}

fn draw(vcx: &mut VisualTestContext) {
  vcx.run_until_parked();
  vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
  let at = vcx
    .debug_bounds(selector)
    .unwrap_or_else(|| panic!("{selector} is drawn"))
    .center();
  vcx.simulate_click(at, Modifiers::none());
  draw(vcx);
}

fn type_and_enter(vcx: &mut VisualTestContext, field: &'static str, text: &str) {
  click(vcx, field);
  vcx.simulate_input(text);
  vcx.simulate_keystrokes("enter");
  draw(vcx);
}

/// The commands sent since the last call, by `CoreHandle` method name.
fn sent(sent: &mut Sent) -> Vec<&'static str> {
  std::iter::from_fn(|| sent.try_next()).collect()
}

/// The same with the answer kind and the details flag.
fn sent_detail(sent: &mut Sent) -> Vec<String> {
  std::iter::from_fn(|| sent.try_next_detail()).collect()
}

fn view(vcx: &mut VisualTestContext) -> Entity<MainView> {
  vcx.update(|window, cx| {
    let root = gpui_kit::base::Root::read(window, cx).view().clone();
    let surface = root.downcast::<SurfaceView>().expect("the window shows a surface");
    surface
      .read(cx)
      .content
      .clone()
      .expect("the main view is built")
      .downcast::<MainView>()
      .expect("the content is the main view")
  })
}

/// What a field shows and what the store keeps for it.
fn text(vcx: &mut VisualTestContext, secret: Secret) -> (String, String) {
  let view = view(vcx);
  vcx.update(|_, cx| {
    let view = view.read(cx);
    let shown = view.field(secret).read(cx).value(cx).to_string();
    let kept = secret.typed(&view.store.read(cx).ui.typed).to_string();
    (shown, kept)
  })
}

/// Only a sign-in window that crashed in an app updated meanwhile offers a restart instead of another try.
#[gpui_kit::test]
fn a_crashed_sign_in_after_an_update_offers_a_restart(cx: &mut TestAppContext) {
  let ended = |kind| ConnSnapshot {
    seq: 1,
    identity: Some("Work".into()),
    ended: Some(DisconnectReason::Failed {
      failure: Failure {
        kind,
        detail: String::new(),
        server: None,
        unsupported: None,
      },
    }),
    ..ConnSnapshot::default()
  };
  let (mut core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  for (updated, kind, command) in [
    (true, FailureKind::SignInCrashed, "restart"),
    (false, FailureKind::SignInCrashed, "connect"),
    (true, FailureKind::Network, "connect"),
  ] {
    let case = format!("{kind:?}, updated: {updated}");
    core.app.send_modify(|app| app.system.updated_while_running = updated);
    core.conn.send_replace(ended(kind));
    draw(&mut vcx);
    sent(&mut core.sent);
    click(&mut vcx, "button-action");
    assert_eq!(sent(&mut core.sent), [command], "{case}");
  }
}

/// The notice `id` stays away once it is closed, however often the state of its connection changes, and
/// comes back for the next connection.
fn noticed_once_per_connection(
  without: ConnSnapshot,
  first: ConnSnapshot,
  id: &'static str,
  close: &'static str,
  cx: &mut TestAppContext,
) {
  let (core, mut vcx) = open(without, unlocked(), cx);
  assert!(vcx.debug_bounds(id).is_none());
  core.conn.send_replace(first.clone());
  draw(&mut vcx);
  assert!(vcx.debug_bounds(id).is_some());
  click(&mut vcx, close);
  assert!(vcx.debug_bounds(id).is_none());
  let reconnecting = ConnSnapshot {
    phase: Phase::Reconnecting {
      retry: 1,
      gives_up_at: 0,
    },
    ..first.clone()
  };
  for conn in [reconnecting, first.clone()] {
    core.conn.send_replace(conn);
    draw(&mut vcx);
    assert!(vcx.debug_bounds(id).is_none());
  }
  core.conn.send_replace(ConnSnapshot { seq: 2, ..first });
  draw(&mut vcx);
  assert!(vcx.debug_bounds(id).is_some());
}

#[gpui_kit::test]
fn a_gateway_the_native_engine_cannot_serve_is_noticed_once_per_connection(cx: &mut TestAppContext) {
  let (other_reason, unsupported) = (skipped(None), skipped(Some("no common TLS version")));
  noticed_once_per_connection(
    other_reason,
    unsupported,
    "engine-skipped",
    "button-engine-skipped-close",
    cx,
  );
}

#[gpui_kit::test]
fn an_engine_that_goes_away_is_noticed_once_per_connection(cx: &mut TestAppContext) {
  let [without, first] = [None, Some(TunnelEngine::Native)].map(|advised| advises(connected(), advised));
  noticed_once_per_connection(without, first, "engine-advice", "button-engine-advice-close", cx);
}

/// openconnect without advice is openconnect where a choice would change nothing.
#[gpui_kit::test]
fn only_the_advice_to_choose_native_is_shown(cx: &mut TestAppContext) {
  let (core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  for (advised, shown) in [
    (None, false),
    (Some(TunnelEngine::Openconnect), false),
    (Some(TunnelEngine::Native), true),
  ] {
    core.conn.send_replace(advises(connected(), advised));
    draw(&mut vcx);
    assert_eq!(vcx.debug_bounds("engine-advice").is_some(), shown, "{advised:?}");
  }
}

#[gpui_kit::test]
fn two_notices_show_together_and_close_apart(cx: &mut TestAppContext) {
  let both = advises(skipped(Some("no common TLS version")), Some(TunnelEngine::Native));
  let (_core, mut vcx) = open(both, unlocked(), cx);
  let skipped = vcx.debug_bounds("engine-skipped").expect("the skipped gateway");
  let advice = vcx.debug_bounds("engine-advice").expect("the advice");
  assert!(skipped.bottom() < advice.top());
  click(&mut vcx, "button-engine-skipped-close");
  assert!(vcx.debug_bounds("engine-skipped").is_none() && vcx.debug_bounds("engine-advice").is_some());
  click(&mut vcx, "button-engine-advice-close");
  assert!(vcx.debug_bounds("engine-advice").is_none());
}

/// A certificate as Windows lists it.
fn windows_cert(container: &str) -> CertInfo {
  CertInfo {
    id: container.into(),
    name: "Alice Example".into(),
    issuer: "Example CA".into(),
    expiry: "2099-06-30".into(),
    ..CertInfo::default()
  }
}

/// The list of a question for a PIN that can be answered: without one Windows has nothing to use.
fn usual_certs() -> Vec<CertInfo> {
  if cfg!(windows) {
    vec![windows_cert("one")]
  } else {
    Vec::new()
  }
}

/// Every language, with the text as wide as on the screen.
fn in_every_language(test: impl Fn(Locale, &mut TestAppContext)) {
  for locale in Locale::ALL {
    with_locale(locale, || test(locale, &mut real_text()));
  }
}

/// The scales that Windows offers for a screen, up to 225 %.
const SCALES: [f32; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25];
const NOTHING: [f32; SCALES.len()] = [0.; SCALES.len()];

/// What the main window has to scroll for at each of [`SCALES`]. Every length is rounded to the pixels of
/// the screen, so the sum differs a little between them.
fn hidden(vcx: &mut VisualTestContext) -> [f32; SCALES.len()] {
  SCALES.map(|scale| {
    vcx.simulate_scale_factor_change(scale);
    draw(vcx);
    let view = view(vcx);
    f32::from(view.read_with(vcx, |view, _| view.scroll.max_offset().y))
  })
}

/// With an update to install.
fn update() -> AppSnapshot {
  let mut app = unlocked();
  app.updates.app = Some(Ok(Release {
    version: "99.0.0".into(),
    url: String::new(),
  }));
  app
}

/// Beside all the buttons that the header can have, in the design of this system.
#[test]
fn no_state_is_cut_in_the_header() {
  let ended = ConnSnapshot {
    ended: Some(DisconnectReason::Dropped {
      retries: 1,
      failure: None,
    }),
    ..ConnSnapshot::default()
  };
  let phases = [
    Phase::Authenticating,
    Phase::Connected,
    Phase::Disconnecting { cancelling: false },
    Phase::Reconnecting {
      retry: 1,
      gives_up_at: 0,
    },
  ];
  let states = phases.map(|phase| ConnSnapshot { phase, ..connected() });
  let states: Vec<_> = states.into_iter().chain([ConnSnapshot::default(), ended]).collect();
  in_every_language(|locale, cx| {
    let (core, mut vcx) = open_in(locale, ConnSnapshot::default(), update(), cx);
    for conn in &states {
      core.conn.send_replace(conn.clone());
      let word = i18n::status_short(conn);
      for scale in SCALES {
        vcx.simulate_scale_factor_change(scale);
        draw(&mut vcx);
        let place = vcx.debug_bounds("status-text").expect("the state");
        let needs = vcx.update(|window, _| {
          let run = TextRun {
            font: font(UI_FAMILY),
            ..window.text_style().to_run(word.len())
          };
          let shaped = window
            .text_system()
            .shape_line(word.into(), text_px(11.5), &[run], None);
          shaped.width()
        });
        // A length is drawn in whole pixels of the screen.
        assert!(
          place.size.width + exact(1. / scale) >= needs,
          "{locale:?} {word} at {scale}: {place:?} for {needs:?}"
        );
      }
    }
  });
}

/// Two notices, or one and the update banner.
#[test]
fn two_notices_leave_the_connection_in_a_window_of_full_height() {
  let one = skipped(Some("no common TLS version"));
  let both = advises(one.clone(), Some(TunnelEngine::Native));
  for (case, conn, app) in [("both", both, unlocked()), ("banner", one, update())] {
    in_every_language(|locale, cx| {
      let (_core, mut vcx) = open_in(locale, conn.clone(), app.clone(), cx);
      assert_eq!(hidden(&mut vcx), NOTHING, "{case} {locale:?}: nothing to scroll to");
    });
  }
}

/// The fullest screens before a connection: a card that is not there, a script that is not allowed, an update.
#[test]
fn a_full_identity_fits_in_a_window_of_full_height() {
  let mut card = unlocked();
  card.identities[0].auth_method = AuthMethod::SmartCard;
  card.identities[0].smart_card = Some(SmartCardRef {
    module_path: String::new(),
    cert_id: "03".into(),
    cert_manufacturer: String::new(),
  });
  let mut script = unlocked();
  script.identities[0].vpnc_script_rejected = true;
  for (case, app) in [("card", &card), ("script", &script), ("update", &update())] {
    in_every_language(|locale, cx| {
      let (_core, mut vcx) = open_in(locale, ConnSnapshot::default(), app.clone(), cx);
      view(&mut vcx).update(&mut vcx, |view, cx| {
        if let Some(chips) = view.local.chips.as_mut() {
          chips.found = Some(None);
        }
        cx.notify();
      });
      assert_eq!(hidden(&mut vcx), NOTHING, "{case} {locale:?}: nothing to scroll to");
    });
  }
}

/// The line below a card's title is cut after its first line in the full design and after its second in the
/// compact one. The texts of the catalog fit in that, and the card in the window.
#[test]
fn the_explanation_on_a_card_fits_in_the_two_lines_of_the_compact_design() {
  if !COMPACT {
    return;
  }
  let identity = "Main office, smart card";
  let gateways = ["ams", "fra", "lon", "nyc", "sin"].map(|name| GatewayRow {
    gateway: Gateway {
      name: name.into(),
      address: format!("{name}.example.com"),
    },
    latency: Latency::Pending,
  });
  let pin = Challenge::Pin {
    card: "YubiKey 5".into(),
    module: String::new(),
    certs: usual_certs(),
    preselect: None,
    missing: false,
  };
  let gateway = Challenge::Gateway {
    prompt_id: 1,
    preferred: String::new(),
    gateways: gateways.to_vec(),
  };
  for card in [&pin, &gateway] {
    in_every_language(|locale, cx| {
      let conn = ConnSnapshot {
        identity: Some(identity.into()),
        ..challenge(card.clone())
      };
      let (_core, mut vcx) = open_in(locale, conn, unlocked(), cx);
      let size = vcx
        .debug_bounds("chal-sub")
        .expect("the card says what it is about")
        .size;
      let text = match card {
        Challenge::Pin { card, .. } => i18n::pin_prompt_device(card),
        _ => i18n::gw_sub(identity),
      };
      let lines = vcx.update(|window, _| {
        let run = TextRun {
          font: font(UI_FAMILY),
          ..window.text_style().to_run(text.len())
        };
        let shaped = window
          .text_system()
          .shape_text(text.into(), text_px(11.5), &[run], Some(size.width), None);
        shaped.expect("the text is shaped")[0].wrap_boundaries().len() + 1
      });
      let drawn = f32::from(size.height) / (text_size(11.5) * LINE_HEIGHT_TEXT);
      assert!(lines <= 2, "{locale:?}: {lines} lines");
      assert_eq!(drawn.round(), lines as f32, "{locale:?}: every line is drawn");
      assert_eq!(hidden(&mut vcx), NOTHING, "{locale:?}: nothing to scroll to");
    });
  }
}

/// A list that is cut goes on visibly: not between two rows, where it looks complete.
#[test]
fn the_fourth_gateway_shows_that_the_list_goes_on() {
  let gateways = ["ams", "fra", "lon"].map(|name| GatewayRow {
    gateway: Gateway {
      name: name.into(),
      address: format!("{name}.example.com"),
    },
    latency: Latency::Pending,
  });
  let conn = challenge(Challenge::Gateway {
    prompt_id: 1,
    preferred: String::new(),
    gateways: gateways.to_vec(),
  });
  let (_core, mut vcx) = open(conn, unlocked(), &mut real_text());
  let list = vcx.debug_bounds("gateway-list").expect("the list");
  let fourth = vcx
    .debug_bounds("gateway-lon.example.com")
    .expect("automatic and three gateways");
  let shown = (list.bottom() - fourth.top()) / fourth.size.height;
  assert!(shown > 0.4, "{shown} of the fourth row");
}

/// The hero gives the reason, so the footer does not repeat it.
#[gpui_kit::test]
fn the_footer_leaves_an_unsupported_gateway_to_the_hero(cx: &mut TestAppContext) {
  let (_core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  let view = view(&mut vcx);
  let log = |unsupported: Option<&str>, dropped: bool| {
    let failure = Failure {
      kind: FailureKind::TunnelFailed,
      detail: "the detail".into(),
      server: None,
      unsupported: unsupported.map(str::to_owned),
    };
    let ended = if dropped {
      DisconnectReason::Dropped {
        retries: 1,
        failure: Some(failure),
      }
    } else {
      DisconnectReason::Failed { failure }
    };
    [false, true].map(|has_proxy| {
      let conn = ConnSnapshot {
        has_proxy,
        ended: Some(ended.clone()),
        ..ConnSnapshot::default()
      };
      view.read_with(&vcx, |view, _| view.footer_log(&conn).0.to_string())
    })
  };
  for dropped in [false, true] {
    assert_eq!(log(None, dropped), ["the detail"; 2]);
    assert_eq!(log(Some("no common TLS version"), dropped), [""; 2]);
  }
}

#[gpui_kit::test]
fn the_footer_leaves_a_refused_proxy_to_the_hero(cx: &mut TestAppContext) {
  let (_core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  let conn = ConnSnapshot {
    ended: Some(DisconnectReason::Failed {
      failure: Failure {
        kind: FailureKind::Internal,
        detail: ProxyRefusal::Backend.to_string(),
        server: None,
        unsupported: None,
      },
    }),
    proxy_refused: Some(ProxyRefusal::Backend),
    ..ConnSnapshot::default()
  };
  let log = view(&mut vcx).read_with(&vcx, |view, _| view.footer_log(&conn).0.to_string());
  assert_eq!(log, "");
}

#[gpui_kit::test]
fn enter_in_the_lock_field_unlocks(cx: &mut TestAppContext) {
  let mut app = unlocked();
  app.vault.unlocked = false;
  let (mut core, mut vcx) = open(ConnSnapshot::default(), app, cx);
  sent(&mut core.sent);
  type_and_enter(&mut vcx, "lock-pin", "123456");
  assert_eq!(sent(&mut core.sent), ["unlock"]);
  let typed = core
    .store
    .read_with(&vcx, |store, _| store.ui.typed.lock_pin.to_string());
  assert_eq!(
    typed, "123456",
    "the field keeps its PIN until the vault opens (ui-main 9.2)"
  );
}

#[gpui_kit::test]
fn setup_checks_the_pins_before_it_creates_the_vault(cx: &mut TestAppContext) {
  let mut app = unlocked();
  app.vault = Default::default();
  let (mut core, mut vcx) = open(ConnSnapshot::default(), app, cx);
  sent(&mut core.sent);
  type_and_enter(&mut vcx, "setup-pin", "12");
  let error = view(&mut vcx).read_with(&vcx, |view, _| view.local.setup_error);
  assert_eq!(error, Some(SetupError::TooShort));
  type_and_enter(&mut vcx, "setup-pin", "34");
  type_and_enter(&mut vcx, "setup-confirm", "1243");
  let error = view(&mut vcx).read_with(&vcx, |view, _| view.local.setup_error);
  assert_eq!(error, Some(SetupError::Mismatch));
  assert!(sent(&mut core.sent).is_empty());
  click(&mut vcx, "setup-confirm");
  vcx.simulate_keystrokes("backspace backspace");
  vcx.simulate_input("34");
  click(&mut vcx, "button-create-vault");
  assert_eq!(sent(&mut core.sent), ["create_vault"]);
}

#[gpui_kit::test]
fn the_footer_connects_the_selected_identity_and_disconnects(cx: &mut TestAppContext) {
  let (mut core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  sent(&mut core.sent);
  click(&mut vcx, "button-action");
  assert_eq!(sent(&mut core.sent), ["connect"]);
  core.conn.send_replace(connected());
  draw(&mut vcx);
  click(&mut vcx, "button-action");
  assert_eq!(sent(&mut core.sent), ["disconnect"]);
}

#[gpui_kit::test]
fn details_open_and_close_with_their_polling(cx: &mut TestAppContext) {
  let (mut core, mut vcx) = open(connected(), unlocked(), cx);
  sent(&mut core.sent);
  click(&mut vcx, "button-details");
  let route = core.store.read_with(&vcx, |store, _| store.ui.main_route);
  assert_eq!(route, MainRoute::Details);
  assert_eq!(sent_detail(&mut core.sent), ["set_details_open true"]);
  click(&mut vcx, "button-details-view-back");
  let route = core.store.read_with(&vcx, |store, _| store.ui.main_route);
  assert_eq!(route, MainRoute::Status);
  assert_eq!(sent_detail(&mut core.sent), ["set_details_open false"]);
}

#[gpui_kit::test]
fn details_stop_their_polling_when_the_connection_ends(cx: &mut TestAppContext) {
  let (mut core, mut vcx) = open(connected(), unlocked(), cx);
  click(&mut vcx, "button-details");
  sent(&mut core.sent);
  core.conn.send_replace(ConnSnapshot::default());
  draw(&mut vcx);
  let route = core.store.read_with(&vcx, |store, _| store.ui.main_route);
  assert_eq!(route, MainRoute::Status);
  assert_eq!(sent_detail(&mut core.sent), ["set_details_open false"]);
}

#[gpui_kit::test]
fn the_mfa_card_answers_once_per_prompt_and_clears_its_field(cx: &mut TestAppContext) {
  let mfa = challenge(Challenge::Mfa {
    prompt_id: 7,
    message: "Enter the code".into(),
  });
  let (mut core, mut vcx) = open(mfa, unlocked(), cx);
  sent(&mut core.sent);
  type_and_enter(&mut vcx, "mfa-field", "push");
  assert_eq!(sent_detail(&mut core.sent), ["answer mfa"]);
  assert_eq!(text(&mut vcx, Secret::Mfa), (String::new(), String::new()));
  let mut vcx = recreate(&mut vcx, cx);
  type_and_enter(&mut vcx, "mfa-field", "again");
  assert!(
    sent(&mut core.sent).is_empty(),
    "the next answer waits for the next prompt, also in a new window"
  );
  core.conn.send_replace(challenge(Challenge::Mfa {
    prompt_id: 8,
    message: String::new(),
  }));
  draw(&mut vcx);
  vcx.simulate_keystrokes("enter");
  draw(&mut vcx);
  assert_eq!(sent(&mut core.sent), ["answer"]);
}

#[gpui_kit::test]
fn the_pin_card_asks_for_a_pin_before_it_answers(cx: &mut TestAppContext) {
  let pin = challenge(Challenge::Pin {
    card: "piv_II".into(),
    module: "/usr/lib64/opensc-pkcs11.so".into(),
    certs: usual_certs(),
    preselect: None,
    missing: false,
  });
  let (mut core, mut vcx) = open(pin, unlocked(), cx);
  sent(&mut core.sent);
  type_and_enter(&mut vcx, "pin-field", "");
  let error = view(&mut vcx).read_with(&vcx, |view, _| view.local.pin_error);
  assert_eq!(error, Some(PinError::Enter));
  assert!(sent(&mut core.sent).is_empty());
  type_and_enter(&mut vcx, "pin-field", "123456");
  assert_eq!(sent(&mut core.sent), ["answer"]);
  let error = view(&mut vcx).read_with(&vcx, |view, _| view.local.pin_error);
  assert_eq!(error, None, "typing cleared the error");
  assert_eq!(text(&mut vcx, Secret::Pin), (String::new(), String::new()));
}

#[cfg(windows)]
#[gpui_kit::test]
fn a_pin_waits_for_a_certificate_that_windows_lists(cx: &mut TestAppContext) {
  let none = challenge(Challenge::Pin {
    card: String::new(),
    module: String::new(),
    certs: Vec::new(),
    preselect: None,
    missing: true,
  });
  let (mut core, mut vcx) = open(none, unlocked(), cx);
  sent(&mut core.sent);
  type_and_enter(&mut vcx, "pin-field", "123456");
  let error = view(&mut vcx).read_with(&vcx, |view, _| view.local.pin_error);
  assert_eq!(error, Some(PinError::PickCert));
  assert!(sent(&mut core.sent).is_empty(), "there is nothing to sign with");
}

/// Both lines say why the question is there, in place of the usual one, so they have to fit where that does.
#[cfg(windows)]
#[test]
fn a_question_about_a_certificate_fits_in_every_language() {
  for (certs, text) in [
    (vec![], i18n::pin_no_certs_windows as fn() -> &'static str),
    (vec![windows_cert("one")], i18n::manager_cert_missing_windows),
  ] {
    in_every_language(|locale, cx| {
      let conn = challenge(Challenge::Pin {
        card: String::new(),
        module: String::new(),
        certs: certs.clone(),
        preselect: None,
        missing: true,
      });
      let (_core, mut vcx) = open_in(locale, conn, unlocked(), cx);
      let size = vcx.debug_bounds("chal-sub").expect("the card says why").size;
      let text = text();
      let lines = vcx.update(|window, _| {
        let run = TextRun {
          font: font(UI_FAMILY),
          ..window.text_style().to_run(text.len())
        };
        let shaped = window
          .text_system()
          .shape_text(text.into(), text_px(11.5), &[run], Some(size.width), None);
        shaped.expect("the text is shaped")[0].wrap_boundaries().len() + 1
      });
      let drawn = f32::from(size.height) / (text_size(11.5) * LINE_HEIGHT_TEXT);
      assert_eq!(
        drawn.round(),
        lines as f32,
        "{locale:?}: every line of {text:?} is drawn"
      );
      assert_eq!(hidden(&mut vcx), NOTHING, "{locale:?}: nothing to scroll to");
    });
  }
}

#[gpui_kit::test]
fn the_gateway_picker_starts_on_the_preferred_gateway(cx: &mut TestAppContext) {
  use gp_client_core::session::snapshot::{GatewayRow, Latency};
  let rows = vec![
    GatewayRow {
      gateway: Gateway {
        name: "EU-West".into(),
        address: "gw1.example.com".into(),
      },
      latency: Latency::Pending,
    },
    GatewayRow {
      gateway: Gateway {
        name: "US-East".into(),
        address: "gw2.example.com".into(),
      },
      latency: Latency::Millis(20),
    },
  ];
  let gateway = challenge(Challenge::Gateway {
    prompt_id: 3,
    preferred: "gw2.example.com".into(),
    gateways: rows.clone(),
  });
  let (mut core, mut vcx) = open(gateway, unlocked(), cx);
  sent(&mut core.sent);
  let chosen = view(&mut vcx).read_with(&vcx, |view, cx| view.chosen_gateway("gw2.example.com", &rows, cx));
  assert_eq!(chosen, GatewayChoice::Address("gw2.example.com".into()));
  click(&mut vcx, "check-gw-always");
  click(&mut vcx, "button-gw-continue");
  assert_eq!(
    sent_detail(&mut core.sent),
    ["answer gateway gw2.example.com always=true"]
  );
  core.conn.send_replace(challenge(Challenge::Gateway {
    prompt_id: 4,
    preferred: "gw2.example.com".into(),
    gateways: rows.clone(),
  }));
  draw(&mut vcx);
  click(&mut vcx, "gateway-");
  let chosen = view(&mut vcx).read_with(&vcx, |view, cx| view.chosen_gateway("gw2.example.com", &rows, cx));
  assert_eq!(
    chosen,
    GatewayChoice::Automatic,
    "Automatic stays picked over the preferred gateway"
  );
  click(&mut vcx, "check-gw-always");
  let always = core.store.read_with(&vcx, |store, _| store.ui.prompt.always);
  assert!(!always, "Automatic has no gateway to always use");
  click(&mut vcx, "button-gw-continue");
  assert_eq!(sent_detail(&mut core.sent), ["answer gateway_auto"]);
}

#[gpui_kit::test]
fn re_check_asks_core_for_the_gate(cx: &mut TestAppContext) {
  let mut app = unlocked();
  app.system.gate = Some(BackendGate::TooNew);
  let (mut core, mut vcx) = open(ConnSnapshot::default(), app, cx);
  sent(&mut core.sent);
  click(&mut vcx, "button-recheck");
  let backend = |vcx: &mut VisualTestContext| {
    core
      .store
      .read_with(vcx, |store, _| (store.ui.backend.checking, store.ui.backend.turned))
  };
  assert_eq!(backend(&mut vcx), (true, Some(true)));
  assert_eq!(sent(&mut core.sent), ["check_backend"]);
  draw(&mut vcx);
  assert_eq!(
    backend(&mut vcx),
    (false, Some(true)),
    "the unserved core dropped its reply, which ends the check"
  );
  vcx.executor().advance_clock(RECHECK_RESET);
  draw(&mut vcx);
  assert_eq!(backend(&mut vcx), (false, Some(false)), "the glyph turns back");
  vcx.executor().advance_clock(T_RECHECK_ROTATE);
  draw(&mut vcx);
  assert_eq!(backend(&mut vcx), (false, None), "and rests");
}

/// One installer brings the app and the service, so the screens say to run it, and lead to it: the app gets it itself
/// when there is a newer release, or opens the page with the releases.
#[cfg(windows)]
#[gpui_kit::test]
fn the_backend_screens_offer_nothing_but_the_installer(cx: &mut TestAppContext) {
  let (core, mut vcx) = open(ConnSnapshot::default(), unlocked(), cx);
  assert!(!core.app.borrow().system.install_options.is_empty());
  for (gate, newer, button) in [
    (BackendGate::Missing, false, Some("button-get-installer")),
    (BackendGate::Missing, true, Some("button-update-app")),
    (BackendGate::TooOld, false, Some("button-get-installer")),
    (BackendGate::TooOld, true, Some("button-update-app")),
    (BackendGate::TooNew, false, Some("button-update-app")),
    (BackendGate::TooNew, true, Some("button-update-app")),
    (BackendGate::Untrusted, true, None),
  ] {
    core.app.send_modify(|app| {
      app.system.gate = Some(gate);
      app.updates.app = newer.then(|| {
        Ok(Release {
          version: "99.0.0".into(),
          url: String::new(),
        })
      });
    });
    draw(&mut vcx);
    assert!(vcx.debug_bounds("button-recheck").is_some(), "{gate:?}");
    for id in [
      "dropdown-system-type",
      "button-install",
      "button-copy-all",
      "button-update-copy",
    ] {
      assert!(vcx.debug_bounds(id).is_none(), "{gate:?} {id}");
    }
    for id in ["button-get-installer", "button-update-app"] {
      assert_eq!(vcx.debug_bounds(id).is_some(), button == Some(id), "{gate:?} {id}");
    }
  }
}

#[gpui_kit::test]
#[cfg_attr(windows, ignore = "the installer of Windows brings the service")]
fn an_install_keeps_running_and_shows_its_outcome_in_a_new_window(cx: &mut TestAppContext) {
  let mut app = unlocked();
  app.system.gate = Some(BackendGate::Missing);
  app.system.install_options = vec![gp_client_core::system::InstallOption {
    kind: gp_client_core::system::InstallKind::Dnf,
    steps: Vec::new(),
  }];
  let (mut core, mut vcx) = open(ConnSnapshot::default(), app, cx);
  sent(&mut core.sent);
  click(&mut vcx, "button-install");
  let install = |vcx: &mut VisualTestContext| core.store.read_with(vcx, |store, _| store.ui.backend.install.clone());
  assert_eq!(install(&mut vcx), Some(Install::Asking));
  let mut vcx = recreate(&mut vcx, cx);
  assert_eq!(install(&mut vcx), Some(Install::Asking));
  click(&mut vcx, "button-install");
  assert_eq!(
    sent(&mut core.sent),
    ["install_backend"],
    "the new window does not start a second install"
  );
  draw(&mut vcx);
  assert_eq!(
    install(&mut vcx),
    Some(Install::Done(InstallOutcome::Failed { detail: String::new() })),
    "the dropped reply ends the install as failed"
  );
}

#[gpui_kit::test]
fn a_prompt_opens_the_main_window_on_its_card(cx: &mut TestAppContext) {
  let core = start_with(ConnSnapshot::default(), unlocked(), cx);
  cx.run_until_parked();
  assert!(!cx.update(|cx| windows::is_open(Surface::Main, cx)));
  core.conn.send_replace(challenge(Challenge::Mfa {
    prompt_id: 1,
    message: String::new(),
  }));
  cx.run_until_parked();
  assert!(cx.update(|cx| windows::is_open(Surface::Main, cx)));
  let window = cx
    .update(|cx| cx.windows())
    .into_iter()
    .next()
    .expect("the main window is open");
  let mut vcx = VisualTestContext::from_window(window, cx);
  draw(&mut vcx);
  assert!(vcx.debug_bounds("button-mfa-verify").is_some());
}
