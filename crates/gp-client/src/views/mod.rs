//! The root view of each window: the frame, whose body background covers the whole surface with
//! square corners as 1.6.1 showed them, around the surface's own view. The main window (A2), the
//! identity editor (A3) and settings (A4) each provide that view from their module's
//! `pub(crate) fn view(&mut Window, &mut App) -> Option<AnyView>`, which A0 leaves as a stub returning
//! `None` and each unit replaces.

pub(crate) mod editor;
mod main;
mod settings;

use std::time::{SystemTime, UNIX_EPOCH};

use gp_client_core::system::APP_VERSION;
use gpui_kit::{
  AnyView, App, AppContext, Context, Entity, IntoElement, ObjectFit, ParentElement, Render, Styled, StyledImage,
  Window, div, img,
};

use crate::theme::{self, gradient};
use crate::windows::Surface;

pub(crate) struct SurfaceView {
  surface: Surface,
  /// The surface's own view; `None` draws the frame alone.
  pub(crate) content: Option<AnyView>,
}

impl SurfaceView {
  /// The root view of `surface`'s window.
  pub(crate) fn build(surface: Surface, window: &mut Window, cx: &mut App) -> Entity<Self> {
    let content = match surface {
      Surface::Main => main::view(window, cx),
      Surface::Editor => editor::view(window, cx),
      Surface::Settings => settings::view(window, cx),
    };
    cx.new(|_| Self { surface, content })
  }
}

impl Render for SurfaceView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let size = self.surface.size();
    let scale = window.scale_factor();
    let device = |logical: gpui_kit::Pixels| (f32::from(logical) * scale).round() as u32;
    let background = gradient::body_background(device(size.width), device(size.height), window, cx);
    theme::text_root(div())
      .relative()
      .flex()
      .flex_col()
      .size_full()
      .child(
        img(background)
          .absolute()
          .top_0()
          .left_0()
          .size_full()
          .object_fit(ObjectFit::Fill),
      )
      .children(self.content.clone())
  }
}

/// What the capture runner pins, so a frame does not depend on when or by which build it is drawn.
#[cfg(feature = "capture")]
pub(crate) mod pinned {
  use std::cell::Cell;
  use std::sync::OnceLock;

  use gpui_kit::{Pixels, Size};

  thread_local! {
    /// What every screen has room for.
    pub(crate) static SCREEN: Cell<Option<Size<Pixels>>> = const { Cell::new(None) };
  }

  /// The wall clock, in Unix ms.
  pub(crate) static NOW_MS: OnceLock<u64> = OnceLock::new();
  pub(crate) static VERSION: OnceLock<&'static str> = OnceLock::new();

  /// Set while the demo draws its pictures, so that no window takes the screen or the keys.
  #[cfg(feature = "demo")]
  pub(crate) static UNSEEN: OnceLock<()> = OnceLock::new();

  #[cfg(feature = "demo")]
  pub(crate) fn unseen(options: gpui_kit::WindowOptions) -> gpui_kit::WindowOptions {
    let seen = UNSEEN.get().is_none();
    gpui_kit::WindowOptions {
      focus: seen,
      show: seen,
      ..options
    }
  }
}

/// The wall clock, in Unix ms.
pub(crate) fn unix_now_ms() -> u64 {
  #[cfg(feature = "capture")]
  if let Some(&now) = pinned::NOW_MS.get() {
    return now;
  }
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub(crate) const RELEASES_URL: &str = "https://github.com/techneut92/gp-client/releases";

/// This app's version as the windows show it: `v2.0.0`.
pub(crate) fn app_version() -> String {
  #[cfg(feature = "capture")]
  if let Some(version) = pinned::VERSION.get() {
    return format!("v{version}");
  }
  format!("v{APP_VERSION}")
}
