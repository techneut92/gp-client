//! The app with false data in real windows, to look at every screen without a service, an account or
//! rights. No core runs: a click only logs the name of the command that it sends.
//!
//! ```text
//! cargo run --locked -p gp-client --features demo --bin demo -- connected --lang nl
//! cargo run --locked -p gp-client --features demo --bin demo -- --pictures <folder>
//! ```
//!
//! With `--tray` the demo has its icon in the tray, and closing the window leaves it there. With `--toast` it
//! shows the warning before the end of a session.
//!
//! A state is one of [`SHORT`] or a case of `tests/golden/cases`, as `editor/editor-new`. With `--pictures`
//! every named state, or else every case, is written to `<folder>/<window>/<case>.<language>.png` at
//! the scale of the screen. What a case does with the mouse and the keys is left out there.

#![allow(
  dead_code,
  unfulfilled_lint_expectations,
  reason = "the demo compiles the whole app and uses a part of it; the app binary checks the rest"
)]

#[path = "../app.rs"]
mod app;
#[path = "../views/editor/fixtures.rs"]
mod editor_fixtures;
#[path = "common/fixtures.rs"]
mod fixtures;
#[path = "../i18n.rs"]
mod i18n;
#[path = "../platform/mod.rs"]
mod platform;
#[path = "../store.rs"]
mod store;
#[cfg(test)]
#[path = "../test_bus.rs"]
mod test_bus;
#[path = "../theme/mod.rs"]
mod theme;
#[cfg_attr(not(windows), path = "../tray.rs")]
#[cfg_attr(windows, path = "../platform/windows/tray.rs")]
mod tray;
#[path = "../views/mod.rs"]
mod views;
#[path = "../widgets/mod.rs"]
mod widgets;
#[path = "../windows.rs"]
mod windows;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use gp_client_core::CoreHandle;
use gp_client_core::session::Notice;
use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot, CoreEvent};
use gpui_kit::{App, AsyncApp, QuitMode};
use serde::Deserialize;
use tokio::sync::{broadcast, watch};

use crate::i18n::Locale;
use crate::windows::Surface;

/// The states with a short name: the window, and the names in `fixtures`.
const SHORT: [(&str, Window, &str, &str, &str); 7] = [
  ("connected", Window::Main, "connected", "unlocked", "default"),
  ("pin", Window::Main, "pin", "unlocked", "default"),
  ("failed", Window::Main, "auth-failed", "unlocked", "default"),
  ("locked", Window::Main, "idle", "locked", "default"),
  ("settings", Window::Settings, "idle", "settings", "settings-general"),
  ("missing", Window::Main, "idle", "backend-missing", "default"),
  ("untrusted", Window::Main, "idle", "backend-untrusted", "default"),
];
/// How often a window is drawn before its picture is taken, with [`LOOK`] between two frames: a view
/// can measure in one frame what it shows in the next.
const FRAMES: usize = 4;
const LOOK: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Window {
  Main,
  Editor,
  Settings,
  Gallery,
}

impl Window {
  /// `None` for the gallery, which is no window of the app.
  fn surface(self) -> Option<(Surface, &'static str)> {
    match self {
      Window::Main => Some((Surface::Main, "main")),
      Window::Editor => Some((Surface::Editor, "editor")),
      Window::Settings => Some((Surface::Settings, "settings")),
      Window::Gallery => None,
    }
  }
}

/// What the demo reads of a case; `capture.rs` describes and checks the rest.
#[derive(Debug, Clone, Deserialize)]
struct Case {
  name: String,
  window: Window,
  #[serde(default = "idle")]
  conn: String,
  #[serde(default = "unlocked")]
  app: String,
  #[serde(default = "default")]
  ui: String,
}

fn idle() -> String {
  "idle".into()
}

fn unlocked() -> String {
  "unlocked".into()
}

fn default() -> String {
  "default".into()
}

#[derive(Deserialize)]
struct CaseFile {
  #[serde(default)]
  case: Vec<Case>,
}

fn cases() -> Result<Vec<Case>> {
  let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/cases");
  let mut cases = Vec::new();
  for file in ["main", "editor", "settings"] {
    let path = folder.join(file).with_extension("toml");
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let file: CaseFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    cases.extend(file.case.into_iter().filter(|case| case.window != Window::Gallery));
  }
  Ok(cases)
}

fn state(name: &str, cases: &[Case]) -> Result<Case> {
  if let Some((name, window, conn, app, ui)) = SHORT.into_iter().find(|short| short.0 == name) {
    return Ok(Case {
      name: name.into(),
      window,
      conn: conn.into(),
      app: app.into(),
      ui: ui.into(),
    });
  }
  cases
    .iter()
    .find(|case| {
      let window = case.window.surface().map(|(_, window)| window);
      name
        .split_once('/')
        .is_some_and(|(of, name)| window == Some(of) && case.name == name)
    })
    .cloned()
    .with_context(|| {
      let short = SHORT.map(|short| short.0).join(", ");
      format!("no state {name:?}: use {short}, or <window>/<case> of tests/golden/cases")
    })
}

struct Args {
  states: Vec<Case>,
  languages: Vec<String>,
  pictures: Option<PathBuf>,
  tray: bool,
  toast: bool,
}

fn args() -> Result<Args> {
  let cases = cases()?;
  let mut args = Args {
    states: Vec::new(),
    languages: Vec::new(),
    pictures: None,
    tray: false,
    toast: false,
  };
  let mut given = std::env::args().skip(1);
  while let Some(arg) = given.next() {
    let mut value = || given.next().with_context(|| format!("{arg} needs a value"));
    match arg.as_str() {
      "--lang" => {
        let language = value()?;
        ensure!(
          Locale::from_code(&language).is_some(),
          "--lang is one of {}",
          Locale::ALL.map(Locale::code).join(", ")
        );
        args.languages.push(language);
      }
      "--pictures" => args.pictures = Some(value()?.into()),
      "--tray" => args.tray = true,
      "--toast" => args.toast = true,
      _ if arg.starts_with('-') => {
        bail!("usage: demo [STATE]... [--lang CODE]... [--pictures FOLDER | --tray --toast]")
      }
      _ => args.states.push(state(&arg, &cases)?),
    }
  }
  if args.states.is_empty() {
    args.states = match &args.pictures {
      Some(_) => cases,
      None => vec![state("connected", &cases)?],
    };
  }
  if args.languages.is_empty() {
    args.languages = match &args.pictures {
      Some(_) => Locale::ALL.map(|locale| locale.code().to_owned()).to_vec(),
      None => vec![Locale::BASE.code().into()],
    };
  }
  Ok(args)
}

/// Core's side of a state, which has to stay while the state is shown.
struct Feeds {
  _conn: watch::Sender<ConnSnapshot>,
  _app: watch::Sender<AppSnapshot>,
  events: broadcast::Sender<CoreEvent>,
}

/// Shows `case` in its window, with `language` for its texts.
fn show(case: &Case, language: &str, args: &Args, cx: &mut App) -> Result<Feeds> {
  let (surface, _) = case.window.surface().context("the gallery is not shown here")?;
  let mut app = fixtures::app(&case.app)?;
  app.config.locale = Some(language.to_owned());
  // Without a tray, so closing the main window ends the demo.
  app.tray_online = args.tray;
  let ui = fixtures::ui(&case.ui)?;
  let (conn_tx, conn_rx) = watch::channel(fixtures::conn(&case.conn)?);
  let (app_tx, app_rx) = watch::channel(app);
  let (events_tx, events_rx) = broadcast::channel(16);
  let (core, mut sent) = CoreHandle::unserved(conn_rx.clone(), app_rx.clone());
  let notifier = args.toast.then(|| store::notifier(&core, cx));
  store::set_core(core, cx);
  store::start(conn_rx, app_rx, events_rx, notifier, cx).update(cx, |store, cx| {
    store.ui = ui;
    cx.notify();
  });
  cx.spawn(async move |cx| {
    loop {
      // A command that waits for an answer gets none, but the end of its wait.
      while let Some(command) = sent.try_next_detail() {
        println!("sent to core: {command}");
      }
      cx.background_executor().timer(LOOK).await;
    }
  })
  .detach();
  windows::show(surface, cx);
  Ok(Feeds {
    _conn: conn_tx,
    _app: app_tx,
    events: events_tx,
  })
}

/// The parts of the app outside its windows.
fn on_desktop(args: &Args, feeds: &Feeds, cx: &mut App) {
  if args.tray {
    app::listen(cx);
    tray::start(store::core(cx), cx);
  }
  if args.toast {
    let warning = Notice::SessionExpiring {
      expires_at: store::unix_now() + 540,
      message: String::new(),
      can_extend: true,
    };
    let _ = feeds.events.send(CoreEvent::Notify(warning));
  }
}

async fn picture(case: &Case, language: &str, args: &Args, folder: &Path, cx: &mut AsyncApp) -> Result<()> {
  let (surface, window) = case.window.surface().context("the gallery is not shown here")?;
  let _feeds = cx.update(|cx| show(case, language, args, cx))?;
  cx.background_executor().timer(LOOK).await;
  let handle = cx.update(|cx| cx.windows()).into_iter().next();
  let handle = handle.context("the window did not open")?;
  // Windows gives a window its size when it shows it, which it does not here.
  handle.update(cx, |_, window, _| window.resize(surface.size()))?;
  for _ in 0..FRAMES {
    handle.update(cx, |_, window, cx| window.draw(cx).clear(cx))?;
    cx.background_executor().timer(LOOK).await;
  }
  let image = handle.update(cx, |_, window, _| window.render_to_image())??;
  handle.update(cx, |_, window, _| window.remove_window())?;
  let folder = folder.join(window);
  std::fs::create_dir_all(&folder)?;
  image.save(folder.join(format!("{}.{language}.png", case.name)))?;
  // The window is gone at the next turn, and the next state opens its own.
  cx.background_executor().timer(LOOK).await;
  Ok(())
}

async fn pictures(args: &Args, folder: &Path, cx: &mut AsyncApp) -> usize {
  let mut failed = 0;
  for language in &args.languages {
    for case in &args.states {
      if let Err(e) = picture(case, language, args, folder, cx).await {
        eprintln!("{} in {language}: {e:#}", case.name);
        failed += 1;
      }
    }
  }
  failed
}

fn main() -> ExitCode {
  tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
    .init();
  let args = match args() {
    Ok(args) => args,
    Err(e) => {
      eprintln!("demo: {e:#}");
      return ExitCode::FAILURE;
    }
  };
  if args.pictures.is_some() {
    views::pinned::NOW_MS.get_or_init(|| fixtures::NOW * 1000);
    views::pinned::UNSEEN.get_or_init(|| ());
  }
  views::pinned::VERSION.get_or_init(|| fixtures::VERSION);
  gpui_kit::application()
    .with_assets(app::Assets)
    .with_quit_mode(QuitMode::Explicit)
    .run(move |cx| {
      #[cfg(windows)]
      cx.set_app_identity(&format!("{}.Demo", gp_client_core::APP_ID), "GP Client demo");
      app::init(cx);
      cx.spawn(async move |cx| {
        if let Some(folder) = &args.pictures {
          let failed = pictures(&args, folder, cx).await;
          println!(
            "{} pictures, {failed} failed",
            args.states.len() * args.languages.len() - failed
          );
          cx.update(|cx| cx.quit());
          return;
        }
        let shown = cx.update(|cx| {
          let states = args.states.iter();
          states
            .map(|case| show(case, &args.languages[0], &args, cx))
            .collect::<Result<Vec<_>>>()
        });
        if let Ok([feeds, ..]) = shown.as_deref() {
          cx.update(|cx| on_desktop(&args, feeds, cx));
        }
        match shown {
          Ok(_feeds) => std::future::pending().await,
          Err(e) => {
            eprintln!("demo: {e:#}");
            cx.update(|cx| cx.quit());
          }
        }
      })
      .detach();
    });
  ExitCode::SUCCESS
}
