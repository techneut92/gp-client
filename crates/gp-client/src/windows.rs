//! The three windows of design 1.8: options, reveal, close to tray, quit.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gp_client_core::APP_ID;
use gp_client_core::config::InterfaceSize;
use gpui_kit::{
  AnyWindowHandle, App, Bounds, Global, KeyBinding, Pixels, PlatformDisplay, Size, Window, WindowBackgroundAppearance,
  WindowBounds, WindowDecorations, WindowId, WindowKind, WindowOptions, size,
};
use image::{ImageFormat, RgbaImage};

use crate::store::{self, EditorState, SettingsTab};
use crate::theme::tokens::{EDITOR_SIZE, MAIN_SIZE, SETTINGS_SIZE};
use crate::theme::{self, exact, px, px_in};
use crate::views::SurfaceView;
use crate::{i18n, platform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Surface {
  Main,
  Editor,
  Settings,
}

impl Surface {
  /// The content box, which is also the surface (1.8), in whole pixels: the parts of a Wayland window do not
  /// all round a half one the same way.
  pub(crate) fn size(self) -> Size<Pixels> {
    let (w, h) = match self {
      Surface::Main => MAIN_SIZE,
      Surface::Editor => EDITOR_SIZE,
      Surface::Settings => SETTINGS_SIZE,
    };
    size(px(w).ceil(), px(h).ceil())
  }

  /// The size it gets on a screen with `room`. In a window that is lower than its page, the page scrolls.
  pub(crate) fn size_in(self, room: Option<Size<Pixels>>) -> Size<Pixels> {
    room.map_or(self.size(), |room| self.size().min(&room))
  }

  /// Whether `window` is lower than its page. It is as large as whole pixels of the screen make it, which can be a part
  /// of one less.
  pub(crate) fn is_cut(self, window: &Window) -> bool {
    window.viewport_size().height + exact(1.) < self.size().height
  }

  pub(crate) fn title(self) -> &'static str {
    match self {
      Surface::Main => i18n::app_name(),
      Surface::Editor => i18n::manager_title(),
      Surface::Settings => i18n::settings_title(),
    }
  }
}

/// The window icon that X11 task lists and window switchers read (`_NET_WM_ICON`), as 1.6.1's windows
/// had; Wayland takes the desktop file's.
static ICON: LazyLock<Arc<RgbaImage>> = LazyLock::new(|| {
  let png = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/icons/128x128/io.github.techneut92.GPClient.png"
  ));
  let icon = image::load_from_memory_with_format(png, ImageFormat::Png).expect("the bundled icon is a PNG");
  Arc::new(icon.into_rgba8())
});

pub(crate) fn options(bounds: Bounds<Pixels>) -> WindowOptions {
  WindowOptions {
    window_bounds: Some(WindowBounds::Windowed(bounds)),
    titlebar: None,
    focus: true,
    show: true,
    kind: WindowKind::Normal,
    is_resizable: false,
    window_background: WindowBackgroundAppearance::Opaque,
    app_id: Some(APP_ID.to_owned()),
    // Windows would hold the window to it when it has to become smaller.
    window_min_size: None,
    window_decorations: Some(WindowDecorations::Client),
    inactive_frame_interval: None,
    icon: Some(ICON.clone()),
    ..WindowOptions::default()
  }
}

/// How long a window [`show`] opened counts as arriving while it has not been active yet.
const FIRST_FOCUS: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
struct Shown {
  /// `None` until GPUI has opened the window, which it does on its next turn.
  handle: Option<AnyWindowHandle>,
  /// From opening until the window is first active, for at most [`FIRST_FOCUS`]: Wayland marks a
  /// window active only once the compositor has focused it, so a reveal in that time keeps it.
  arriving: bool,
  /// What its screen has room for, once the system has told on which screen it is.
  room: Option<Size<Pixels>>,
  /// The size the window was last given. It is not given again where the window manager made something else of it.
  size: Size<Pixels>,
}

/// The open windows. GPUI on Linux cannot hide a window, so "hidden" means "not open".
#[derive(Default)]
struct Windows(HashMap<Surface, Shown>);

impl Global for Windows {}

pub(crate) fn init(cx: &mut App) {
  cx.set_global(Windows::default());
  bind_keys(cx);
  cx.on_window_closed(|cx, id| {
    cx.global_mut::<Windows>()
      .0
      .retain(|_, shown| shown.handle.is_none_or(|handle| handle.window_id() != id));
  })
  .detach();
  cx.observe_displays(|_, cx| {
    for (surface, handle) in opened(cx) {
      let _ = handle.update(cx, |_, window, cx| measure(surface, window, cx));
    }
    fit(cx);
  })
  .detach();
}

fn opened(cx: &App) -> Vec<(Surface, AnyWindowHandle)> {
  let windows = cx.global::<Windows>().0.iter();
  windows
    .filter_map(|(surface, shown)| Some((*surface, shown.handle?)))
    .collect()
}

/// The height, in the full design, below which the page between the header and the button to connect is too low
/// to use.
pub(crate) const LEAST_HEIGHT: f32 = 366.0;

/// What a screen has room for beside its panels.
fn room_of(screen: &dyn PlatformDisplay) -> Size<Pixels> {
  let room = screen.visible_bounds().size;
  #[cfg(feature = "capture")]
  let room = crate::views::pinned::SCREEN.get().unwrap_or(room);
  room.map(|side| side.floor())
}

/// That of the screen where a window opens. Wayland tells of none before the window is on it.
fn first_room(cx: &App) -> Option<Size<Pixels>> {
  cx.primary_display().map(|screen| room_of(&*screen))
}

/// The rooms of all open windows, else that of the screen where the first one opens.
fn rooms(cx: &App) -> Vec<Size<Pixels>> {
  let windows = cx.global::<Windows>().0.values();
  let rooms: Vec<_> = windows.filter_map(|shown| shown.room).collect();
  if rooms.is_empty() {
    return first_room(cx).into_iter().collect();
  }
  rooms
}

/// Whether the windows can be used when the interface is `drawn` that large: the widest one is not cut off, and none
/// is so low that its page is out of reach. The usual size is not refused, as the app had only that one.
pub(crate) fn has_room(drawn: InterfaceSize, cx: &App) -> bool {
  let fits =
    |room: Size<Pixels>| px_in(EDITOR_SIZE.0, drawn) <= room.width && px_in(LEAST_HEIGHT, drawn) <= room.height;
  drawn <= InterfaceSize::USUAL || rooms(cx).into_iter().all(fits)
}

gpui_kit::actions!(gp_size, [Larger, Smaller, Usual]);

/// Those of a browser, with `=` for the plus that needs Shift. On Linux the plus and the minus of the number pad have
/// names of their own.
fn bind_keys(cx: &mut App) {
  cx.bind_keys([
    KeyBinding::new("ctrl-+", Larger, None),
    KeyBinding::new("ctrl-=", Larger, None),
    KeyBinding::new("ctrl-add", Larger, None),
    KeyBinding::new("ctrl--", Smaller, None),
    KeyBinding::new("ctrl-subtract", Smaller, None),
    KeyBinding::new("ctrl-0", Usual, None),
  ]);
  cx.on_action(|_: &Larger, cx| choose(larger(cx), cx));
  cx.on_action(|_: &Smaller, cx| choose(theme::interface_size().smaller(), cx));
  cx.on_action(|_: &Usual, cx| choose(Some(InterfaceSize::USUAL), cx));
}

/// The next size up from what is drawn, when there is one and the screens have room for it.
pub(crate) fn larger(cx: &App) -> Option<InterfaceSize> {
  let next = theme::interface_size().larger()?;
  has_room(next, cx).then_some(next)
}

/// Keeps `size` as the choice of the user. The windows follow when core has it.
pub(crate) fn choose(size: Option<InterfaceSize>, cx: &App) {
  if let Some(size) = size {
    store::core(cx).set_interface_size(size);
  }
}

/// Draws the interface in the size that the user chose, or in the largest one below it that the screens have room
/// for. The choice itself stays, for when a larger screen is there again.
pub(crate) fn fit(cx: &mut App) {
  let chosen = store::entity(cx).read(cx).app.config.interface_size;
  draw_in(chosen, cx);
}

/// Gives every window the size that belongs to `wanted`, or to the largest size of the interface below it that fits.
fn draw_in(wanted: InterfaceSize, cx: &mut App) {
  let fitting = std::iter::successors(Some(wanted), |size| size.smaller()).find(|size| has_room(*size, cx));
  let drawn = fitting.unwrap_or(wanted);
  theme::set_interface_size(drawn);
  cx.refresh_windows();
  for (surface, handle) in opened(cx) {
    let _ = handle.update(cx, |_, window, cx| {
      let Some(shown) = cx.global_mut::<Windows>().0.get_mut(&surface) else {
        return;
      };
      let size = surface.size_in(shown.room);
      if shown.size != size {
        // Windows gives a minimized window no other size, so that one gets it when it is back.
        if window.is_visible() {
          shown.size = size;
        }
        platform::resize(window, size, cx);
      }
    });
  }
}

/// Reads what the screen of `window` has room for, and whether that is something else than before.
fn measure(surface: Surface, window: &Window, cx: &mut App) -> bool {
  let room = window.display(cx).map(|screen| room_of(&*screen));
  let shown = cx.global_mut::<Windows>().0.get_mut(&surface);
  match shown {
    Some(shown) if room.is_some() && shown.room != room => {
      shown.room = room;
      true
    }
    _ => false,
  }
}

/// `window` moved, or its screen changed. The interface only becomes smaller here: at the edge of two screens it
/// would go up and down with every step of the mouse. It is as large as the user chose again when a window opens.
fn moved(surface: Surface, window: &Window, cx: &mut App) {
  if measure(surface, window, cx) {
    cx.defer(|cx| draw_in(theme::interface_size(), cx));
  }
}

/// The window `id` has arrived: a reveal from now on treats it as any other open window.
fn settle(id: WindowId, cx: &mut App) {
  for shown in cx.global_mut::<Windows>().0.values_mut() {
    if shown.handle.is_some_and(|handle| handle.window_id() == id) {
      shown.arriving = false;
    }
  }
}

/// Open, or opening.
pub(crate) fn is_open(surface: Surface, cx: &App) -> bool {
  cx.global::<Windows>().0.contains_key(&surface)
}

/// Brings a window to the front. An open window stays when it is active or still arriving. On X11 an
/// open window that is minimized or behind another one is brought forward where the user left it, as
/// 1.6.1 did (gpui-capabilities 7.4); elsewhere it is opened anew, because COSMIC drops an activation
/// without a token (G11). A closed window opens centred.
pub(crate) fn show(surface: Surface, cx: &mut App) {
  if let Some(Shown { handle, arriving, .. }) = cx.global::<Windows>().0.get(&surface).copied() {
    let Some(handle) = handle else { return };
    let kept = handle.update(cx, |_, window, _| {
      if arriving || window.is_window_active() || platform::activate(window) {
        return true;
      }
      window.remove_window();
      false
    });
    if matches!(kept, Ok(true)) {
      cx.defer(fit);
      return;
    }
    cx.global_mut::<Windows>().0.remove(&surface);
  }
  fit(cx);
  let rooms = rooms(cx).into_iter().chain(first_room(cx));
  let room = rooms.reduce(|a, b| a.min(&b));
  let size = surface.size_in(room);
  let options = options(Bounds {
    size,
    ..Bounds::centered(None, size, cx)
  });
  #[cfg(feature = "demo")]
  let options = crate::views::pinned::unseen(options);
  let opened = gpui_kit::open_window(options, cx, move |window, cx| {
    window.set_window_title(surface.title());
    platform::prepare(window, surface == Surface::Main);
    window.on_window_should_close(cx, move |_, cx| {
      closing(surface, cx);
      true
    });
    let view = SurfaceView::build(surface, window, cx);
    let id = window.window_handle().window_id();
    view.update(cx, |_, cx| {
      cx.observe_window_activation(window, move |_, window, cx| {
        if window.is_window_active() {
          settle(id, cx);
        }
      })
      .detach();
      cx.observe_window_bounds(window, move |_, window, cx| moved(surface, window, cx))
        .detach();
      cx.observe_window_display(window, move |_, window, cx| moved(surface, window, cx))
        .detach();
      cx.observe_window_visibility(window, move |_, visibility, _, cx| {
        if visibility.is_visible() {
          cx.defer(|cx| draw_in(theme::interface_size(), cx));
        }
      })
      .detach();
    });
    moved(surface, window, cx);
    view
  });
  let opening = Shown {
    handle: None,
    arriving: true,
    room: None,
    size,
  };
  cx.global_mut::<Windows>().0.insert(surface, opening);
  cx.spawn(async move |cx| {
    let opened = opened.await;
    let handle = cx.update(|cx| {
      let windows = &mut cx.global_mut::<Windows>().0;
      match opened {
        Ok((handle, _)) => {
          if let Some(shown) = windows.get_mut(&surface) {
            shown.handle = Some(handle);
          }
          // What changed while it opened could not reach it yet.
          draw_in(theme::interface_size(), cx);
          Some(handle)
        }
        Err(e) => {
          windows.remove(&surface);
          tracing::error!("opening the {surface:?} window failed: {e:#}");
          None
        }
      }
    });
    if let Some(handle) = handle {
      cx.background_executor().timer(FIRST_FOCUS).await;
      cx.update(|cx| settle(handle.window_id(), cx));
    }
  })
  .detach();
}

pub(crate) fn reveal(cx: &mut App) {
  show(Surface::Main, cx);
}

/// A prompt or a failure while the main window is closed reveals it (1.8, Q9).
pub(crate) fn reveal_if_closed(cx: &mut App) {
  if !is_open(Surface::Main, cx) {
    reveal(cx);
  }
}

/// How long a hidden start waits for the tray to come online.
const TRAY_GRACE: Duration = Duration::from_secs(3);

/// Start minimized (1.8) holds only while a tray shows GP Client: without one [`TRAY_GRACE`] after
/// start, the main window opens, as 1.6.1 hid it only once its tray had registered.
pub(crate) fn start_hidden(cx: &mut App) {
  cx.spawn(async move |cx| {
    cx.background_executor().timer(TRAY_GRACE).await;
    cx.update(|cx| {
      if !store::entity(cx).read(cx).app.tray_online {
        reveal_if_closed(cx);
      }
    });
  })
  .detach();
}

pub(crate) fn open_settings(tab: SettingsTab, cx: &mut App) {
  store::entity(cx).update(cx, |store, cx| {
    store.ui.settings_tab = tab;
    cx.notify();
  });
  show(Surface::Settings, cx);
}

/// Opens the editor on `identity`; with unsaved edits of another identity it first only warns (M17).
pub(crate) fn open_editor(identity: Option<String>, cx: &mut App) {
  store::entity(cx).update(cx, |store, cx| {
    store.ui.editor.open(identity, Instant::now());
    cx.notify();
  });
  show(Surface::Editor, cx);
}

/// What closing a window means: the main window goes to the tray while the tray is online, else
/// closing it quits (R27). Closing the editor drops its draft, as 1.6.1 did, and closing settings its
/// scroll offsets and a failed save's error; a re-creation by [`show`] keeps them.
fn closing(surface: Surface, cx: &mut App) {
  let store = store::entity(cx);
  match surface {
    Surface::Main if !store.read(cx).app.tray_online => quit(cx),
    Surface::Main => {}
    Surface::Editor => store.update(cx, |store, cx| {
      store.ui.editor = EditorState::default();
      cx.notify();
    }),
    Surface::Settings => store.update(cx, |store, cx| {
      store.ui.settings_scroll.clear();
      store.ui.settings_save_error = None;
      cx.notify();
    }),
  }
}

/// The header's close button.
pub(crate) fn close(surface: Surface, window: &mut Window, cx: &mut App) {
  closing(surface, cx);
  window.remove_window();
}

/// Closes the window that shows `surface` now, as its close button does, wherever [`show`] has put it
/// since the action that closes it began.
pub(crate) fn close_shown(surface: Surface, cx: &mut App) {
  let Some(handle) = cx.global::<Windows>().0.get(&surface).and_then(|shown| shown.handle) else {
    return;
  };
  if handle.update(cx, |_, window, cx| close(surface, window, cx)).is_err() {
    tracing::info!("the {surface:?} window was gone when it was to close");
  }
}

/// Tray Quit and closing the main window without a tray: disconnect first (core caps it at 3 s).
pub(crate) fn quit(cx: &mut App) {
  let done = store::core(cx).quit();
  cx.spawn(async move |cx| {
    let _ = done.await;
    cx.update(|cx| cx.quit());
  })
  .detach();
}

/// After a locale switch: new window titles and a re-render of every window, nothing re-created.
pub(crate) fn relocalize(cx: &mut App) {
  for (surface, handle) in opened(cx) {
    let _ = handle.update(cx, |_, window, _| window.set_window_title(surface.title()));
  }
  cx.refresh_windows();
}

/// The size limits of the vendored GPUI Linux backend, which keep these windows at their size; it is
/// no workspace member, so its tests run here.
#[cfg(test)]
#[rustfmt::skip]
#[path = "../../../vendor/gpui-pre-linux/src/linux/size_limits.rs"]
mod size_limits;

#[cfg(test)]
const SURFACES: [Surface; 3] = [Surface::Main, Surface::Editor, Surface::Settings];

#[cfg(test)]
mod tests {
  use gpui_kit::point;

  use super::*;

  #[test]
  fn options_follow_1_8_with_the_app_icon() {
    let bounds = Bounds {
      origin: point(px(10.), px(20.)),
      size: Surface::Main.size(),
    };
    let o = options(bounds);
    assert_eq!(o.window_min_size, None);
    assert_eq!(o.window_bounds, Some(WindowBounds::Windowed(bounds)));
    assert!(o.titlebar.is_none());
    assert_eq!(o.window_decorations, Some(WindowDecorations::Client));
    assert_eq!(o.window_background, WindowBackgroundAppearance::Opaque);
    assert!(!o.is_resizable);
    assert_eq!(o.kind, WindowKind::Normal);
    assert_eq!(o.app_id.as_deref(), Some("io.github.techneut92.GPClient"));
    assert_eq!(o.inactive_frame_interval, None);
    assert_eq!(o.icon.as_deref().map(RgbaImage::dimensions), Some((128, 128)));
  }

  #[test]
  fn every_window_is_whole_pixels_in_every_size() {
    let sizes = |drawn| {
      theme::set_interface_size(drawn);
      SURFACES.map(|surface| {
        let Size { width, height } = surface.size().map(f32::from);
        (width, height)
      })
    };
    for drawn in InterfaceSize::STEPS {
      for (width, height) in sizes(drawn) {
        assert_eq!((width.fract(), height.fract()), (0., 0.), "{drawn:?}");
      }
    }
    let [smallest, .., largest] = InterfaceSize::STEPS;
    assert_eq!(sizes(smallest), [(325., 577.), (493., 538.), (460., 544.)]);
    assert_eq!(sizes(largest), [(812., 1442.), (1232., 1344.), (1148., 1358.)]);
    let usual = sizes(InterfaceSize::USUAL);
    assert_eq!(usual, [(406., 721.), (616., 672.), (574., 679.)]);
  }

  #[test]
  fn titles_are_the_1_6_1_keys() {
    i18n::with_locale(i18n::Locale::En, || {
      assert_eq!(Surface::Main.title(), "GP Client");
      assert_eq!(Surface::Editor.title(), "Identities");
      assert_eq!(Surface::Settings.title(), "Advanced settings");
    });
  }
}

#[cfg(all(test, feature = "capture"))]
pub(crate) mod headless {
  use std::cell::RefCell;
  use std::rc::Rc;

  use gpui_kit::{
    AnyView, AnyWindowHandle, AppContext, Context, EntityId, IntoElement, ParentElement, Render, StyleRefinement,
    Styled, TestAppContext, VisualTestContext, WindowVisibility, base, div, point,
  };

  use super::*;
  use crate::i18n::{Locale, with_locale};
  use crate::store::headless::{Core, english, start};
  use crate::store::{MainRoute, StoreEvent};
  use crate::views::pinned;

  fn handle(surface: Surface, cx: &App) -> Option<AnyWindowHandle> {
    cx.global::<Windows>().0.get(&surface).and_then(|shown| shown.handle)
  }

  /// Shows `surface` and, as a window manager does with a new window, activates it.
  fn open(surface: Surface, cx: &mut TestAppContext) -> AnyWindowHandle {
    with_locale(Locale::En, || cx.update(|cx| show(surface, cx)));
    cx.run_until_parked();
    let window = cx.update(|cx| handle(surface, cx)).expect("the window is open");
    window
      .update(cx, |_, window, _| window.activate_window())
      .expect("the window is open");
    cx.run_until_parked();
    window
  }

  fn root(window: AnyWindowHandle, cx: &mut TestAppContext) -> EntityId {
    window
      .update(cx, |view, _, _| view.entity_id())
      .expect("the window is open")
  }

  fn sorted(mut windows: Vec<AnyWindowHandle>) -> Vec<AnyWindowHandle> {
    windows.sort_by_key(|w| w.window_id().as_u64());
    windows
  }

  /// The texts a [`Probe`] rendered, one per render.
  type Rendered = Rc<RefCell<Vec<&'static str>>>;

  /// Catalog text that reads no entity, so only a refresh of every window redraws it.
  struct Probe(Rendered);

  impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
      let text = i18n::common_cancel();
      self.0.borrow_mut().push(text);
      div().child(text)
    }
  }

  /// Holds a [`Probe`] as a cached view, which a store notify alone never re-renders.
  struct Cached(AnyView);

  impl Render for Cached {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
      self.0.clone().cached(StyleRefinement::default().size_full())
    }
  }

  fn probe(window: AnyWindowHandle, cx: &mut TestAppContext) -> Rendered {
    let rendered = Rendered::default();
    let view = window
      .update(cx, |_, window, cx| base::Root::read(window, cx).view().clone())
      .expect("the window is open")
      .downcast::<SurfaceView>()
      .expect("the window shows a surface");
    let texts = rendered.clone();
    view.update(cx, |view, cx| {
      let probe = cx.new(|_| Probe(texts));
      view.content = Some(cx.new(|_| Cached(probe.into())).into());
      cx.notify();
    });
    rendered
  }

  fn close(surface: Surface, cx: &mut TestAppContext) -> bool {
    let window = cx.update(|cx| handle(surface, cx)).expect("the window is open");
    VisualTestContext::from_window(window, cx).simulate_close()
  }

  fn main_open(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| is_open(Surface::Main, cx))
  }

  #[gpui_kit::test]
  fn show_keeps_an_active_window_and_replaces_an_inactive_one(cx: &mut TestAppContext) {
    let _core = start(english(), cx);
    let settings = open(Surface::Settings, cx);
    let view = root(settings, cx);
    assert_eq!(open(Surface::Settings, cx), settings);
    assert_eq!(root(settings, cx), view);

    let editor = open(Surface::Editor, cx);
    let replaced = open(Surface::Settings, cx);
    assert_ne!(replaced, settings);
    assert_eq!(sorted(cx.windows()), sorted(vec![editor, replaced]));
    assert_eq!(cx.update(|cx| handle(Surface::Settings, cx)), Some(replaced));
  }

  /// A second start's `show`, or a double click on the tray, can land before the compositor has
  /// focused the window the first one opened.
  #[gpui_kit::test]
  fn a_window_that_was_not_focused_yet_is_kept_for_its_first_second(cx: &mut TestAppContext) {
    let _core = start(english(), cx);
    with_locale(Locale::En, || {
      cx.update(|cx| {
        show(Surface::Main, cx);
        show(Surface::Main, cx);
      })
    });
    cx.run_until_parked();
    let first = cx.update(|cx| handle(Surface::Main, cx)).expect("the window is open");
    assert_eq!(cx.windows(), [first]);
    let view = root(first, cx);
    let shown = |cx: &mut TestAppContext| {
      with_locale(Locale::En, || cx.update(|cx| show(Surface::Main, cx)));
      cx.run_until_parked();
      cx.update(|cx| handle(Surface::Main, cx)).expect("the window is open")
    };
    cx.executor().advance_clock(FIRST_FOCUS - Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(shown(cx), first);
    assert_eq!(root(first, cx), view);
    assert_eq!(cx.windows(), [first]);

    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    let replaced = shown(cx);
    assert_ne!(replaced, first);
    assert_eq!(cx.windows(), [replaced]);
  }

  #[gpui_kit::test]
  fn a_locale_switch_from_core_retitles_and_redraws_every_window_and_keeps_the_ui_state(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    cx.update(|cx| {
      core.store.update(cx, |store, _| {
        store.ui.main_route = MainRoute::Details;
        store.ui.settings_tab = SettingsTab::Support;
        store.ui.editor.identity = Some("work".into());
        store.ui.editor.dirty = true;
      })
    });
    let windows = SURFACES.map(|surface| open(surface, cx));
    let views = windows.map(|window| root(window, cx));
    let rendered = windows.map(|window| probe(window, cx));
    cx.run_until_parked();
    let english = with_locale(Locale::En, i18n::common_cancel);
    let before = rendered.each_ref().map(|r| r.borrow().len());
    assert!(before.iter().all(|n| *n > 0));
    assert_eq!(gp_client_core::sso::strings_language().as_deref(), Some("en"));

    core.app.send_modify(|app| app.config.locale = Some("nl".into()));
    cx.run_until_parked();

    assert!(core.emitted.borrow().contains(&StoreEvent::LocaleChanged));
    assert_eq!(gp_client_core::sso::strings_language().as_deref(), Some("nl"));
    assert_eq!(i18n::current(), Locale::Nl);
    assert_eq!(sorted(cx.windows()), sorted(windows.to_vec()));
    assert_eq!(windows.map(|window| root(window, cx)), views);
    for (surface, window) in SURFACES.into_iter().zip(windows) {
      let title = VisualTestContext::from_window(window, cx).window_title();
      assert_eq!(title.as_deref(), Some(with_locale(Locale::Nl, || surface.title())));
    }
    assert_ne!(
      with_locale(Locale::Nl, || Surface::Settings.title()),
      with_locale(Locale::En, || Surface::Settings.title())
    );
    let dutch = with_locale(Locale::Nl, i18n::common_cancel);
    assert_ne!(dutch, english);
    for (rendered, before) in rendered.iter().zip(before) {
      let rendered = rendered.borrow();
      assert_eq!(rendered[before - 1], english);
      assert!(rendered.len() > before);
      assert_eq!(rendered.last(), Some(&dutch));
    }
    cx.update(|cx| {
      let ui = &core.store.read(cx).ui;
      assert_eq!(ui.main_route, MainRoute::Details);
      assert_eq!(ui.settings_tab, SettingsTab::Support);
      assert_eq!(ui.editor.identity.as_deref(), Some("work"));
      assert!(ui.editor.dirty);
    });
  }

  fn screen(width: f32, height: f32) {
    pinned::SCREEN.set(Some(size(exact(width), exact(height))));
  }

  /// The width and height of each open window, in the order of [`SURFACES`].
  fn sizes(cx: &mut TestAppContext) -> Vec<(f32, f32)> {
    let shown = |cx: &mut TestAppContext| SURFACES.map(|surface| cx.update(|cx| handle(surface, cx)));
    let windows = shown(cx).into_iter().flatten();
    windows
      .map(|window| {
        let bounds = window
          .update(cx, |_, window, _| window.bounds())
          .expect("the window is open");
        (f32::from(bounds.size.width), f32::from(bounds.size.height))
      })
      .collect()
  }

  fn choose(percent: u16, core: &Core, cx: &mut TestAppContext) {
    let chosen = InterfaceSize::STEPS.into_iter().find(|step| step.percent() == percent);
    core
      .app
      .send_modify(|app| app.config.interface_size = chosen.expect("a step"));
    cx.run_until_parked();
  }

  #[gpui_kit::test]
  fn the_keys_of_a_browser_change_the_size_in_every_window(cx: &mut TestAppContext) {
    let mut core = start(english(), cx);
    screen(2560., 1600.);
    for surface in SURFACES {
      let window = open(surface, cx);
      while core.sent.try_next().is_some() {}
      let mut window = VisualTestContext::from_window(window, cx);
      for (keys, percent) in [
        ("ctrl-+", 110),
        ("ctrl-=", 110),
        ("ctrl-add", 110),
        ("ctrl--", 90),
        ("ctrl-subtract", 90),
        ("ctrl-0", 100),
      ] {
        window.simulate_keystrokes(keys);
        let sent = core.sent.try_next_detail();
        assert_eq!(
          sent,
          Some(format!("set_interface_size {percent}")),
          "{keys} in {surface:?}"
        );
        assert_eq!(core.sent.try_next(), None);
      }
    }
    choose(80, &core, cx);
    let window = open(Surface::Main, cx);
    while core.sent.try_next().is_some() {}
    VisualTestContext::from_window(window, cx).simulate_keystrokes("ctrl--");
    assert_eq!(core.sent.try_next(), None, "80 % is the smallest");
  }

  /// The windows have moved to another screen, or a panel comes or goes.
  fn screens_changed(cx: &mut TestAppContext) {
    cx.update(|cx| {
      for (surface, handle) in opened(cx) {
        let _ = handle.update(cx, |_, window, cx| moved(surface, window, cx));
      }
    });
    cx.run_until_parked();
  }

  #[gpui_kit::test]
  fn every_open_window_follows_the_size_at_once(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    screen(2560., 1600.);
    let windows = SURFACES.map(|surface| open(surface, cx));
    let views = windows.map(|window| root(window, cx));
    let rendered = windows.map(|window| probe(window, cx));
    cx.run_until_parked();
    assert_eq!(sizes(cx), [(406., 721.), (616., 672.), (574., 679.)]);
    let before = rendered.each_ref().map(|r| r.borrow().len());

    choose(200, &core, cx);
    assert_eq!(theme::interface_size().percent(), 200);
    assert_eq!(sizes(cx), [(812., 1442.), (1232., 1344.), (1148., 1358.)]);
    assert_eq!(windows.map(|window| root(window, cx)), views);
    for (rendered, before) in rendered.iter().zip(before) {
      assert!(rendered.borrow().len() > before, "every window draws again");
    }

    choose(80, &core, cx);
    assert_eq!(sizes(cx), [(325., 577.), (493., 538.), (460., 544.)]);
    choose(100, &core, cx);
    assert_eq!(sizes(cx), [(406., 721.), (616., 672.), (574., 679.)]);
  }

  #[gpui_kit::test]
  fn a_minimized_window_gets_its_size_when_it_is_back(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    screen(2560., 1600.);
    let window = open(Surface::Main, cx);
    cx.simulate_window_visibility_change(window, WindowVisibility::Hidden);
    choose(150, &core, cx);
    // What Windows makes of it.
    cx.simulate_window_resize(window, size(exact(406.), exact(721.)));
    assert_eq!(sizes(cx), [(406., 721.)]);
    cx.simulate_window_visibility_change(window, WindowVisibility::Visible);
    cx.run_until_parked();
    assert_eq!(sizes(cx), [(609., 1082.)]);
  }

  #[gpui_kit::test]
  fn a_window_that_opens_later_has_the_size_too(cx: &mut TestAppContext) {
    let mut app = english();
    app.config.interface_size = InterfaceSize::STEPS[5];
    let _core = start(app, cx);
    screen(2560., 1600.);
    open(Surface::Settings, cx);
    assert_eq!(theme::interface_size().percent(), 150);
    assert_eq!(sizes(cx), [(861., 1019.)]);
  }

  /// A laptop of 1366 x 768 with and without a screen scale of 125 %, less a panel.
  #[gpui_kit::test]
  fn a_window_is_no_larger_than_the_screen_and_the_choice_comes_back(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    screen(1366., 720.);
    for surface in SURFACES {
      open(surface, cx);
    }
    choose(200, &core, cx);
    assert_eq!(theme::interface_size().percent(), 200);
    assert_eq!(sizes(cx), [(812., 720.), (1232., 720.), (1148., 720.)]);

    screen(1092., 566.);
    screens_changed(cx);
    assert_eq!(
      theme::interface_size().percent(),
      175,
      "200 % is too wide for the editor"
    );
    assert_eq!(sizes(cx), [(711., 566.), (1078., 566.), (1005., 566.)]);
    let kept = cx.update(|cx| store::entity(cx).read(cx).app.config.interface_size);
    assert_eq!(kept.percent(), 200);

    screen(2560., 1600.);
    screens_changed(cx);
    assert_eq!(
      theme::interface_size().percent(),
      175,
      "it does not grow under the mouse"
    );
    open(Surface::Settings, cx);
    cx.run_until_parked();
    assert_eq!(theme::interface_size().percent(), 200);
    assert_eq!(sizes(cx), [(812., 1442.), (1232., 1344.), (1148., 1358.)]);
  }

  #[gpui_kit::test]
  fn the_usual_size_is_never_refused_and_a_larger_one_is_only_offered_where_it_fits(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    let offered = |cx: &mut TestAppContext| -> Vec<u16> {
      let steps = InterfaceSize::STEPS.into_iter();
      cx.update(|cx| {
        steps
          .filter(|step| has_room(*step, cx))
          .map(InterfaceSize::percent)
          .collect()
      })
    };
    screen(600., 300.);
    assert_eq!(offered(cx), [80, 90, 100]);
    choose(125, &core, cx);
    open(Surface::Main, cx);
    assert_eq!(theme::interface_size().percent(), 100);
    assert_eq!(sizes(cx), [(406., 300.)]);
    for (width, height, largest) in [
      (1092., 566., 175),
      (1280., 672., 200),
      (1366., 720., 200),
      (1536., 816., 200),
      (1920., 500., 150),
    ] {
      screen(width, height);
      screens_changed(cx);
      assert_eq!(offered(cx).last(), Some(&largest), "{width} x {height}");
    }
  }

  #[gpui_kit::test]
  fn a_hidden_start_without_a_tray_opens_the_main_window_after_the_grace(cx: &mut TestAppContext) {
    let _core = start(english(), cx);
    cx.update(start_hidden);
    cx.run_until_parked();
    cx.executor().advance_clock(TRAY_GRACE - Duration::from_millis(1));
    cx.run_until_parked();
    assert!(!main_open(cx));
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert!(main_open(cx));
  }

  #[gpui_kit::test]
  fn a_hidden_start_with_a_tray_stays_hidden(cx: &mut TestAppContext) {
    let core = start(english(), cx);
    cx.update(start_hidden);
    cx.run_until_parked();
    core.app.send_modify(|app| app.tray_online = true);
    cx.executor().advance_clock(TRAY_GRACE);
    cx.run_until_parked();
    assert!(!main_open(cx));
  }

  #[gpui_kit::test]
  fn a_closed_window_drops_only_its_own_state_and_a_re_created_one_keeps_it(cx: &mut TestAppContext) {
    let mut app = english();
    app.tray_online = true;
    let core = start(app, cx);
    cx.update(|cx| open_editor(Some("work".into()), cx));
    cx.run_until_parked();
    cx.update(|cx| {
      core.store.update(cx, |store, _| {
        store.ui.editor.dirty = true;
        store.ui.settings_tab = SettingsTab::About;
        store
          .ui
          .settings_scroll
          .insert(SettingsTab::About, point(px(0.), px(-120.)));
      })
    });
    let editor = cx.update(|cx| handle(Surface::Editor, cx)).expect("the editor is open");
    open(Surface::Settings, cx);
    cx.executor().advance_clock(FIRST_FOCUS);
    cx.run_until_parked();
    let re_created = open(Surface::Editor, cx);
    assert_ne!(re_created, editor);
    let ui = |cx: &mut TestAppContext| {
      cx.update(|cx| {
        let ui = &store::entity(cx).read(cx).ui;
        (
          ui.editor.identity.clone(),
          ui.editor.dirty,
          ui.settings_scroll.len(),
          ui.settings_tab,
        )
      })
    };
    assert_eq!(ui(cx), (Some("work".into()), true, 1, SettingsTab::About));

    cx.update(|cx| open_editor(Some("home".into()), cx));
    assert_eq!(ui(cx).0.as_deref(), Some("work"));
    cx.update(|cx| open_editor(Some("home".into()), cx));
    assert_eq!(ui(cx), (Some("home".into()), false, 1, SettingsTab::About));

    open(Surface::Main, cx);
    assert!(close(Surface::Main, cx));
    assert_eq!(ui(cx), (Some("home".into()), false, 1, SettingsTab::About));
    assert!(close(Surface::Editor, cx));
    assert_eq!(ui(cx), (None, false, 1, SettingsTab::About));
    assert!(close(Surface::Settings, cx));
    assert_eq!(ui(cx), (None, false, 0, SettingsTab::About));
  }
}
