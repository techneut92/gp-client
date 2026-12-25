//! The tray (design 1.13) on Windows: an icon in the notification area. It lives on a thread of its own,
//! because a call to the shell can handle messages while it waits, and because an open menu is a loop
//! that ends only when the menu closes.

#[path = "../../tray/model.rs"]
mod model;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use futures::channel::oneshot;
use gp_client_core::CoreHandle;
use gp_client_core::config::TrayIcon as Concept;
use gpui_kit::App;
use image::ImageFormat;
use image::imageops::{FilterType, resize};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
  DispatchMessageW, GetSystemMetrics, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
  QS_ALLINPUT, SM_CXSMICON,
};

use self::model::{Model, TrayCore};
use crate::app::{self, UiCmd};
use crate::store;

/// One frame of the busy animation (rust-core 5.5).
const FRAME: Duration = Duration::from_millis(80);
/// How long after a refusal the icon, or a change to it, is offered again: at sign-in the app can be earlier
/// than the task bar.
const RETRY: Duration = Duration::from_secs(2);

const OPEN: &str = "open";
const DISCONNECT: &str = "disconnect";
const QUIT: &str = "quit";
/// Before the name of an identity.
const CONNECT: &str = "connect/";

/// Wakes the thread of the tray. It stays set until the thread has seen it.
struct Wake(OwnedHandle);

impl Wake {
  #[expect(unsafe_code, reason = "CreateEventW")]
  fn new() -> std::io::Result<Self> {
    // SAFETY: the call takes no pointers here.
    let event = unsafe { CreateEventW(null(), 0, 0, null()) };
    if event.is_null() {
      return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `event` is a new handle that nothing else owns.
    Ok(Self(unsafe { OwnedHandle::from_raw_handle(event) }))
  }

  #[expect(unsafe_code, reason = "SetEvent")]
  fn set(&self) {
    // SAFETY: the handle is open as long as `self` lives.
    unsafe { SetEvent(self.0.as_raw_handle()) };
  }

  /// Waits for [`Wake::set`], a message or the end of `timeout`, and handles the messages.
  #[expect(unsafe_code, reason = "the message loop of the thread")]
  fn wait(&self, timeout: Option<Duration>) {
    let limit = timeout.map_or(INFINITE, |t| u32::try_from(t.as_millis()).unwrap_or(INFINITE - 1));
    // SAFETY: the one handle is open as long as `self` lives.
    unsafe { MsgWaitForMultipleObjectsEx(1, &self.0.as_raw_handle(), limit, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    let mut message = MSG::default();
    // SAFETY: `message` is a live local, which the first call fills for the second.
    unsafe {
      while PeekMessageW(&raw mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
        DispatchMessageW(&raw const message);
      }
    }
  }
}

/// The art of one concept, in the size of the notification area.
struct Art {
  concept: Concept,
  disconnected: Icon,
  connected: Icon,
  frames: Vec<Icon>,
}

impl Art {
  fn new(concept: Concept) -> Self {
    let files = model::art_files(concept);
    let size = icon_size();
    Self {
      concept,
      disconnected: icon(files.disconnected[1], size),
      connected: icon(files.connected[1], size),
      frames: files.frames.iter().map(|png| icon(png, size)).collect(),
    }
  }

  fn of(&self, model: &Model, frame: usize) -> Icon {
    if model.busy() {
      self.frames[frame % self.frames.len()].clone()
    } else if model.kind == 2 {
      self.connected.clone()
    } else {
      self.disconnected.clone()
    }
  }
}

#[expect(unsafe_code, reason = "GetSystemMetrics")]
fn icon_size() -> u32 {
  // SAFETY: the call takes a number.
  let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
  u32::try_from(size).ok().filter(|size| *size > 0).unwrap_or(16)
}

/// Made to size here, as Windows leaves out pixels where it makes a picture smaller.
fn icon(png: &[u8], size: u32) -> Icon {
  let image = image::load_from_memory_with_format(png, ImageFormat::Png)
    .expect("the tray art is PNG")
    .into_rgba8();
  let image = resize(&image, size, size, FilterType::CatmullRom);
  Icon::from_rgba(image.into_raw(), size, size).expect("four bytes for each pixel")
}

/// A menu label shown as written: an ampersand would otherwise mark the next letter as the access key.
fn label(text: &str) -> String {
  text.replace('&', "&&")
}

fn tooltip(model: &Model) -> String {
  format!("{}\n{}", model.title, model.status)
}

fn menu(model: &Model) -> tray_icon::menu::Result<Menu> {
  let entry = |id: &str, text: &str, enabled: bool| MenuItem::with_id(id, label(text), enabled, None);
  let connect = Submenu::new(label(model.connect_with), !model.active());
  match &model.identities {
    Ok(names) => {
      for name in names {
        connect.append(&entry(&format!("{CONNECT}{name}"), name, true))?;
      }
    }
    Err(why) => connect.append(&entry("", why, false))?,
  }
  Menu::with_items(&[
    &entry(OPEN, model.open, true),
    &PredefinedMenuItem::separator(),
    &entry("", &model.status_line, false),
    &connect,
    &entry(DISCONNECT, model.disconnect, model.active()),
    &PredefinedMenuItem::separator(),
    &entry(QUIT, model.quit, true),
  ])
}

/// What a click in the menu does.
fn choose(id: &str, core: &dyn TrayCore, ui: &UnboundedSender<UiCmd>) {
  match id {
    OPEN => send(ui, UiCmd::Reveal),
    DISCONNECT => core.disconnect(),
    QUIT => send(ui, UiCmd::Quit),
    _ => {
      if let Some(identity) = id.strip_prefix(CONNECT) {
        core.connect(identity);
      }
    }
  }
}

fn send(ui: &UnboundedSender<UiCmd>, command: UiCmd) {
  if ui.unbounded_send(command).is_err() {
    tracing::warn!("the app is gone; tray command dropped");
  }
}

struct Item {
  model: Model,
  art: Art,
  frame: usize,
  /// `None` while the task bar does not take it.
  icon: Option<TrayIcon>,
  /// The task bar did not take the last change, so it can show an older state.
  refused: bool,
  core: Arc<dyn TrayCore>,
}

impl Item {
  /// Offers the icon to the task bar. Making it succeeds also where the task bar refuses it; only a change
  /// to it afterwards shows that it is there.
  fn offer(&mut self) {
    let tooltip = tooltip(&self.model);
    let offered = menu(&self.model).map_err(anyhow::Error::from).and_then(|menu| {
      let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(&tooltip)
        .with_icon(self.art.of(&self.model, self.frame))
        .build()?;
      icon.set_tooltip(Some(&tooltip))?;
      Ok(icon)
    });
    self.icon = offered
      .inspect_err(|e| tracing::debug!("the task bar does not take the icon: {e:#}"))
      .ok();
    self.refused = false;
    self.core.set_tray_online(self.icon.is_some());
  }

  fn show(&mut self, model: Model) {
    if self.art.concept != model.concept {
      self.art = Art::new(model.concept);
    }
    if !self.model.busy() {
      self.frame = 0;
    }
    self.model = model;
    let Some(icon) = &self.icon else { return };
    match menu(&self.model) {
      Ok(menu) => icon.set_menu(Some(Box::new(menu))),
      Err(e) => tracing::warn!("the menu of the tray was not changed: {e}"),
    }
    self.tell();
  }

  /// Gives the icon the tooltip and the picture of the model.
  fn tell(&mut self) {
    if let Some(icon) = &self.icon {
      self.refused = refused(icon.set_tooltip(Some(tooltip(&self.model))));
    }
    if !self.refused {
      self.paint();
    }
  }

  fn paint(&mut self) {
    if let Some(icon) = &self.icon {
      self.refused = refused(icon.set_icon(Some(self.art.of(&self.model, self.frame))));
    }
  }

  /// How long until the next [`Item::tick`]; `None` while there is nothing to do.
  fn pause(&self) -> Option<Duration> {
    if self.icon.is_none() || self.refused {
      Some(RETRY)
    } else {
      self.model.busy().then_some(FRAME)
    }
  }

  fn tick(&mut self) {
    if self.icon.is_none() {
      self.offer();
    } else if self.refused {
      self.tell();
      if self.refused {
        // The task bar no longer knows this icon.
        self.icon = None;
        self.core.set_tray_online(false);
      }
    } else {
      self.frame = self.frame.wrapping_add(1);
      self.paint();
    }
  }
}

/// The task bar refuses a change while it starts again, and the crate then offers the icon as it was before
/// that change.
fn refused(change: tray_icon::Result<()>) -> bool {
  change
    .inspect_err(|e| tracing::debug!("the icon in the tray was not changed: {e}"))
    .is_err()
}

/// Starts the tray and keeps it in step with the store.
pub(crate) fn start(core: CoreHandle, cx: &mut App) {
  let store = store::entity(cx);
  let first = {
    let store = store.read(cx);
    Model::new(&store.conn, &store.app)
  };
  let tray = match spawn(Arc::new(core), app::commands(cx), first.clone()) {
    Ok(tray) => tray,
    Err(e) => {
      tracing::error!("the tray did not start: {e}");
      return;
    }
  };
  let Tray { models, wake, ended } = tray;
  let mut last = first;
  let changed = wake.clone();
  let updates = models.clone();
  cx.observe(&store, move |store, cx| {
    let store = store.read(cx);
    let model = Model::new(&store.conn, &store.app);
    if model != last {
      last = model.clone();
      let _ = updates.send(Some(model));
      changed.set();
    }
  })
  .detach();
  // An icon that nobody removes stays in the task bar until the mouse passes over it.
  let mut ended = Some(ended);
  cx.on_app_quit(move |_| {
    let _ = models.send(None);
    wake.set();
    let ended = ended.take();
    async move {
      if let Some(ended) = ended {
        let _ = ended.await;
      }
    }
  })
  .detach();
}

struct Tray {
  /// `None` takes the icon away and ends the thread.
  models: Sender<Option<Model>>,
  wake: Arc<Wake>,
  ended: oneshot::Receiver<()>,
}

fn spawn(core: Arc<dyn TrayCore>, ui: UnboundedSender<UiCmd>, first: Model) -> std::io::Result<Tray> {
  let (models, received) = channel();
  let (done, ended) = oneshot::channel();
  let wake = Arc::new(Wake::new()?);
  let woken = wake.clone();
  let (chosen, clicked) = (core.clone(), ui.clone());
  MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
    choose(&event.id.0, &*chosen, &clicked)
  })));
  TrayIconEvent::set_event_handler(Some(move |event| {
    if let TrayIconEvent::Click {
      button: MouseButton::Left,
      button_state: MouseButtonState::Up,
      ..
    } = event
    {
      send(&ui, UiCmd::Reveal);
    }
  }));
  thread::Builder::new().name("gp-tray".into()).spawn(move || {
    serve(first, core, &received, &woken);
    let _ = done.send(());
  })?;
  Ok(Tray { models, wake, ended })
}

/// Shows each model and runs the busy animation, until the end of `models` or a `None` in it.
fn serve(first: Model, core: Arc<dyn TrayCore>, models: &Receiver<Option<Model>>, wake: &Wake) {
  let mut item = Item {
    art: Art::new(first.concept),
    model: first,
    frame: 0,
    icon: None,
    refused: false,
    core,
  };
  item.offer();
  let mut pause = item.pause();
  let mut since = Instant::now();
  loop {
    wake.wait(pause.map(|pause| pause.saturating_sub(since.elapsed())));
    loop {
      match models.try_recv() {
        Ok(Some(model)) => item.show(model),
        Ok(None) | Err(TryRecvError::Disconnected) => return,
        Err(TryRecvError::Empty) => break,
      }
    }
    // Models that come one after the other do not put the tick off; another pause starts anew.
    let due = item.pause() == pause && pause.is_some_and(|pause| since.elapsed() >= pause);
    if due {
      item.tick();
    }
    if due || item.pause() != pause {
      pause = item.pause();
      since = Instant::now();
    }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Mutex;

  use futures::channel::mpsc::unbounded;
  use gp_client_core::protocol::DisconnectReason;
  use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot, Phase};
  use tray_icon::menu::MenuItemKind;

  use super::model::fixtures::{ended, english, failure, phase, unlocked};
  use super::*;

  /// The menu as lines, two spaces of indent per submenu level; a line ends in ` [off]` when disabled.
  fn lines(items: Vec<MenuItemKind>, indent: &str) -> Vec<String> {
    let line = |text: String, enabled: bool| format!("{indent}{text}{}", if enabled { "" } else { " [off]" });
    let mut out = Vec::new();
    for item in items {
      match item {
        MenuItemKind::MenuItem(item) => out.push(line(item.text(), item.is_enabled())),
        MenuItemKind::Submenu(menu) => {
          out.push(line(menu.text(), menu.is_enabled()));
          out.extend(lines(menu.items(), "  "));
        }
        _ => out.push("-".into()),
      }
    }
    out
  }

  fn menu_lines(model: &Model) -> Vec<String> {
    lines(menu(model).expect("a menu").items(), "")
  }

  #[test]
  fn the_menu_follows_the_state() {
    let vault = unlocked(&["Work", "R&D lab_2"]);
    let idle = english(&ConnSnapshot::default(), &vault);
    assert_eq!(
      menu_lines(&idle),
      [
        "Open GP Client",
        "-",
        "Status: Disconnected [off]",
        "Connect with",
        "  Work",
        "  R&&D lab_2",
        "Disconnect [off]",
        "-",
        "Quit",
      ]
    );
    assert_eq!(tooltip(&idle), "GP Client\nDisconnected");
    let connected = english(&phase(Phase::Connected), &vault);
    assert_eq!(
      menu_lines(&connected)[2..7],
      [
        "Status: Connected [off]",
        "Connect with [off]",
        "  Already connected [off]",
        "Disconnect",
        "-",
      ]
    );
    let mut locked = AppSnapshot::default();
    locked.vault.exists = true;
    let failed = english(&ended(DisconnectReason::Failed { failure: failure() }), &locked);
    assert_eq!(
      menu_lines(&failed)[2..5],
      [
        "Status: Error [off]",
        "Connect with",
        "  Unlock the app to list identities [off]"
      ]
    );
  }

  #[derive(Default)]
  struct Recorder(Mutex<Vec<String>>);

  impl TrayCore for Recorder {
    fn connect(&self, identity: &str) {
      self.0.lock().expect("no panic").push(format!("connect {identity}"));
    }

    fn disconnect(&self) {
      self.0.lock().expect("no panic").push("disconnect".into());
    }

    fn set_tray_online(&self, _online: bool) {}
  }

  #[test]
  fn a_choice_reaches_the_app_or_core_with_the_name_as_written() {
    let core = Recorder::default();
    let (ui, mut commands) = unbounded();
    let names = ["quit", "R&D lab_2", "connect/x"];
    let model = english(&ConnSnapshot::default(), &unlocked(&names));
    let menu = menu(&model).expect("a menu");
    let items = menu.items();
    let Some(MenuItemKind::Submenu(connect)) = items.get(3) else {
      panic!("the fourth entry lists the identities");
    };
    for item in connect.items() {
      choose(&item.id().0, &core, &ui);
    }
    for item in [&items[6], &items[0], &items[4]] {
      choose(&item.id().0, &core, &ui);
    }
    let asked = std::mem::take(&mut *core.0.lock().expect("no panic"));
    assert_eq!(
      asked,
      ["connect quit", "connect R&D lab_2", "connect connect/x", "disconnect"]
    );
    assert_eq!(commands.try_recv().ok(), Some(UiCmd::Quit));
    assert_eq!(commands.try_recv().ok(), Some(UiCmd::Reveal));
    assert!(commands.try_recv().is_err());
  }

  #[test]
  fn the_art_of_both_concepts_becomes_icons() {
    for concept in [Concept::Shield, Concept::Ring] {
      assert_eq!(Art::new(concept).frames.len(), 12);
    }
  }
}
