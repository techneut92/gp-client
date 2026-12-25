//! The three windows of design 1.8: options, reveal, close to tray, quit.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gp_client_core::APP_ID;
use gpui_kit::{
  AnyWindowHandle, App, Bounds, Global, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
  WindowId, WindowKind, WindowOptions, size,
};
use image::{ImageFormat, RgbaImage};

use crate::store::{self, EditorState, SettingsTab};
use crate::theme::px;
use crate::theme::tokens::{EDITOR_SIZE, MAIN_SIZE, SETTINGS_SIZE};
use crate::views::SurfaceView;
use crate::{i18n, platform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Surface {
  Main,
  Editor,
  Settings,
}

impl Surface {
  /// The content box, which is also the surface and the minimum size (1.8).
  pub(crate) fn size(self) -> Size<gpui_kit::Pixels> {
    let (w, h) = match self {
      Surface::Main => MAIN_SIZE,
      Surface::Editor => EDITOR_SIZE,
      Surface::Settings => SETTINGS_SIZE,
    };
    size(px(w), px(h))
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

/// `bounds` is smaller than the surface on a screen that is too low for it.
pub(crate) fn options(surface: Surface, bounds: Bounds<gpui_kit::Pixels>) -> WindowOptions {
  // Windows keeps a window at its smallest size even where that is larger than the screen, and then the
  // button at the bottom is out of sight.
  let smallest = if cfg!(windows) { bounds.size } else { surface.size() };
  WindowOptions {
    window_bounds: Some(WindowBounds::Windowed(bounds)),
    titlebar: None,
    focus: true,
    show: true,
    kind: WindowKind::Normal,
    is_resizable: false,
    window_background: WindowBackgroundAppearance::Opaque,
    app_id: Some(APP_ID.to_owned()),
    window_min_size: Some(smallest),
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
}

/// The open windows. GPUI on Linux cannot hide a window, so "hidden" means "not open".
#[derive(Default)]
struct Windows(HashMap<Surface, Shown>);

impl Global for Windows {}

pub(crate) fn init(cx: &mut App) {
  cx.set_global(Windows::default());
  cx.on_window_closed(|cx, id| {
    cx.global_mut::<Windows>()
      .0
      .retain(|_, shown| shown.handle.is_none_or(|handle| handle.window_id() != id));
  })
  .detach();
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
  if let Some(Shown { handle, arriving }) = cx.global::<Windows>().0.get(&surface).copied() {
    let Some(handle) = handle else { return };
    let kept = handle.update(cx, |_, window, _| {
      if arriving || window.is_window_active() || platform::activate(window) {
        return true;
      }
      window.remove_window();
      false
    });
    if matches!(kept, Ok(true)) {
      return;
    }
    cx.global_mut::<Windows>().0.remove(&surface);
  }
  let options = options(surface, Bounds::centered(None, surface.size(), cx));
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
    });
    view
  });
  let opening = Shown {
    handle: None,
    arriving: true,
  };
  cx.global_mut::<Windows>().0.insert(surface, opening);
  cx.spawn(async move |cx| {
    let opened = opened.await;
    let handle = cx.update(|cx| {
      let windows = &mut cx.global_mut::<Windows>().0;
      match opened {
        Ok((handle, _)) => {
          let shown = Shown {
            handle: Some(handle),
            arriving: true,
          };
          windows.insert(surface, shown);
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
  let open: Vec<(Surface, AnyWindowHandle)> = cx
    .global::<Windows>()
    .0
    .iter()
    .filter_map(|(s, w)| Some((*s, w.handle?)))
    .collect();
  for (surface, handle) in open {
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
mod tests {
  use gpui_kit::point;

  use super::*;

  #[test]
  fn options_follow_1_8_with_the_app_icon() {
    for (surface, (w, h)) in [
      (Surface::Main, MAIN_SIZE),
      (Surface::Editor, EDITOR_SIZE),
      (Surface::Settings, SETTINGS_SIZE),
    ] {
      let bounds = Bounds {
        origin: point(px(10.), px(20.)),
        size: surface.size(),
      };
      let o = options(surface, bounds);
      assert_eq!(o.window_min_size, Some(size(px(w), px(h))), "{surface:?}");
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
    let low = Bounds {
      origin: point(px(0.), px(0.)),
      size: size(px(MAIN_SIZE.0), px(MAIN_SIZE.1 - 70.)),
    };
    let smallest = options(Surface::Main, low).window_min_size;
    let kept = if cfg!(windows) { low.size } else { Surface::Main.size() };
    assert_eq!(smallest, Some(kept));
  }

  /// The parts of a Wayland window do not all round a half pixel the same way.
  #[test]
  fn every_window_is_whole_pixels() {
    let drawn = [Surface::Main, Surface::Editor, Surface::Settings].map(|surface| {
      let Size { width, height } = surface.size().map(f32::from);
      (width, height)
    });
    let whole = if cfg!(any(windows, feature = "windows-design")) {
      [(345., 618.), (534., 600.), (498., 600.)]
    } else {
      [(406., 721.), (616., 672.), (574., 679.)]
    };
    assert_eq!(drawn, whole);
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
    Styled, TestAppContext, VisualTestContext, base, div, point,
  };

  use super::*;
  use crate::i18n::{Locale, with_locale};
  use crate::store::headless::{english, start};
  use crate::store::{MainRoute, StoreEvent};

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
    let surfaces = [Surface::Main, Surface::Editor, Surface::Settings];
    let windows = surfaces.map(|surface| open(surface, cx));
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
    for (surface, window) in surfaces.into_iter().zip(windows) {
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
