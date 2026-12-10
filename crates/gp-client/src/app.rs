//! Application start (design 1.4, 1.8): the toolkit, fonts, store and windows, and the command
//! channel the tray and the single-instance listener use.

use std::borrow::Cow;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gp_client_core::CoreHandle;
use gp_client_core::single_instance::{self, Listener};
use gpui_kit::{App, AssetSource, Global, QuitMode, SharedString};

use crate::store::{self, SettingsTab};
use crate::{theme, widgets, windows};

/// Commands from outside the GPUI thread: the tray (ksni) and the single-instance listener.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(dead_code, reason = "the tray (A5) sends the other commands")]
pub(crate) enum UiCmd {
  Reveal,
  OpenSettings(SettingsTab),
  OpenEditor(Option<String>),
  Quit,
}

#[expect(dead_code, reason = "read by `commands`, which the tray (A5) calls")]
struct Commands(UnboundedSender<UiCmd>);

impl Global for Commands {}

/// The sender the tray holds.
#[expect(dead_code, reason = "the tray (A5) calls it")]
pub(crate) fn commands(cx: &App) -> UnboundedSender<UiCmd> {
  cx.global::<Commands>().0.clone()
}

/// Our generated SVGs and art, then gpui-kit's icons.
pub(crate) struct Assets;

impl AssetSource for Assets {
  fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
    if let Some(bytes) = theme::orb::asset(path) {
      return Ok(Some(Cow::Borrowed(bytes)));
    }
    match widgets::icons::asset(path) {
      Some(bytes) => Ok(Some(bytes)),
      None => gpui_kit::assets::Assets.load(path),
    }
  }

  fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
    gpui_kit::assets::Assets.list(path)
  }
}

pub(crate) struct Start {
  pub core: CoreHandle,
  pub listener: Option<Listener>,
  /// `--hidden` (login autostart) or "Start minimized": no window at start.
  pub hidden: bool,
}

fn handle(command: UiCmd, cx: &mut App) {
  match command {
    UiCmd::Reveal => windows::reveal(cx),
    UiCmd::OpenSettings(tab) => windows::open_settings(tab, cx),
    UiCmd::OpenEditor(identity) => windows::open_editor(identity, cx),
    UiCmd::Quit => windows::quit(cx),
  }
}

fn drain(mut commands: UnboundedReceiver<UiCmd>, cx: &mut App) {
  cx.spawn(async move |cx| {
    while let Some(command) = commands.next().await {
      cx.update(|cx| handle(command, cx));
    }
  })
  .detach();
}

/// The toolkit, widget keys, fonts and window registry, before the first window opens; the capture runs
/// it too.
pub(crate) fn init(cx: &mut App) {
  gpui_kit::init(cx);
  widgets::init(cx);
  theme::fonts::register(cx);
  windows::init(cx);
}

pub(crate) fn run(start: Start) {
  let (sender, receiver) = unbounded();
  gpui_kit::application()
    .with_assets(Assets)
    .with_quit_mode(QuitMode::Explicit)
    .run(move |cx| {
      init(cx);
      cx.set_global(Commands(sender.clone()));
      let store = store::init(start.core.clone(), cx);
      if let Some(listener) = start.listener {
        let reveal = sender.clone();
        single_instance::serve(listener, &start.core, move || {
          let _ = reveal.unbounded_send(UiCmd::Reveal);
        });
      }
      drain(receiver, cx);
      if start.hidden || store.read(cx).app.config.start_minimized {
        windows::start_hidden(cx);
      } else {
        windows::reveal(cx);
      }
    });
}
