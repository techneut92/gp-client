//! Headless tests of the settings window: the rail, the keys, the saves and their toast, the update
//! flows on a served core with every outcome it gives (design 7.2), and the copies.

#[cfg(windows)]
use std::io;
use std::path::Path;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::AtomicI32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gp_client_core::config::{ConfigError, InterfaceSize, LocaleChoice, TrayIcon};
use gp_client_core::identity::AuthMethod;
use gp_client_core::session::snapshot::{AppSnapshot, IdentitySummary, Phase};
use gp_client_core::system::test_support::{
  Answer, FakeHost, INSTALL, Reply, SELF_UPDATE, Served, Server, app_releases, backend_releases, bundle, fedora,
  fedora_atomic, for_backend, serve,
};
#[cfg(windows)]
use gp_client_core::system::test_support::{program_release, windows as windows_host};
use gp_client_core::system::{
  APP_VERSION, BackendGate, BackendInfo, InstallKind, InstallOutcome, Release, RestartKind, RunningAs,
  SelfUpdateOutcome,
};
use gpui_kit::{
  Bounds, Entity, Font, FontWeight, Modifiers, Pixels, TestAppContext, TextRun, VisualTestContext, base, font, point,
  size,
};

use super::SettingsView;
use super::about::{self, run_message};
use super::support::ETH_ADDR;
use crate::i18n::{self, Locale, with_locale};
use crate::store::headless::{Core, english, real_text, start};
use crate::store::{self, SettingsTab, Store, UiState, UpdateRun, UpdateStep};
use crate::theme::fonts::UI_FAMILY;
use crate::theme::tokens::{LINE_HEIGHT_TEXT, W600};
use crate::theme::{self, drawn, exact, motion, px, text_px, text_size};
use crate::views::{SurfaceView, pinned};
use crate::windows::{self, Surface};

const METHODS: [AuthMethod; 5] = [
  AuthMethod::Password,
  AuthMethod::SmartCard,
  AuthMethod::CertFile,
  AuthMethod::Saml,
  AuthMethod::Auto,
];

/// How long core may take, in real time, on its own threads.
const WAIT: Duration = Duration::from_secs(20);

/// The settings window over `backing`, the core side of the test.
struct Window<B> {
  backing: B,
  store: Entity<Store>,
  view: Entity<SettingsView>,
  vcx: VisualTestContext,
}

/// A served core (design 7.2): core's store and system task on a fake host, with its release server on
/// loopback, on a runtime of their own.
struct Live {
  _runtime: tokio::runtime::Runtime,
  served: Served,
  server: Server,
  _locale: i18n::GlobalLocale,
}

fn identity(name: &str, auth_method: AuthMethod) -> IdentitySummary {
  IdentitySummary {
    name: name.into(),
    portal: "vpn.example.com".into(),
    auth_method,
    as_gateway: false,
    username: "alice".into(),
    cert_file_name: None,
    smart_card: None,
    vpnc_script_rejected: false,
    tunnel_rekey: None,
    proxy: Ok(None),
  }
}

fn release(version: &str) -> Release {
  Release {
    version: version.into(),
    url: format!("https://github.com/techneut92/gp-client/releases/tag/v{version}"),
  }
}

fn running_backend() -> BackendInfo {
  BackendInfo {
    version: "1.7.0 (abcdef123)".into(),
    protocol: (5, 6),
    features: Vec::new(),
  }
}

/// An unlocked vault with two identities, a keyring, backend 1.7.0 from dnf and both lookups
/// answered with `app` and `backend`.
fn snapshot(app: &str, backend: &str) -> AppSnapshot {
  let mut snapshot = english();
  snapshot.vault.exists = true;
  snapshot.vault.unlocked = true;
  snapshot.keyring_available = true;
  snapshot.identities = vec![
    identity("Work", AuthMethod::Saml),
    identity("Lab", AuthMethod::Password),
  ];
  snapshot.system.gate = Some(BackendGate::Ok);
  snapshot.system.backend = Some(running_backend());
  snapshot.system.install_kind = Some(InstallKind::Dnf);
  snapshot.system.running_as = Some(RunningAs::Package { from_repository: true });
  snapshot.updates.app = Some(Ok(release(app)));
  snapshot.updates.backend = Some(Ok(release(backend)));
  snapshot.updates.backend_known = Some(release(backend));
  snapshot
}

fn up_to_date() -> AppSnapshot {
  snapshot(APP_VERSION, "1.7.0")
}

/// The next minor release of GP Client.
fn newer_app() -> String {
  let mut parts = APP_VERSION.split(['.', '-']);
  let major = parts.next().expect("a major version");
  let minor: u32 = parts
    .next()
    .and_then(|minor| minor.parse().ok())
    .expect("a minor version");
  format!("{major}.{}.0", minor + 1)
}

fn open(app: AppSnapshot, tab: SettingsTab, cx: &mut TestAppContext) -> Window<Core> {
  open_with(app, UiState::default(), tab, cx)
}

/// Opens on `tab` with the store's UI state `ui`, as the capture runner seeds it.
fn open_with(app: AppSnapshot, ui: UiState, tab: SettingsTab, cx: &mut TestAppContext) -> Window<Core> {
  let core = start(app, cx);
  let store = core.store.clone();
  cx.update(|cx| {
    store.update(cx, |store, _| {
      store.ui = UiState {
        settings_tab: tab,
        ..ui
      }
    })
  });
  attach(core, store, cx)
}

/// Opens on `tab` over a served core on `host`, whose release server answers with `reply`, once core
/// has detected the host, answered its first lookup and taken English.
fn open_served(
  host: FakeHost,
  reply: impl Fn(&str) -> Reply + Send + Sync + 'static,
  tab: SettingsTab,
  cx: &mut TestAppContext,
) -> Window<Live> {
  cx.executor().allow_parking();
  let runtime = tokio::runtime::Builder::new_multi_thread()
    .worker_threads(2)
    .enable_all()
    .build()
    .expect("a runtime");
  let server = runtime.block_on(serve(reply));
  let served = {
    let _on = runtime.enter();
    Served::start(host, &server.url(), Duration::from_secs(10))
  };
  served.core.set_locale(LocaleChoice::Fixed("en".into()));
  let (store, locale) = store::headless::serve(served.core.clone(), cx);
  cx.update(|cx| store.update(cx, |store, _| store.ui.settings_tab = tab));
  let live = Live {
    _runtime: runtime,
    served,
    server,
    _locale: locale,
  };
  let mut w = attach(live, store, cx);
  settle(&mut w, "core ready", |store, _| {
    let app = &store.app;
    app.config.locale.as_deref() == Some("en")
      && app.system.running_as.is_some()
      && app.updates.app.is_some()
      && !app.updates.checking
  });
  w
}

/// GP Client `app` and the backend `backend` as the latest releases.
fn releases(app: String, backend: &'static str) -> impl Fn(&str) -> Reply + Send + Sync + 'static {
  move |path| {
    let page = if for_backend(path) {
      backend_releases(&[backend])
    } else {
      app_releases(&[&app])
    };
    Reply::Json(200, page)
  }
}

/// Shows the settings window over `store` and draws it.
fn attach<B>(backing: B, store: Entity<Store>, cx: &mut TestAppContext) -> Window<B> {
  cx.update(crate::widgets::init);
  let (view, vcx) = shown_window(cx);
  let mut w = Window {
    backing,
    store,
    view,
    vcx,
  };
  draw(&mut w.vcx);
  w
}

fn shown_window(cx: &mut TestAppContext) -> (Entity<SettingsView>, VisualTestContext) {
  with_locale(Locale::En, || cx.update(|cx| windows::show(Surface::Settings, cx)));
  cx.run_until_parked();
  let handle = cx
    .windows()
    .into_iter()
    .find(|handle| {
      handle
        .update(cx, |_, window, cx| {
          let view = base::Root::read(window, cx).view().clone().downcast::<SurfaceView>();
          view.is_ok_and(|view| {
            view
              .read(cx)
              .content
              .clone()
              .is_some_and(|content| content.downcast::<SettingsView>().is_ok())
          })
        })
        .unwrap_or(false)
    })
    .expect("settings is open");
  let view = handle
    .update(cx, |_, window, cx| base::Root::read(window, cx).view().clone())
    .expect("the window is open")
    .downcast::<SurfaceView>()
    .expect("the window shows a surface");
  let view = cx
    .read(|cx| view.read(cx).content.clone())
    .expect("settings has a view")
    .downcast::<SettingsView>()
    .expect("the settings view");
  (view, VisualTestContext::from_window(handle, cx))
}

/// What `show` does where the window is open but not focused: it opens anew (G11).
fn re_create<B>(w: &mut Window<B>) {
  let mut cx = w.vcx.cx.clone();
  cx.executor().advance_clock(Duration::from_secs(1));
  cx.run_until_parked();
  let old = w.view.clone();
  let (view, vcx) = shown_window(&mut cx);
  assert_ne!(view, old, "a new window");
  w.view = view;
  w.vcx = vcx;
  draw(&mut w.vcx);
}

fn draw(vcx: &mut VisualTestContext) {
  vcx.run_until_parked();
  vcx.update(|window, cx| window.draw(cx).clear(cx));
}

/// Draws until `done` holds; a served core answers on its own threads, in real time.
fn settle<B>(w: &mut Window<B>, what: &str, mut done: impl FnMut(&Store, &SettingsView) -> bool) {
  let deadline = Instant::now() + WAIT;
  loop {
    draw(&mut w.vcx);
    let (store, view) = (w.store.clone(), w.view.clone());
    if w.vcx.read(|cx| done(store.read(cx), view.read(cx))) {
      return;
    }
    assert!(Instant::now() < deadline, "{what} within {WAIT:?}");
    thread::sleep(Duration::from_millis(10));
  }
}

fn shown<B>(w: &mut Window<B>, selector: &'static str) -> bool {
  w.vcx.debug_bounds(selector).is_some()
}

fn click<B>(w: &mut Window<B>, selector: &'static str) {
  let at = w
    .vcx
    .debug_bounds(selector)
    .unwrap_or_else(|| panic!("{selector} is drawn"))
    .center();
  w.vcx.simulate_click(at, Modifiers::none());
  draw(&mut w.vcx);
}

/// "Update all", with the second click that an update of the backend takes on Windows.
fn click_update<B>(w: &mut Window<B>) {
  let backend = store_of(w, |store| {
    about::plan(&store.app, &store.ui.settings_update).backend.is_some()
  });
  click(w, "button-settings-update-all");
  if cfg!(windows) && backend {
    assert!(!run(w).running(), "it asks first");
    click(w, "button-settings-update-all");
  }
}

fn scroll_to<B>(w: &mut Window<B>, tab: SettingsTab, y: f32) {
  let handle = read(w, |view| view.scroll[&tab].clone());
  handle.set_offset(point(px(0.), px(y)));
  draw(&mut w.vcx);
}

fn advance<B>(w: &mut Window<B>, by: Duration) {
  w.vcx.executor().advance_clock(by);
  draw(&mut w.vcx);
}

fn read<B, R>(w: &mut Window<B>, f: impl FnOnce(&SettingsView) -> R) -> R {
  let view = w.view.clone();
  w.vcx.read(|cx| f(view.read(cx)))
}

fn store_of<B, R>(w: &mut Window<B>, f: impl FnOnce(&Store) -> R) -> R {
  let store = w.store.clone();
  w.vcx.read(|cx| f(store.read(cx)))
}

fn run<B>(w: &mut Window<B>) -> UpdateRun {
  store_of(w, |store| store.ui.settings_update.clone())
}

fn tab<B>(w: &mut Window<B>) -> SettingsTab {
  store_of(w, |store| store.ui.settings_tab)
}

fn open_now<B>(w: &mut Window<B>, surface: Surface) -> bool {
  w.vcx.read(|cx| windows::is_open(surface, cx))
}

fn toast_shown<B>(w: &mut Window<B>) -> bool {
  read(w, |view| view.toast.clone()).read_with(&w.vcx, |toast, _| toast.is_visible())
}

/// Waits for the toast, which shows when core answers the save, after the store has the new config.
fn wait_for_toast<B>(w: &mut Window<B>, what: &str) {
  let deadline = Instant::now() + WAIT;
  loop {
    draw(&mut w.vcx);
    if toast_shown(w) {
      return;
    }
    assert!(Instant::now() < deadline, "{what} within {WAIT:?}");
    thread::sleep(Duration::from_millis(10));
  }
}

/// The status line under the update rows and its selector, which carries its tone.
fn status_line<B>(w: &mut Window<B>) -> Option<(String, &'static str)> {
  let selector = ["settings-status-neutral", "settings-status-ok", "settings-status-error"]
    .into_iter()
    .find(|selector| shown(w, selector))?;
  let text = store_of(w, |store| run_message(&store.ui.settings_update))
    .map(|(text, _)| text)
    .or_else(|| read(w, |view| view.about.check_message.clone().map(|(text, _)| text)));
  Some((text.unwrap_or_default(), selector))
}

fn sent(w: &mut Window<Core>) -> Vec<&'static str> {
  std::iter::from_fn(|| w.backing.sent.try_next()).collect()
}

impl Window<Live> {
  fn host(&self) -> &FakeHost {
    &self.backing.served.host
  }

  fn root(&self) -> &Path {
    self.backing.served.root()
  }

  /// What the session actor writes once it read the gate: backend 1.7.0 runs.
  fn backend_runs(&mut self) {
    self.backing.served.publish(|app| {
      app.system.gate = Some(BackendGate::Ok);
      app.system.backend = Some(running_backend());
    });
    settle(self, "the gate published", |store, _| {
      store.app.system.backend.is_some()
    });
  }

  /// "Update all", run by core to its end.
  fn update_all(&mut self) -> UpdateRun {
    click_update(self);
    settle(self, "the run's end", |store, _| !store.ui.settings_update.running());
    run(self)
  }

  /// Whether the host ran a command `start` starts, as the fake host answers it: the last word a prefix.
  fn ran(&self, start: &[&str]) -> bool {
    let Some((last, first)) = start.split_last() else {
      return !self.host().calls().is_empty();
    };
    self.host().calls().iter().any(|call| {
      call.argv.len() >= start.len() && call.argv.starts_with(&words(first)) && call.argv[first.len()].starts_with(last)
    })
  }
}

fn words(start: &[&str]) -> Vec<String> {
  start.iter().map(|&word| word.to_owned()).collect()
}

#[gpui_kit::test]
fn the_window_opens_on_general_and_the_rail_switches_tabs(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::default(), cx);
  assert_eq!(tab(&mut w), SettingsTab::General, "S22");
  assert!(shown(&mut w, "switch-settings-run-at-startup"));
  assert!(sent(&mut w).is_empty(), "nothing at build");

  click(&mut w, "rail-about");
  assert_eq!(tab(&mut w), SettingsTab::About);
  assert_eq!(sent(&mut w), ["check_updates"], "About asks for a cached lookup");
  assert!(shown(&mut w, "button-settings-check-again"));

  click(&mut w, "rail-identities");
  assert_eq!(tab(&mut w), SettingsTab::Identities);
  assert!(shown(&mut w, "button-settings-identity-0"));
  click(&mut w, "rail-support");
  assert!(shown(&mut w, "button-settings-kofi"));
  assert!(sent(&mut w).is_empty());
}

#[gpui_kit::test]
fn escape_closes_the_window(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::General, cx);
  w.vcx.simulate_keystrokes("escape");
  w.vcx.run_until_parked();
  assert!(!open_now(&mut w, Surface::Settings));
}

#[gpui_kit::test]
fn escape_closes_an_open_language_list_before_the_window(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::General, cx);
  click(&mut w, "dropdown-language");
  let language = read(&mut w, |view| view.general.language.clone());
  assert!(language.read_with(&w.vcx, |state, _| state.is_open()));
  w.vcx.simulate_keystrokes("escape");
  draw(&mut w.vcx);
  assert!(!language.read_with(&w.vcx, |state, _| state.is_open()));
  assert!(open_now(&mut w, Surface::Settings));
  w.vcx.simulate_keystrokes("escape");
  w.vcx.run_until_parked();
  assert!(!open_now(&mut w, Surface::Settings));
  assert!(sent(&mut w).is_empty(), "no language chosen");
}

#[gpui_kit::test]
fn the_close_button_closes_the_window_and_drops_a_save_error(cx: &mut TestAppContext) {
  let ui = UiState {
    settings_save_error: Some(ConfigError::Write {
      detail: "read-only file system".into(),
    }),
    ..UiState::default()
  };
  let mut w = open_with(up_to_date(), ui, SettingsTab::General, cx);
  assert!(shown(&mut w, "settings-save-error"));
  re_create(&mut w);
  assert!(shown(&mut w, "settings-save-error"), "a re-created window keeps it");
  let at = w.vcx.debug_bounds("button-settings-close").expect("drawn").center();
  w.vcx.simulate_click(at, Modifiers::none());
  w.vcx.run_until_parked();
  assert!(!open_now(&mut w, Surface::Settings));
  assert_eq!(store_of(&mut w, |store| store.ui.settings_save_error.clone()), None);
}

#[gpui_kit::test]
fn a_saved_save_shows_the_toast_once(cx: &mut TestAppContext) {
  let ui = UiState {
    settings_saved: true,
    ..UiState::default()
  };
  let mut w = open_with(up_to_date(), ui, SettingsTab::General, cx);
  assert!(toast_shown(&mut w), "S10");
  assert!(!store_of(&mut w, |store| store.ui.settings_saved));
  advance(&mut w, motion::SAVED_TOAST_VISIBLE + motion::T_SAVED * 2);
  assert!(!toast_shown(&mut w));
  re_create(&mut w);
  assert!(!toast_shown(&mut w), "not again in a new window");
}

#[gpui_kit::test]
fn remember_unlock_is_off_and_disabled_without_a_keyring(cx: &mut TestAppContext) {
  let mut app = up_to_date();
  app.keyring_available = false;
  app.config.remember_unlock = true;
  let mut w = open(app, SettingsTab::General, cx);
  assert!(shown(&mut w, "settings-remember-unlock-unavailable"));
  assert!(!shown(&mut w, "settings-remember-unlock-desc"));
  let knob = w
    .vcx
    .debug_bounds("switch-settings-remember-unlock-knob")
    .expect("drawn");
  let track = w.vcx.debug_bounds("switch-settings-remember-unlock").expect("drawn");
  assert!(knob.center().x < track.center().x, "the knob is off");
  click(&mut w, "switch-settings-remember-unlock");
  assert!(sent(&mut w).is_empty(), "nothing saved");

  w.backing.app.send_modify(|app| app.keyring_available = true);
  advance(&mut w, motion::T_SWITCH * 2);
  draw(&mut w.vcx);
  assert!(shown(&mut w, "settings-remember-unlock-desc"));
  assert!(!shown(&mut w, "settings-remember-unlock-unavailable"));
  let knob = w
    .vcx
    .debug_bounds("switch-settings-remember-unlock-knob")
    .expect("drawn");
  assert!(
    knob.center().x > track.center().x,
    "the saved choice shows once a keyring is there"
  );
}

#[gpui_kit::test]
fn the_language_picker_sends_the_choice_to_core(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::General, cx);
  click(&mut w, "dropdown-language");
  click(&mut w, "language-option-3");
  assert_eq!(sent(&mut w), ["set_locale"]);
}

/// From the click to the file and back, with the mouse, on the control itself and with the keys of the whole app.
#[gpui_kit::test]
fn the_size_changes_with_the_mouse_and_the_keys(cx: &mut TestAppContext) {
  pinned::SCREEN.set(Some(size(exact(2560.), exact(1600.))));
  let served = releases(APP_VERSION.into(), "v1.7.0");
  let mut w = open_served(fedora("/usr/bin/gp-client"), served, SettingsTab::General, cx);
  let follows = |w: &mut Window<Live>, percent: u16| {
    settle(w, "the size", |store, _| {
      store.app.config.interface_size.percent() == percent
    });
    assert_eq!(theme::interface_size().percent(), percent);
    assert_eq!(
      shown(w, "button-settings-size-reset"),
      percent != 100,
      "the way back at {percent} %"
    );
  };
  follows(&mut w, 100);
  click(&mut w, "stepper-settings-size-more");
  follows(&mut w, 110);
  click(&mut w, "stepper-settings-size-more");
  follows(&mut w, 125);
  click(&mut w, "stepper-settings-size-less");
  follows(&mut w, 110);
  for (keys, percent) in [
    ("up", 125),
    ("+", 150),
    ("left", 125),
    ("add", 150),
    ("subtract", 125),
    ("ctrl-=", 150),
    ("ctrl--", 125),
    ("ctrl-0", 100),
  ] {
    w.vcx.simulate_keystrokes(keys);
    follows(&mut w, percent);
  }
  w.vcx.simulate_keystrokes("-");
  follows(&mut w, 90);
  click(&mut w, "button-settings-size-reset");
  follows(&mut w, 100);
}

#[gpui_kit::test]
fn a_size_that_the_screen_has_no_room_for_is_off_and_says_why(cx: &mut TestAppContext) {
  pinned::SCREEN.set(Some(size(exact(1092.), exact(566.))));
  let mut app = up_to_date();
  let [.., below, largest] = InterfaceSize::STEPS;
  app.config.interface_size = below;
  let mut w = open(app, SettingsTab::General, cx);
  assert!(shown(&mut w, "settings-size-no-room"));
  click(&mut w, "stepper-settings-size-more");
  w.vcx.simulate_keystrokes("up ctrl-+");
  assert!(sent(&mut w).is_empty());

  // The step above fits on the next screen, and is the last one.
  pinned::SCREEN.set(Some(size(exact(1366.), exact(720.))));
  w.backing.app.send_modify(|app| app.config.interface_size = largest);
  re_create(&mut w);
  assert_eq!(theme::interface_size(), largest);
  assert!(!shown(&mut w, "settings-size-no-room"));
  click(&mut w, "stepper-settings-size-more");
  assert!(sent(&mut w).is_empty());
}

/// Chooses `step` and draws the window in it, as large as the app makes it.
fn draw_in(w: &mut Window<Core>, step: InterfaceSize) {
  w.backing.app.send_modify(|app| app.config.interface_size = step);
  w.vcx.run_until_parked();
  // The windows of the tests do not report a size that the app gives them.
  let size = w.vcx.update(|window, _| window.bounds().size);
  w.vcx.simulate_resize(size);
  // The second frame has the scroll bar that the first one asks for.
  draw(&mut w.vcx);
  draw(&mut w.vcx);
  sent(w);
}

/// The place of a window stays as it is when it grows, so the page moves away from under a mouse that stays still. A
/// second click at the same place may do nothing, but it does not take back the first one or change something else.
/// `notices` are the boxes that can be above the rows.
#[test]
fn a_second_click_on_the_size_hits_nothing_else() {
  const LESS: &str = "stepper-settings-size-less";
  const MORE: &str = "stepper-settings-size-more";
  let others = [
    "button-settings-size-reset",
    "switch-settings-run-at-startup",
    "switch-settings-start-minimized",
    "dropdown-language",
    "switch-settings-remember-unlock",
  ];
  let places = |w: &mut Window<Core>, step| {
    draw_in(w, step);
    let mut place = |mark| w.vcx.debug_bounds(mark);
    let [less, more] = [LESS, MORE].map(|mark| place(mark).expect("the button"));
    let rest = others.map(place);
    assert!(rest[1..].iter().all(Option::is_some), "{rest:?}");
    (less, more, rest)
  };
  let missed = |clicked: Bounds<Pixels>, opposite, rest: [Option<_>; 5], what: &str| {
    for other in rest.into_iter().flatten().chain([opposite]) {
      assert!(!clicked.intersects(&other), "{what}: {clicked:?} on {other:?}");
    }
  };
  // Each language in one of the four: with and without notices, on a high screen and on a low one.
  let turns = [(false, 1600.), (true, 1600.), (false, 720.), (true, 720.)];
  for (locale, (notices, height)) in Locale::ALL.into_iter().zip(turns.into_iter().cycle()) {
    with_locale(locale, || {
      pinned::SCREEN.set(Some(size(exact(2560.), exact(height))));
      let mut app = up_to_date();
      app.config_unreadable = notices;
      let ui = UiState {
        settings_save_error: notices.then(|| ConfigError::Autostart { detail: String::new() }),
        ..UiState::default()
      };
      let mut w = open_with(app, ui, SettingsTab::General, &mut real_text());
      let steps = InterfaceSize::STEPS;
      let (_, mut clicked, _) = places(&mut w, steps[0]);
      for step in &steps[1..] {
        let (less, more, rest) = places(&mut w, *step);
        missed(clicked, less, rest, &format!("{locale:?} up to {step:?}"));
        clicked = more;
      }
      let (mut clicked, ..) = places(&mut w, steps[steps.len() - 1]);
      for step in steps[..steps.len() - 1].iter().rev() {
        let (less, more, rest) = places(&mut w, *step);
        missed(clicked, more, rest, &format!("{locale:?} down to {step:?}"));
        clicked = less;
      }
    });
  }
}

/// With and without the button back to the usual size beside it.
#[test]
fn the_page_and_the_line_about_the_keys_fit_in_every_language() {
  let mut hidden = Vec::new();
  for locale in Locale::ALL {
    with_locale(locale, || {
      let mut w = open(up_to_date(), SettingsTab::General, &mut real_text());
      draw(&mut w.vcx);
      let below = read(&mut w, |view| view.scroll[&SettingsTab::General].max_offset().y);
      if below > Pixels::ZERO {
        hidden.push((locale, below));
      }
      let larger = InterfaceSize::USUAL.larger().expect("a larger one");
      for step in [InterfaceSize::USUAL, larger] {
        draw_in(&mut w, step);
        let line = w.vcx.debug_bounds("settings-size-desc").expect("the line").size.height;
        let lines = f32::from(line) / (text_size(11.5) * LINE_HEIGHT_TEXT);
        assert_eq!(lines.round(), 1., "{locale:?} at {step:?}");
      }
    });
  }
  assert_eq!(hidden, [], "nothing to scroll to in the usual size");
}

/// The rows above and below the one of the size move away from it.
#[gpui_kit::test]
fn the_row_of_the_size_stays_in_its_place_when_the_page_grows(cx: &mut TestAppContext) {
  pinned::SCREEN.set(Some(size(exact(2560.), exact(400.))));
  let mut app = up_to_date();
  let [.., below, largest] = InterfaceSize::STEPS;
  app.config.interface_size = below;
  let mut w = open(app, SettingsTab::General, cx);
  scroll_to(&mut w, SettingsTab::General, -400.);
  draw(&mut w.vcx);
  let place = |w: &mut Window<Core>| {
    let mut at = |mark| w.vcx.debug_bounds(mark).expect("the page is drawn");
    f32::from(at("stepper-settings-size").center().y - at("settings-pane-general").top())
  };
  let before = place(&mut w);
  draw_in(&mut w, largest);
  let after = place(&mut w);
  assert!((after - before).abs() < 2., "{before} and then {after}");
}

#[gpui_kit::test]
fn an_identity_row_opens_the_editor_on_it(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::Identities, cx);
  click(&mut w, "button-settings-identity-1");
  assert!(open_now(&mut w, Surface::Editor));
  let editing = store_of(&mut w, |store| store.ui.editor.identity.clone());
  assert_eq!(editing.as_deref(), Some("Lab"));
}

#[gpui_kit::test]
fn add_identity_opens_an_empty_editor(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::Identities, cx);
  click(&mut w, "button-settings-add-identity");
  assert!(open_now(&mut w, Surface::Editor));
  let editing = store_of(&mut w, |store| store.ui.editor.identity.clone());
  assert_eq!(editing, None);
}

#[gpui_kit::test]
fn a_locked_vault_shows_no_list_and_no_add_button(cx: &mut TestAppContext) {
  let mut app = up_to_date();
  app.vault.unlocked = false;
  let mut w = open(app, SettingsTab::Identities, cx);
  assert!(shown(&mut w, "settings-vault-locked"));
  assert!(!shown(&mut w, "button-settings-add-identity"));
  assert!(!shown(&mut w, "button-settings-identity-0"));

  w.backing.app.send_modify(|app| app.vault.unlocked = true);
  draw(&mut w.vcx);
  assert!(
    shown(&mut w, "button-settings-identity-0"),
    "S11: the list follows the vault"
  );
}

#[gpui_kit::test]
fn support_opens_the_links_and_copies_the_address(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::Support, cx);
  click(&mut w, "button-settings-kofi");
  let opened = w.vcx.opened_url();
  assert!(opened.is_some_and(|url| url.starts_with("https://ko-fi.com/")));
  scroll_to(&mut w, SettingsTab::Support, -200.);
  click(&mut w, "button-settings-revolut");
  assert_eq!(w.vcx.opened_url().as_deref(), Some("https://revolut.me/techneut92"));

  scroll_to(&mut w, SettingsTab::Support, -10_000.);
  click(&mut w, "button-settings-eth-copy");
  let copied = w.vcx.read_from_clipboard().and_then(|item| item.text());
  assert_eq!(copied.as_deref(), Some(ETH_ADDR));
  assert!(read(&mut w, |view| view.support.eth_copied));
  advance(&mut w, motion::ETH_COPY_FEEDBACK + Duration::from_millis(10));
  assert!(!read(&mut w, |view| view.support.eth_copied));
}

#[gpui_kit::test]
fn update_all_counts_the_seconds_and_a_re_created_window_shows_the_run(cx: &mut TestAppContext) {
  let mut w = open(snapshot(&newer_app(), "1.7.1"), SettingsTab::About, cx);
  sent(&mut w);
  click_update(&mut w);
  let started = run(&mut w);
  assert_eq!(
    (started.backend, started.app),
    (UpdateStep::Running(0), UpdateStep::Queued)
  );
  assert_eq!(
    status_line(&mut w),
    Some((i18n::settings_backend_updating("1.7.1"), "settings-status-neutral"))
  );
  advance(&mut w, motion::ELAPSED_TICK * 2);
  assert_eq!(
    run(&mut w).backend,
    UpdateStep::Running(2),
    "the row counts the seconds"
  );

  re_create(&mut w);
  assert_eq!(run(&mut w).backend, UpdateStep::Running(3));
  assert!(shown(&mut w, "settings-status-neutral"), "the new window shows the run");
  click(&mut w, "button-settings-update-all");
  click(&mut w, "button-settings-check-again");
  assert_eq!(sent(&mut w), ["install_backend"], "one run, and no lookup during it");

  draw(&mut w.vcx);
  let ended = run(&mut w);
  assert_eq!((ended.backend, ended.app), (UpdateStep::Failed, UpdateStep::Skipped));
  let unknown = InstallOutcome::Failed {
    detail: i18n::settings_unknown_error().into(),
  };
  assert_eq!(
    status_line(&mut w),
    Some((
      i18n::install_outcome_settings(&unknown, "1.7.1"),
      "settings-status-error"
    )),
    "a core that never answered is a failure"
  );
}

#[gpui_kit::test]
fn restart_app_asks_core_to_restart(cx: &mut TestAppContext) {
  let mut finished = UpdateRun::start(false, true, String::new(), "2.1.0".into());
  finished.app_finished(SelfUpdateOutcome::Installed);
  let ui = UiState {
    settings_update: finished,
    ..UiState::default()
  };
  let mut w = open_with(snapshot("2.1.0", "1.7.0"), ui, SettingsTab::About, cx);
  sent(&mut w);
  assert!(!shown(&mut w, "button-settings-update-all"));
  click(&mut w, "button-settings-restart");
  assert_eq!(sent(&mut w), ["restart"]);
}

#[gpui_kit::test]
fn the_about_badge_shows_while_an_update_waits(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::General, cx);
  assert!(!shown(&mut w, "rail-about-badge"));
  w.backing
    .app
    .send_modify(|app| app.updates.backend = Some(Ok(release("1.7.1"))));
  draw(&mut w.vcx);
  assert!(shown(&mut w, "rail-about-badge"));
  assert!(store_of(&mut w, |store| about::has_update(&store.app)));
}

#[gpui_kit::test]
fn each_tab_keeps_its_own_scroll_offset(cx: &mut TestAppContext) {
  let mut w = open(up_to_date(), SettingsTab::Support, cx);
  scroll_to(&mut w, SettingsTab::Support, -40.);
  draw(&mut w.vcx);
  let kept = |w: &mut Window<Core>| store_of(w, |store| store.ui.settings_scroll.clone());
  assert_eq!(kept(&mut w).get(&SettingsTab::Support), Some(&point(px(0.), px(-40.))));

  click(&mut w, "rail-about");
  let about = read(&mut w, |view| view.scroll[&SettingsTab::About].offset());
  assert_eq!(about, point(px(0.), px(0.)), "S17: About starts at its own top");
  click(&mut w, "rail-support");
  let support = read(&mut w, |view| view.scroll[&SettingsTab::Support].offset());
  assert_eq!(support, point(px(0.), px(-40.)));
  assert_eq!(kept(&mut w).len(), 1);
}

#[gpui_kit::test]
#[cfg_attr(windows, ignore = "it reads the autostart file of Linux")]
fn the_saves_go_through_core_and_only_a_written_save_shows_the_toast(cx: &mut TestAppContext) {
  let mut w = open_served(
    fedora("/usr/bin/gp-client"),
    releases(APP_VERSION.into(), "v1.7.0"),
    SettingsTab::General,
    cx,
  );
  let autostart = w.root().join("host-config/autostart");
  let config = w.root().join("gp-client/config.json");
  click(&mut w, "switch-settings-start-minimized");
  settle(&mut w, "the save", |store, _| store.app.config.start_minimized);
  wait_for_toast(&mut w, "S10: the toast after the write");
  let entry = std::fs::read_to_string(autostart.join("gp-client.desktop")).expect("the autostart entry");
  assert!(entry.contains("--hidden"), "{entry}");
  advance(&mut w, motion::SAVED_TOAST_VISIBLE + motion::T_SAVED * 2);
  assert!(!toast_shown(&mut w));

  std::fs::remove_dir_all(&autostart).expect("the autostart dir goes");
  std::fs::write(&autostart, b"").expect("a file in its place");
  click(&mut w, "switch-settings-start-minimized");
  settle(&mut w, "the autostart error", |store, _| {
    store.ui.settings_save_error.is_some()
  });
  assert!(matches!(
    store_of(&mut w, |store| store.ui.settings_save_error.clone()),
    Some(ConfigError::Autostart { .. })
  ));
  assert!(shown(&mut w, "settings-save-error"));
  assert!(!toast_shown(&mut w), "no toast for a failed save");
  assert!(
    !store_of(&mut w, |store| store.app.config.start_minimized),
    "the config itself was written"
  );

  std::fs::remove_file(&config).expect("the config goes");
  std::fs::create_dir(&config).expect("a dir in its place");
  click(&mut w, "switch-settings-run-at-startup");
  settle(&mut w, "the write error", |store, _| {
    matches!(store.ui.settings_save_error, Some(ConfigError::Write { .. }))
  });
  settle(&mut w, "the switch back", |store, view| {
    view.general.form(&store.app).run_at_startup
  });
  assert!(!toast_shown(&mut w));

  std::fs::remove_dir(&config).expect("the dir goes");
  std::fs::remove_file(&autostart).expect("the file goes");
  click(&mut w, "button-settings-tray-shield");
  click(&mut w, "button-settings-tray-ring");
  settle(&mut w, "the tray icon saved", |store, _| {
    store.app.config.tray_icon == TrayIcon::Ring.as_str()
  });
  settle(&mut w, "the error gone", |store, _| {
    store.ui.settings_save_error.is_none()
  });
  assert!(!shown(&mut w, "settings-save-error"));
  assert!(toast_shown(&mut w));
}

#[gpui_kit::test]
fn update_all_installs_the_backend_then_opens_the_release_page(cx: &mut TestAppContext) {
  let newer = newer_app();
  let mut w = open_served(
    fedora("/usr/bin/gp-client"),
    releases(format!("v{newer}"), "v1.7.1"),
    SettingsTab::About,
    cx,
  );
  w.backend_runs();
  let checks = w.backing.served.checks();
  let ended = w.update_all();
  assert_eq!(ended.backend_outcome, Some(InstallOutcome::Installed { reboot: false }));
  assert_eq!(ended.app_outcome, Some(SelfUpdateOutcome::OpenedReleasePage));
  assert_eq!((ended.backend, ended.app), (UpdateStep::Done, UpdateStep::Idle));
  assert!(w.ran(INSTALL));
  assert!(w.backing.served.checks() > checks, "the gate is read again");
  assert_eq!(
    w.vcx.opened_url(),
    Some(format!("https://github.com/techneut92/gp-client/releases/tag/v{newer}"))
  );
  let done = format!(
    "{}  \u{b7}\u{a0}\u{a0}{}",
    i18n::settings_backend_updated("1.7.1"),
    i18n::settings_update_opened_release()
  );
  assert_eq!(status_line(&mut w), Some((done, "settings-status-ok")));
  assert!(!shown(&mut w, "button-settings-restart"), "S3: nothing to restart");
}

/// On Windows an update of the backend ends every connection, also that of another user, which this app does not see.
/// So the button always asks first. On Linux the backend waits for their end.
#[gpui_kit::test]
fn an_update_that_ends_every_connection_takes_a_second_click(cx: &mut TestAppContext) {
  let mut w = open(snapshot(APP_VERSION, "1.7.1"), SettingsTab::About, cx);
  sent(&mut w);
  for phase in [Phase::Idle, Phase::Authenticating, Phase::Connected] {
    w.backing.conn.send_modify(|conn| conn.phase = phase);
    draw(&mut w.vcx);
    click(&mut w, "button-settings-update-all");
    if cfg!(windows) {
      assert!(sent(&mut w).is_empty());
      assert!(!run(&mut w).running());
      click(&mut w, "button-settings-update-all");
    }
    assert_eq!(sent(&mut w), ["install_backend"]);
    // Core does not answer here, which ends the run.
    draw(&mut w.vcx);
    assert!(!run(&mut w).running());
  }
}

/// The question of that button is longer than its usual text.
#[test]
fn the_update_button_stays_in_its_box_in_every_language() {
  for locale in Locale::ALL {
    with_locale(locale, || {
      let mut w = open(snapshot(APP_VERSION, "1.7.1"), SettingsTab::About, &mut real_text());
      click(&mut w, "button-settings-update-all");
      let button = w.vcx.debug_bounds("button-settings-update-all").expect("the button");
      let row = w.vcx.debug_bounds("settings-row-backend").expect("the row above it");
      assert!(button.right() < row.right(), "{locale:?}: {button:?} below {row:?}");
    });
  }
}

#[cfg(windows)]
#[gpui_kit::test]
fn on_windows_the_program_of_the_backend_updates_it(cx: &mut TestAppContext) {
  /// The user says no to Windows.
  const ERROR_CANCELLED: i32 = 1223;
  let ends = Arc::new(AtomicI32::new(0));
  let ended_with = Arc::clone(&ends);
  let host = FakeHost {
    elevated: Some(Box::new(move |_, _| match ended_with.load(Ordering::SeqCst) {
      ERROR_CANCELLED => Err(io::Error::from_raw_os_error(ERROR_CANCELLED)),
      code => Ok(code),
    })),
    ..windows_host()
  };
  let mut w = open_served(host, program_release("1.7.1", b"the program"), SettingsTab::About, cx);
  w.backend_runs();
  assert!(shown(&mut w, "rail-about-badge"));
  for (end, outcome, selector) in [
    (ERROR_CANCELLED, InstallOutcome::Cancelled, "settings-status-neutral"),
    (3, InstallOutcome::NotRunning, "settings-status-error"),
    (0, InstallOutcome::Installed { reboot: false }, "settings-status-ok"),
  ] {
    ends.store(end, Ordering::SeqCst);
    let ended = w.update_all();
    assert_eq!(
      (ended.backend_outcome.as_ref(), ended.app),
      (Some(&outcome), UpdateStep::Idle)
    );
    let text = i18n::install_outcome_settings(&outcome, "1.7.1");
    assert_eq!(status_line(&mut w), Some((text, selector)));
  }
  assert!(!shown(&mut w, "rail-about-badge"));
  assert!(
    !shown(&mut w, "button-settings-update-all"),
    "nothing is left to update"
  );
}

#[cfg(windows)]
#[gpui_kit::test]
fn on_windows_the_app_downloads_the_installer_and_runs_only_the_right_one(cx: &mut TestAppContext) {
  let newer = newer_app();
  let listing = app_releases(&[&format!("v{newer}")]);
  let wrong = format!("{}  gp-client-{newer}-x64-setup.exe\n", "0".repeat(64));
  let reply = move |path: &str| match path {
    path if path.ends_with("/SHA256SUMS") => Reply::Bytes(wrong.clone().into()),
    path if path.ends_with("-x64-setup.exe") => Reply::Bytes(b"another program".to_vec()),
    _ => Reply::Json(200, listing.clone()),
  };
  let mut w = open_served(windows_host(), reply, SettingsTab::About, cx);
  w.backend_runs();
  draw(&mut w.vcx);
  assert!(shown(&mut w, "settings-row-app") && shown(&mut w, "settings-row-backend"));
  assert!(shown(&mut w, "button-settings-copy-diagnostics"));
  let ended = w.update_all();
  assert_eq!((ended.backend, ended.app), (UpdateStep::Idle, UpdateStep::Failed));
  assert_eq!(ended.app_outcome, Some(SelfUpdateOutcome::ChecksumMismatch));
  assert!(!shown(&mut w, "button-settings-restart"));
}

#[gpui_kit::test]
fn every_backend_outcome_shows_its_text_and_a_failure_skips_the_app(cx: &mut TestAppContext) {
  let mut w = open_served(
    fedora("/usr/bin/gp-client"),
    releases(format!("v{}", newer_app()), "v1.7.1"),
    SettingsTab::About,
    cx,
  );
  w.backend_runs();
  for (answer, outcome) in [
    (Answer::exit(126, ""), InstallOutcome::Cancelled),
    (Answer::exit(4, "checksum mismatch"), InstallOutcome::ChecksumMismatch),
  ] {
    w.host().answer(INSTALL, answer);
    let ended = w.update_all();
    assert_eq!(ended.backend_outcome.as_ref(), Some(&outcome));
    let (backend, line) = if cfg!(windows) && outcome == InstallOutcome::Cancelled {
      (UpdateStep::Idle, "settings-status-neutral")
    } else {
      (UpdateStep::Failed, "settings-status-error")
    };
    assert_eq!((ended.backend, ended.app), (backend, UpdateStep::Skipped), "S6");
    let text = i18n::install_outcome_settings(&outcome, "1.7.1");
    assert_eq!(status_line(&mut w), Some((text, line)));
    assert!(shown(&mut w, "button-settings-update-all"), "it can run again");
  }
  w.host()
    .answer(INSTALL, Answer::exit(1, "Error: nothing provides openconnect"));
  let ended = w.update_all();
  let Some(failed @ InstallOutcome::Failed { detail }) = ended.backend_outcome.as_ref() else {
    panic!("{:?}", ended.backend_outcome);
  };
  assert!(detail.contains("nothing provides openconnect"), "{detail}");
  assert_eq!(
    status_line(&mut w).map(|(text, _)| text),
    Some(i18n::install_outcome_settings(failed, "1.7.1"))
  );
  assert_eq!(w.vcx.opened_url(), None, "the app was not updated");

  w.host().answer(INSTALL, Answer::exit(3, ""));
  let ended = w.update_all();
  assert_eq!(ended.backend_outcome, Some(InstallOutcome::RestartPending));
  assert_eq!((ended.backend, ended.app), (UpdateStep::Done, UpdateStep::Idle));
  assert!(status_line(&mut w).is_some_and(|(text, selector)| {
    text.starts_with(&i18n::settings_backend_updated_pending("1.7.1")) && selector == "settings-status-ok"
  }));
  assert!(w.vcx.opened_url().is_some(), "then the app");
}

#[gpui_kit::test]
fn a_bundle_that_updated_itself_offers_to_restart_the_app(cx: &mut TestAppContext) {
  let host = bundle("user");
  host.answer(SELF_UPDATE, Answer::ok(""));
  let mut w = open_served(
    host,
    releases(format!("v{}", newer_app()), "v1.7.0"),
    SettingsTab::About,
    cx,
  );
  let ended = w.update_all();
  assert_eq!(ended.backend, UpdateStep::Idle, "no backend update");
  assert_eq!(ended.app_outcome, Some(SelfUpdateOutcome::Installed));
  assert_eq!(ended.restart(), Some(RestartKind::App));
  assert!(w.ran(SELF_UPDATE));
  assert_eq!(
    status_line(&mut w),
    Some((i18n::settings_updated().to_owned(), "settings-status-ok"))
  );
  assert!(shown(&mut w, "button-settings-restart"), "S4");
  assert!(!shown(&mut w, "button-settings-update-all"));
}

#[gpui_kit::test]
fn the_app_failures_show_their_text_and_offer_no_restart(cx: &mut TestAppContext) {
  let mut w = open_served(
    bundle("user"),
    releases(format!("v{}", newer_app()), "v1.7.0"),
    SettingsTab::About,
    cx,
  );
  w.host().answer(SELF_UPDATE, Answer::exit(4, "checksum mismatch"));
  let ended = w.update_all();
  assert_eq!(ended.app_outcome, Some(SelfUpdateOutcome::ChecksumMismatch));
  w.host()
    .answer(SELF_UPDATE, Answer::exit(1, "error: No space left on device"));
  let ended = w.update_all();
  let Some(failed @ SelfUpdateOutcome::Failed { detail }) = ended.app_outcome.as_ref() else {
    panic!("{:?}", ended.app_outcome);
  };
  assert!(detail.contains("No space left"), "{detail}");
  assert_eq!((ended.app, ended.restart()), (UpdateStep::Failed, None), "S3");
  assert_eq!(
    status_line(&mut w),
    Some((i18n::self_update_outcome(failed), "settings-status-error"))
  );
  assert!(!shown(&mut w, "button-settings-restart"));
}

#[gpui_kit::test]
fn an_image_based_backend_install_offers_the_reboot_that_core_starts(cx: &mut TestAppContext) {
  let mut w = open_served(
    fedora_atomic("/usr/bin/gp-client"),
    releases(APP_VERSION.into(), "v1.7.1"),
    SettingsTab::About,
    cx,
  );
  w.backend_runs();
  let ended = w.update_all();
  assert_eq!(ended.backend_outcome, Some(InstallOutcome::Installed { reboot: true }));
  assert_eq!(ended.restart(), Some(RestartKind::Reboot));
  assert_eq!(
    status_line(&mut w),
    Some((i18n::settings_backend_updated_reboot("1.7.1"), "settings-status-ok"))
  );
  click(&mut w, "button-settings-restart");
  let host = Arc::clone(&w.backing.served.host);
  settle(&mut w, "the reboot", |_, _| {
    host
      .calls()
      .iter()
      .any(|call| call.argv == words(&["systemctl", "reboot"]))
  });
}

#[gpui_kit::test]
fn check_again_waits_for_the_running_lookup_and_reports_it(cx: &mut TestAppContext) {
  let slow = Arc::new(AtomicBool::new(false));
  let switch = Arc::clone(&slow);
  let newer = format!("v{}", newer_app());
  let mut w = open_served(
    fedora("/usr/bin/gp-client"),
    move |path: &str| {
      if !switch.load(Ordering::SeqCst) {
        return releases(APP_VERSION.into(), "v1.7.0")(path);
      }
      let Reply::Json(_, body) = releases(newer.clone(), "v1.7.0")(path) else {
        unreachable!("a page");
      };
      let rate = body.len() * 2 / 3 + 1;
      Reply::Slow { body, rate }
    },
    SettingsTab::About,
    cx,
  );
  assert!(!about::has_update(&store_of(&mut w, |store| store.app.clone())));
  slow.store(true, Ordering::SeqCst);
  let before = w.backing.server.hits();
  click(&mut w, "button-settings-check-again");
  settle(&mut w, "the lookup", |store, _| store.app.updates.checking);
  click(&mut w, "button-settings-check-again");

  settle(&mut w, "the answer", |store, _| !store.app.updates.checking);
  assert_eq!(
    w.backing.server.hits() - before,
    2,
    "S18: one lookup of each, the second click waited for it"
  );
  assert_eq!(
    status_line(&mut w),
    Some((i18n::settings_check_found().to_owned(), "settings-status-neutral"))
  );
  advance(&mut w, Duration::from_secs(5) + Duration::from_millis(10));
  assert_eq!(read(&mut w, |view| view.about.check_message.clone()), None);
}

#[gpui_kit::test]
fn copy_diagnostics_copies_what_core_reports(cx: &mut TestAppContext) {
  let mut w = open_served(
    fedora("/usr/bin/gp-client"),
    releases(APP_VERSION.into(), "v1.7.0"),
    SettingsTab::About,
    cx,
  );
  scroll_to(&mut w, SettingsTab::About, -10_000.);
  click(&mut w, "button-settings-copy-diagnostics");
  settle(&mut w, "the copy", |_, view| view.about.copied);
  let copied = w
    .vcx
    .read_from_clipboard()
    .and_then(|item| item.text())
    .unwrap_or_default();
  assert!(copied.starts_with(&format!("GP Client {APP_VERSION} (")), "{copied}");
  assert!(copied.contains("OS: Fedora Linux 44 (Workstation Edition)"), "{copied}");
  advance(&mut w, motion::COPY_FEEDBACK + Duration::from_millis(10));
  assert!(!read(&mut w, |view| view.about.copied));
}

/// The identities tab in every language, with `count` identities, of each method in turn, and the text as
/// wide as on the screen.
fn identities_in_every_language(count: usize, test: impl Fn(Locale, &mut Window<Core>)) {
  for locale in Locale::ALL {
    with_locale(locale, || {
      let mut app = up_to_date();
      app.identities = METHODS
        .into_iter()
        .cycle()
        .take(count)
        .map(|method| identity("Work", method))
        .collect();
      let mut w = open(app, SettingsTab::Identities, &mut real_text());
      // The second frame has the scroll bar that the first one asks for.
      draw(&mut w.vcx);
      test(locale, &mut w);
    });
  }
}

/// For each method, and also with a scroll bar.
#[test]
fn the_portal_and_the_method_are_whole_in_the_list_of_identities() {
  let width = |w: &mut Window<Core>, text: &'static str, size, weight| {
    w.vcx.update(|window, _| {
      let run = TextRun {
        font: Font {
          weight,
          ..font(UI_FAMILY)
        },
        ..window.text_style().to_run(text.len())
      };
      let system = window.text_system();
      system.shape_line(text.into(), text_px(size), &[run], None).width()
    })
  };
  identities_in_every_language(12, |locale, w| {
    for (portal, name, method) in [
      ("settings-portal-0", "settings-method-0", METHODS[0]),
      ("settings-portal-1", "settings-method-1", METHODS[1]),
      ("settings-portal-2", "settings-method-2", METHODS[2]),
      ("settings-portal-3", "settings-method-3", METHODS[3]),
      ("settings-portal-4", "settings-method-4", METHODS[4]),
    ] {
      let place = w.vcx.debug_bounds(portal).expect("the address");
      let needs = width(w, "vpn.example.com", 11.5, FontWeight::NORMAL);
      assert!(
        place.size.width >= needs,
        "{locale:?} {method:?}: {place:?} for {needs:?}"
      );
      let place = w.vcx.debug_bounds(name).expect("the method");
      let text = super::identities::auth_name(method);
      let needs = width(w, text, 11., W600) + drawn(10.) * 2. + exact(2.);
      assert!(place.size.width >= needs, "{locale:?} {text}: {place:?} for {needs:?}");
    }
  });
}

/// The button beside the title does not break the line below it, which leaves room for eight identities.
#[test]
fn the_head_of_the_identities_takes_little_of_the_window() {
  identities_in_every_language(8, |locale, w| {
    let line = w
      .vcx
      .debug_bounds("settings-identities-desc")
      .expect("the line below the title");
    let lines = f32::from(line.size.height) / (text_size(12.5) * LINE_HEIGHT_TEXT);
    assert_eq!(lines.round(), 1., "{locale:?}: {line:?}");
    let button = w.vcx.debug_bounds("button-settings-add-identity").expect("the button");
    assert!(line.top() >= button.bottom(), "{locale:?}: {line:?} {button:?}");
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
      w.vcx.simulate_scale_factor_change(scale);
      draw(&mut w.vcx);
      let hidden = w
        .view
        .read_with(&w.vcx, |view, _| view.scroll[&SettingsTab::Identities].max_offset().y);
      assert_eq!(hidden, exact(0.), "{locale:?} at {scale}: nothing to scroll to");
    }
  });
}
