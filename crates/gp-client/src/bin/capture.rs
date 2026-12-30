//! Headless captures of the windows for the golden tests (design 7.5). Every case in
//! `tests/golden/cases/*.toml` is drawn by the app's own modules on GPUI's headless platform, with the
//! real text system and the wgpu renderer, into `target/capture/<window>/<case>.png`. The overflow pass
//! then draws every case in each language and records the text and the icons that a clip cuts, those that
//! lie over each other, the texts that are larger than their button or box, and the texts of the app that
//! end in dots since they do not fit. `tests/golden.rs` runs this binary, compares the captures and writes
//! the report.
//!
//! A case file holds `[[case]]` tables:
//!
//! ```toml
//! [[case]]
//! name = "idle"               # unique per window: target/capture/<window>/<name>.png
//! window = "main"             # main, editor, settings or gallery
//! page = "rest"               # gallery only: a `widgets::gallery::GalleryPage` by name; default "rest"
//! conn = "idle"               # a ConnSnapshot of `fixtures::conn`; default "idle"
//! app = "unlocked"            # an AppSnapshot of `fixtures::app`; default "unlocked"
//! ui = "default"              # a UiState of `fixtures::ui`; default "default"
//! locale = "en"               # the capture's language; default "en", shown as "System default"
//! stage = ["open:identity"]   # what a user does after the first frame, in order; default none
//! phase_ms = 650              # simulated time before the capture, for animations; default 0
//! size = 125                  # the size of the interface that the user chose, in percent; default 100
//! screen = [1366, 720]        # what the screen has room for; default [1920, 1080]
//! scrolls = ["editor-content"] # the `ScrollArea`s that may cut text at their top and bottom; default none
//! pending_review = "why"      # the capture waits for the owner's review, with or without a golden
//!
//! [case.thresholds]           # overrides `GOLDEN_LIMITS` of golden.rs; a value left out keeps its default
//! channel = 16                # a pixel fails when a channel differs by more than this (of 255)
//! pixels_percent = 0.5        # the case fails above this share of failing pixels
//! mean = 2.0                  # or above this mean difference (of 255)
//! reason = "why"
//!
//! [[case.mask]]               # left out of the compare
//! rect = [x, y, width, height]
//! reason = "why"
//! ```
//!
//! With `--sizes N` nothing is captured: the overflow pass draws each case that names no size of its own in every
//! other size of the interface, on a screen with room for it. It takes N languages for each size, in turns.
//!
//! The golden of a case is `tests/golden/v2/<file>/<name>.png`, a copy of its capture at scale 1.
//! `--scale 2` draws the captures larger, to look at them or for the screenshots in `docs/`.
//!
//! Rectangles are logical pixels from the window's top left, as drawn. A fixture that does not exist yet
//! is added to `common/fixtures.rs`, next to the others.
//!
//! A stage step is `click:<mark>` (a left click on the centre of the element marked so with
//! `widgets::Mark`, such as `button-unlock` or `link-forgot`), `open:<dropdown id>` (a click on that
//! dropdown's trigger), `scroll:<mark>` (the wheel over the element marked so, down to its end),
//! `type:<text>` (typed into the focused field), `key:<keys>` (keystrokes as GPUI parses them, such as
//! `enter` or `shift-tab`, separated by spaces) or `wait:<ms>` (simulated time: a menu closes when its
//! trigger moves, so a card has to be in its place first). The window is drawn before every step, and the
//! pointer leaves the window after the last. No core serves the capture, so a step that calls core fails; a
//! state that needs core's answer is a `ui` fixture.
//!
//! The `en` cases show the language picker on "System default", so the system language must be English:
//! `tests/golden.rs` runs the binary with `LANGUAGE=en`. The gallery window is the widget gallery at
//! `widgets::gallery::SIZE`, written to `target/capture/widgets/<name>.png`. It reads no store: `conn`,
//! `app` and `ui` do not apply to it, `locale` does.

#![allow(
  dead_code,
  unfulfilled_lint_expectations,
  reason = "the capture compiles the whole app and uses a part of it; the app binary checks the rest"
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

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use futures::FutureExt as _;
use gp_client_core::config::InterfaceSize;
use gpui_kit::{
  AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
  MouseUpEvent, Pixels, PlatformHeadlessRenderer, PlatformInput, PlatformTextSystem, Render, ScrollDelta, ScrollEvent,
  Size, Styled as _, size,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::theme::{exact, px};
use crate::widgets::gallery::{self, Gallery, GalleryPage};
use crate::windows::Surface;

const LOCALE: &str = "en";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Window {
  Main,
  Editor,
  Settings,
  Gallery,
}

impl Window {
  fn surface(self) -> Option<Surface> {
    match self {
      Window::Main => Some(Surface::Main),
      Window::Editor => Some(Surface::Editor),
      Window::Settings => Some(Surface::Settings),
      Window::Gallery => None,
    }
  }

  fn dir(self) -> &'static str {
    match self {
      Window::Main => "main",
      Window::Editor => "editor",
      Window::Settings => "settings",
      Window::Gallery => "widgets",
    }
  }
}

fn default_conn() -> String {
  "idle".into()
}

fn default_app() -> String {
  "unlocked".into()
}

fn default_ui() -> String {
  "default".into()
}

fn default_locale() -> String {
  LOCALE.into()
}

fn default_size() -> u16 {
  InterfaceSize::USUAL.percent()
}

fn default_screen() -> [f32; 2] {
  [1920.0, 1080.0]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Thresholds {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  channel: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pixels_percent: Option<f64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  mean: Option<f64>,
  reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mask {
  rect: [f32; 4],
  reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
  name: String,
  window: Window,
  #[serde(default = "default_conn")]
  conn: String,
  #[serde(default = "default_app")]
  app: String,
  #[serde(default = "default_ui")]
  ui: String,
  #[serde(default = "default_locale")]
  locale: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  page: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  stage: Vec<String>,
  #[serde(default)]
  phase_ms: u64,
  #[serde(default = "default_size")]
  size: u16,
  #[serde(default = "default_screen")]
  screen: [f32; 2],
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pending_review: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  thresholds: Option<Thresholds>,
  #[serde(default)]
  mask: Vec<Mask>,
  #[serde(default)]
  scrolls: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseFile {
  #[serde(default)]
  case: Vec<Case>,
}

/// One case file's cases, named by the file's stem (`main`, `editor`, ...).
struct Loaded {
  file: String,
  case: Case,
}

/// One step of a case's `stage`.
enum Step<'a> {
  Click(String),
  Scroll(String),
  Type(&'a str),
  Keys(Vec<gpui_kit::Keystroke>),
  Wait(Duration),
}

impl<'a> Step<'a> {
  fn parse(step: &'a str) -> Result<Self> {
    let (verb, arg) = step
      .split_once(':')
      .with_context(|| format!("the stage step {step:?} is not verb:argument"))?;
    ensure!(!arg.is_empty(), "the stage step {step:?} has no argument");
    Ok(match verb {
      "click" => Step::Click(arg.to_owned()),
      "open" => Step::Click(format!("dropdown-{arg}")),
      "scroll" => Step::Scroll(arg.to_owned()),
      "type" => Step::Type(arg),
      "key" => Step::Keys(
        arg
          .split(' ')
          .map(|key| {
            gpui_kit::Keystroke::parse_with_os(key, gpui_kit::OperatingSystem::Linux)
              .ok()
              .with_context(|| format!("{step:?}: no key {key:?}"))
          })
          .collect::<Result<_>>()?,
      ),
      "wait" => Step::Wait(Duration::from_millis(
        arg
          .parse()
          .with_context(|| format!("{step:?} is not in milliseconds"))?,
      )),
      _ => bail!("the stage step {step:?} is not click, open, scroll, type, key or wait"),
    })
  }
}

impl Case {
  fn interface_size(&self) -> Result<InterfaceSize> {
    let step = InterfaceSize::STEPS
      .into_iter()
      .find(|step| step.percent() == self.size);
    step.with_context(|| format!("{}: no size {} of the interface", self.name, self.size))
  }

  fn screen(&self) -> Size<Pixels> {
    let [width, height] = self.screen;
    size(exact(width), exact(height))
  }

  /// The size of the window that shows it, once it is open.
  fn window_size(&self) -> Size<Pixels> {
    match self.window.surface() {
      Some(surface) => surface.size_in(Some(self.screen())),
      None => size(px(gallery::SIZE.width), px(gallery::SIZE.height)),
    }
  }

  fn page(&self) -> Result<GalleryPage> {
    match &self.page {
      None => Ok(GalleryPage::Rest),
      Some(name) => GalleryPage::from_name(name).with_context(|| format!("{}: no gallery page {name:?}", self.name)),
    }
  }
}

fn check(case: &Case) -> Result<()> {
  ensure!(!case.name.is_empty(), "a case has no name");
  ensure!(
    case
      .name
      .chars()
      .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
    "{}: a name is lowercase ASCII, digits and '-'",
    case.name
  );
  ensure!(
    i18n::Locale::from_code(&case.locale).is_some(),
    "{}: no catalog for the locale {:?}",
    case.name,
    case.locale
  );
  ensure!(
    case.pending_review.as_ref().is_none_or(|why| !why.trim().is_empty()),
    "{}: pending_review needs a reason",
    case.name
  );
  ensure!(
    case.page.is_none() || case.window == Window::Gallery,
    "{}: only a gallery case names a page",
    case.name
  );
  case.page()?;
  case.interface_size()?;
  for step in &case.stage {
    Step::parse(step).with_context(|| case.name.clone())?;
  }
  if let Some(t) = &case.thresholds {
    ensure!(
      !t.reason.trim().is_empty(),
      "{}: the thresholds need a reason",
      case.name
    );
  }
  for mask in &case.mask {
    ensure!(
      !mask.reason.trim().is_empty(),
      "{}: every mask needs a reason",
      case.name
    );
  }
  Ok(())
}

fn load(dir: &Path) -> Result<Vec<Loaded>> {
  let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
    .with_context(|| format!("reading {}", dir.display()))?
    .map(|entry| entry.map(|e| e.path()))
    .collect::<std::io::Result<_>>()?;
  files.retain(|p| p.extension().is_some_and(|e| e == "toml"));
  files.sort();
  let mut cases = Vec::new();
  let mut seen = HashSet::new();
  for path in files {
    let file = path
      .file_stem()
      .and_then(|s| s.to_str())
      .context("a case file name is UTF-8")?
      .to_owned();
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let parsed: CaseFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    for case in parsed.case {
      check(&case).with_context(|| path.display().to_string())?;
      ensure!(
        seen.insert((case.window, case.name.clone())),
        "{}: the case {} is named twice for the {} window",
        path.display(),
        case.name,
        case.window.dir()
      );
      cases.push(Loaded {
        file: file.clone(),
        case,
      });
    }
  }
  Ok(cases)
}

/// What the overflow pass found, as `golden.rs` reads it.
mod overflow {
  use std::borrow::Cow;
  use std::cell::RefCell;
  use std::collections::{BTreeMap, HashMap};
  use std::rc::Rc;
  use std::sync::{Arc, Mutex, PoisonError};

  use anyhow::Result;
  use gpui_kit::{
    AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, DrawOrder, Font, FontId, FontMetrics, FontRun, GlyphId,
    Hsla, LineLayout, MissingGlyphSink, Pixels, PlatformAtlas, PlatformHeadlessRenderer, PlatformTextSystem,
    RenderGlyphParams, SUBPIXEL_VARIANTS_X, ScaledPixels, Scene, Size, TextRenderingMode, TileId, point, size,
  };
  use image::RgbaImage;
  use serde::Serialize;

  use super::theme;

  /// How far a glyph's raster box reaches: far enough that every glyph GPUI paints reaches its content
  /// mask, so a glyph a mask hides stays in the scene instead of being dropped.
  const REACH: i32 = 1 << 16;
  /// A glyph may cross its mask by this much (device pixels) before it counts as cut: raster boxes are
  /// whole pixels and layout rounds.
  const TOLERANCE: f32 = 1.0;
  /// The letters of one line may touch by this much (device pixels) in the usual size, as kerned ones do.
  const TOUCH: f32 = 2.0;

  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
  #[serde(rename_all = "lowercase")]
  pub(crate) enum Side {
    Left,
    Top,
    Right,
    Bottom,
  }

  /// A text that is not whole, without a mask that cuts it, in logical pixels.
  #[derive(Debug, Clone, Serialize)]
  pub(crate) struct Fault {
    pub locale: String,
    pub what: String,
    pub rect: [f32; 4],
  }

  #[derive(Debug, Default)]
  pub(crate) struct Found {
    pub clips: Vec<Clip>,
    pub faults: Vec<Fault>,
  }

  /// A run of glyphs on one baseline, or an icon, that one mask cuts or hides, in logical pixels.
  #[derive(Debug, Clone, Serialize)]
  pub(crate) struct Clip {
    pub locale: String,
    pub text: String,
    pub rect: [f32; 4],
    pub mask: [f32; 4],
    pub sides: Vec<Side>,
  }

  /// The real text system, with each glyph's raster box widened to [`REACH`] and its font's bounding box
  /// widened alike, so GPUI culls no glyph by its mask. Layout is untouched: shaping, advances and
  /// metrics other than the bounding box come from the real system.
  pub(crate) struct Text {
    inner: Arc<dyn PlatformTextSystem>,
    ink: Mutex<HashMap<RenderGlyphParams, Bounds<DevicePixels>>>,
    chars: Mutex<HashMap<(FontId, GlyphId), char>>,
  }

  impl Text {
    pub(crate) fn new(inner: Arc<dyn PlatformTextSystem>) -> Self {
      Self {
        inner,
        ink: Mutex::default(),
        chars: Mutex::default(),
      }
    }
  }

  impl PlatformTextSystem for Text {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
      self.inner.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
      self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
      self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
      self.inner.font_id(descriptor)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
      self.inner.prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
      let mut metrics = self.inner.font_metrics(font_id);
      let reach = metrics.units_per_em as f32 * REACH as f32;
      metrics.bounding_box = Bounds {
        origin: point(-reach, -reach),
        size: size(2.0 * reach, 2.0 * reach),
      };
      metrics
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
      self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
      self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
      self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
      let mut known = self.ink.lock().unwrap_or_else(PoisonError::into_inner);
      if !known.contains_key(params) {
        known.insert(params.clone(), self.inner.glyph_raster_bounds(params)?);
      }
      Ok(Bounds {
        origin: point(DevicePixels(-REACH), DevicePixels(-REACH)),
        size: size(DevicePixels(2 * REACH), DevicePixels(2 * REACH)),
      })
    }

    fn rasterize_glyph(
      &self,
      _params: &RenderGlyphParams,
      raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
      Ok((raster_bounds.size, Vec::new()))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
      let layout = self.inner.layout_line(text, font_size, runs);
      let mut chars = self.chars.lock().unwrap_or_else(PoisonError::into_inner);
      for run in &layout.runs {
        for glyph in &run.glyphs {
          if let Some(ch) = text.get(glyph.index..).and_then(|rest| rest.chars().next()) {
            chars.entry((run.font_id, glyph.id)).or_insert(ch);
          }
        }
      }
      layout
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
      self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
      self.inner.glyph_dilation_for_color(color)
    }
  }

  /// Tiles without pixels: only their size and key matter here.
  #[derive(Default)]
  pub(crate) struct Atlas(Mutex<Tiles>);

  #[derive(Default)]
  struct Tiles {
    by_key: HashMap<AtlasKey, AtlasTile>,
    keys: HashMap<u32, AtlasKey>,
    next: u32,
  }

  impl PlatformAtlas for Atlas {
    fn get_or_insert_with<'a>(
      &self,
      key: AtlasKey,
      build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(tile) = tiles.by_key.get(&key) {
        return Ok(Some(*tile));
      }
      let size = match &key {
        AtlasKey::Svg(icon) => icon.size,
        _ => match build()? {
          Some((size, _)) => size,
          None => return Ok(None),
        },
      };
      tiles.next += 1;
      let tile = AtlasTile {
        texture_id: AtlasTextureId {
          index: 0,
          kind: key.texture_kind(),
        },
        tile_id: TileId(tiles.next),
        padding: 0,
        bounds: Bounds {
          origin: point(DevicePixels(0), DevicePixels(0)),
          size,
        },
      };
      let id = tiles.next;
      tiles.keys.insert(id, key.clone());
      tiles.by_key.insert(key, tile);
      Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(tile) = tiles.by_key.remove(key) {
        tiles.keys.remove(&tile.tile_id.0);
      }
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      let Tiles { by_key, keys, .. } = &mut *tiles;
      by_key.retain(|key, tile| {
        let gone = predicate(key);
        if gone {
          keys.remove(&tile.tile_id.0);
        }
        !gone
      });
    }

    fn texture_bytes(&self, _: AtlasTextureId) -> usize {
      0
    }
  }

  /// Draws nothing: on a capture it records what is wrong with the texts of the scene instead.
  pub(crate) struct Renderer {
    pub atlas: Arc<Atlas>,
    pub text: Arc<Text>,
    pub found: Rc<RefCell<Found>>,
    pub locale: String,
    /// The texts of the app in this language.
    pub texts: Vec<String>,
  }

  /// A glyph or an icon of the scene, in device pixels.
  struct Sprite {
    order: DrawOrder,
    key: AtlasKey,
    bounds: Bounds<f32>,
    mask: Bounds<f32>,
  }

  /// One painted glyph: its extent on its line, in device pixels, its ink and the mask sides it crosses.
  struct Placed {
    order: DrawOrder,
    left: f32,
    right: f32,
    ink: Option<Bounds<f32>>,
    sides: Vec<Side>,
    ch: char,
  }

  /// The glyphs of one line inside one mask.
  struct Run {
    mask: [f32; 4],
    baseline: f32,
    height: f32,
    scale: f32,
    glyphs: Vec<Placed>,
  }

  impl Run {
    fn text(&self) -> String {
      let text: String = self.glyphs.iter().map(|glyph| glyph.ch).collect();
      text.trim().to_owned()
    }
  }

  /// What shows of a glyph or an icon: `line` counts the lines and the icons.
  struct Ink {
    order: DrawOrder,
    line: usize,
    bounds: Bounds<f32>,
  }

  fn plain(b: Bounds<ScaledPixels>) -> Bounds<f32> {
    Bounds {
      origin: point(b.origin.x.0, b.origin.y.0),
      size: size(b.size.width.0, b.size.height.0),
    }
  }

  /// The sides of `mask` that `ink` crosses.
  fn crossed(ink: Bounds<f32>, mask: Bounds<f32>) -> Vec<Side> {
    let mut sides = Vec::new();
    if ink.left() < mask.left() - TOLERANCE {
      sides.push(Side::Left);
    }
    if ink.top() < mask.top() - TOLERANCE {
      sides.push(Side::Top);
    }
    if ink.right() > mask.right() + TOLERANCE {
      sides.push(Side::Right);
    }
    if ink.bottom() > mask.bottom() + TOLERANCE {
      sides.push(Side::Bottom);
    }
    sides
  }

  /// A box of the scene, in device pixels, with the part of it that shows.
  struct Area {
    order: DrawOrder,
    bounds: Bounds<f32>,
    shown: Bounds<f32>,
    opaque: bool,
    /// Without a background it is a border, which is drawn after the content of its box.
    border: bool,
    rounded: bool,
  }

  /// The boxes of the scene, which holds a box in strips with a mask each.
  fn areas(scene: &Scene) -> Vec<Area> {
    let mut areas: Vec<Area> = Vec::new();
    for quad in &scene.quads {
      let area = Area {
        order: quad.order,
        bounds: plain(quad.bounds),
        shown: plain(quad.bounds.intersect(&quad.content_mask.bounds)),
        opaque: match quad.background.as_solid() {
          Some(color) => color.a > 0.9,
          None => !quad.background.is_transparent(),
        },
        border: quad.background.is_transparent(),
        rounded: quad.corner_radii.top_left.0 > 0.0,
      };
      let same = |known: &&mut Area| (known.bounds, known.border) == (area.bounds, area.border);
      match areas.iter_mut().find(same) {
        Some(known) => {
          known.shown = known.shown.union(&area.shown);
          known.opaque |= area.opaque;
          known.rounded |= area.rounded;
        }
        None => areas.push(area),
      }
    }
    areas
  }

  /// Whether something opaque hides all of `ink` that was drawn up to `from`, below what `to` draws.
  fn covered(areas: &[Area], ink: Bounds<f32>, from: DrawOrder, to: DrawOrder) -> bool {
    areas
      .iter()
      .any(|area| area.opaque && from < area.order && area.order <= to && crossed(ink, area.shown).is_empty())
  }

  impl Renderer {
    fn sprites(&self, scene: &Scene) -> Vec<Sprite> {
      let tiles = self.atlas.0.lock().unwrap_or_else(PoisonError::into_inner);
      let monochrome = scene
        .monochrome_sprites
        .iter()
        .map(|s| (s.order, s.tile.tile_id, s.bounds, s.content_mask.bounds));
      let subpixel = scene
        .subpixel_sprites
        .iter()
        .map(|s| (s.order, s.tile.tile_id, s.bounds, s.content_mask.bounds));
      monochrome
        .chain(subpixel)
        .filter_map(|(order, tile, bounds, mask)| {
          Some(Sprite {
            order,
            key: tiles.keys.get(&tile.0)?.clone(),
            bounds: plain(bounds),
            mask: plain(mask),
          })
        })
        .collect()
    }

    /// Where the glyph of `params` sits and which sides of the mask its ink or its advance crosses.
    fn place(&self, params: &RenderGlyphParams, sprite: &Sprite) -> Option<Placed> {
      let ink = *self
        .text
        .ink
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(params)?;
      let metrics = self.text.inner.font_metrics(params.font_id);
      let scale = f32::from(params.font_size) * params.scale_factor / metrics.units_per_em as f32;
      let advance = self.text.inner.advance(params.font_id, params.glyph_id).ok()?.width * scale;
      let origin = sprite.bounds.origin.map(|side| side + REACH as f32);
      let x = origin.x + f32::from(params.subpixel_variant.x) / f32::from(SUBPIXEL_VARIANTS_X);
      let (mut left, mut right) = (x, x + advance);
      let ink = (ink.size.width.0 > 0 && ink.size.height.0 > 0).then(|| Bounds {
        origin: origin + ink.origin.map(|side| side.0 as f32),
        size: ink.size.map(|side| side.0 as f32),
      });
      // A space has no ink, so it cannot be cut at its top or bottom.
      let mut reach = Bounds {
        origin: point(left, sprite.mask.top()),
        size: size(advance, 0.0),
      };
      if let Some(ink) = ink {
        left = left.min(ink.left());
        right = right.max(ink.right());
        reach = Bounds {
          origin: point(left, ink.top()),
          size: size(right - left, ink.size.height),
        };
      }
      let sides = crossed(reach, sprite.mask);
      let ch = self
        .text
        .chars
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(params.font_id, params.glyph_id))
        .copied()
        .unwrap_or('?');
      Some(Placed {
        order: sprite.order,
        left,
        right,
        ink,
        sides,
        ch,
      })
    }

    fn find(&self, scene: &Scene) -> Found {
      let mut runs: BTreeMap<([i32; 4], i32), Run> = BTreeMap::new();
      let mut icons = Vec::new();
      let mut scale = 1.0;
      for sprite in self.sprites(scene) {
        let params = match &sprite.key {
          AtlasKey::Glyph(params) => params,
          AtlasKey::Svg(icon) => {
            let name = icon.path.to_string();
            // The rings of the state are art, which its circle cuts.
            if name.starts_with("gp/icon/") {
              icons.push((name, sprite));
            }
            continue;
          }
          _ => continue,
        };
        scale = params.scale_factor;
        let Some(placed) = self.place(params, &sprite) else {
          continue;
        };
        let baseline = sprite.bounds.origin.y + REACH as f32;
        let mask = array(sprite.mask);
        let key = (mask.map(quarter), quarter(baseline));
        runs
          .entry(key)
          .or_insert_with(|| Run {
            mask,
            baseline,
            height: f32::from(params.font_size) * params.scale_factor,
            scale: params.scale_factor,
            glyphs: Vec::new(),
          })
          .glyphs
          .push(placed);
      }
      let runs: Vec<Run> = runs.into_values().collect();
      let areas = areas(scene);
      let mut faults = self.overlaps(&areas, &runs, &icons, scale);
      faults.extend(runs.iter().flat_map(|run| self.larger(&areas, run)));
      faults.extend(runs.iter().filter_map(|run| self.elided(run)));
      let mut clips: Vec<Clip> = runs.into_iter().filter_map(|run| self.clip(run)).collect();
      clips.extend(icons.iter().filter_map(|(name, icon)| {
        let sides = crossed(icon.bounds, icon.mask);
        (!sides.is_empty()).then(|| Clip {
          locale: self.locale.clone(),
          text: name.clone(),
          rect: array(icon.bounds).map(|side| logical(side, scale)),
          mask: array(icon.mask).map(|side| logical(side, scale)),
          sides,
        })
      }));
      Found { clips, faults }
    }

    /// The texts that lie over another text or an icon, unless something opaque lies between them, such as
    /// the background of a menu.
    fn overlaps(&self, areas: &[Area], runs: &[Run], icons: &[(String, Sprite)], scale: f32) -> Vec<Fault> {
      let mut inks = Vec::new();
      for (line, run) in runs.iter().enumerate() {
        let mask = bounds(run.mask);
        inks.extend(run.glyphs.iter().filter_map(|glyph| {
          Some(Ink {
            order: glyph.order,
            line,
            bounds: glyph.ink?.intersect(&mask),
          })
        }));
      }
      let glyphs = inks.len();
      let touch = TOUCH * theme::zoom().max(1.0);
      inks.extend(icons.iter().enumerate().map(|(i, (_, icon))| Ink {
        order: icon.order,
        line: runs.len() + i,
        bounds: icon.bounds.intersect(&icon.mask),
      }));
      let name = |line: usize| match runs.get(line) {
        Some(run) => run.text(),
        None => icons[line - runs.len()].0.clone(),
      };
      let mut order: Vec<usize> = (0..inks.len()).collect();
      order.sort_by(|a, b| inks[*a].bounds.top().total_cmp(&inks[*b].bounds.top()));
      let mut found: BTreeMap<(usize, usize), Bounds<f32>> = BTreeMap::new();
      for (at, &a) in order.iter().enumerate() {
        let below = order[at + 1..]
          .iter()
          .take_while(|b| inks[**b].bounds.top() < inks[a].bounds.bottom() - touch);
        for &b in below {
          let (first, second) = if inks[a].order < inks[b].order {
            (&inks[a], &inks[b])
          } else {
            (&inks[b], &inks[a])
          };
          let both = first.bounds.intersect(&second.bounds);
          if a.min(b) >= glyphs || both.size.width <= touch || both.size.height <= touch {
            continue;
          }
          if !covered(areas, both, first.order, second.order) {
            let lines = (first.line, second.line);
            found
              .entry(lines)
              .and_modify(|all| *all = all.union(&both))
              .or_insert(both);
          }
        }
      }
      found
        .into_iter()
        .map(|((under, over), rect)| Fault {
          locale: self.locale.clone(),
          what: if under == over {
            format!("the texts of {:?} lie over each other", name(under))
          } else {
            format!("{:?} lies under {:?}", name(under), name(over))
          },
          rect: array(rect).map(|side| logical(side, scale)),
        })
        .collect()
    }

    /// The texts of the run that cross the edge of the rounded box that they lie on, such as a button.
    fn larger(&self, areas: &[Area], run: &Run) -> Vec<Fault> {
      let mut glyphs: Vec<&Placed> = run.glyphs.iter().collect();
      glyphs.sort_by(|a, b| a.left.total_cmp(&b.left));
      let texts = glyphs.chunk_by(|a, b| b.left - a.right < TOUCH);
      let found = texts.filter_map(|text| {
        let ink = text.iter().filter_map(|glyph| glyph.ink).reduce(|a, b| a.union(&b))?;
        let shown = ink.intersect(&bounds(run.mask));
        let order = text.first()?.order;
        let crosses = areas.iter().any(|area| {
          let both = shown.intersect(&area.shown);
          (area.order <= order || area.border)
            && area.rounded
            && both.size.width > TOUCH
            && both.size.height > TOUCH
            && !crossed(shown, area.bounds).is_empty()
            && !covered(areas, both, area.order.min(order), area.order.max(order))
        });
        crosses.then(|| Fault {
          locale: self.locale.clone(),
          what: format!(
            "{:?} is larger than its box",
            text.iter().map(|glyph| glyph.ch).collect::<String>()
          ),
          rect: array(shown).map(|side| logical(side, run.scale)),
        })
      });
      found.collect()
    }

    /// The run when it ends in a text of the app whose end made way for dots. Names, such as that of a
    /// certificate, may end so.
    fn elided(&self, run: &Run) -> Option<Fault> {
      let text = run.text();
      // The text can stand behind a name, with a dot between the two.
      let last = text.rsplit('\u{b7}').next()?.trim_start();
      if !self.shortened(&text) && !self.shortened(last) {
        return None;
      }
      let (left, right) = (run.glyphs.first()?.left, run.glyphs.last()?.right);
      let rect = [left, run.baseline - run.height, right - left, run.height * 1.25];
      Some(Fault {
        locale: self.locale.clone(),
        what: format!("{text:?} is not whole"),
        rect: rect.map(|side| logical(side, run.scale)),
      })
    }

    /// Whether `text` is the start of a text of the app with dots in place of the rest.
    fn shortened(&self, text: &str) -> bool {
      let Some(start) = text.strip_suffix('\u{2026}').map(str::trim_end) else {
        return false;
      };
      let from = |whole: &String| {
        let behind_head = whole.split_once('{').is_some_and(|(head, _)| {
          head.trim().chars().count() > 2 && start.starts_with(head) && !whole.ends_with('\u{2026}')
        });
        // What stands around the placeholders.
        behind_head || whole.split(['{', '}']).step_by(2).any(|part| part.contains(start))
      };
      let ends_so = |whole: &String| whole.ends_with(text);
      !start.is_empty() && self.texts.iter().any(from) && !self.texts.iter().any(ends_so)
    }

    /// The run as a [`Clip`] in logical pixels when a mask cuts any of its glyphs.
    fn clip(&self, mut run: Run) -> Option<Clip> {
      let cut: Vec<&Placed> = run.glyphs.iter().filter(|g| !g.sides.is_empty()).collect();
      let left = cut.iter().map(|g| g.left).reduce(f32::min)?;
      let right = cut.iter().map(|g| g.right).reduce(f32::max)?;
      let mut sides: Vec<Side> = cut.iter().flat_map(|g| g.sides.iter().copied()).collect();
      sides.sort();
      sides.dedup();
      run.glyphs.sort_by(|a, b| a.left.total_cmp(&b.left));
      let logical = |side: f32| logical(side, run.scale);
      let top = run.baseline - run.height;
      Some(Clip {
        locale: self.locale.clone(),
        text: run.text(),
        rect: [left, top, right - left, run.height * 1.25].map(logical),
        mask: run.mask.map(logical),
        sides,
      })
    }
  }

  fn quarter(v: f32) -> i32 {
    (v * 4.0).round() as i32
  }

  fn logical(side: f32, scale: f32) -> f32 {
    (side / scale * 4.0).round() / 4.0
  }

  fn array(b: Bounds<f32>) -> [f32; 4] {
    [b.origin.x, b.origin.y, b.size.width, b.size.height]
  }

  fn bounds([x, y, width, height]: [f32; 4]) -> Bounds<f32> {
    Bounds {
      origin: point(x, y),
      size: size(width, height),
    }
  }

  impl PlatformHeadlessRenderer for Renderer {
    fn render_scene_to_image(&mut self, scene: &Scene, _size: Size<DevicePixels>) -> Result<RgbaImage> {
      *self.found.borrow_mut() = self.find(scene);
      Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _scene: &Scene, _size: Size<DevicePixels>) -> Result<()> {
      Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
      self.atlas.clone()
    }
  }
}

use overflow::{Clip, Fault, Found};

/// Keeps core's side of the store's channels open while a case is drawn.
struct Feeds {
  _conn: watch::Sender<gp_client_core::session::snapshot::ConnSnapshot>,
  _app: watch::Sender<gp_client_core::session::snapshot::AppSnapshot>,
  _events: broadcast::Sender<gp_client_core::session::snapshot::CoreEvent>,
}

/// Sets up the app as `app::run` does, with the case's snapshots in the store and no core, and opens
/// the case's window at `scale`.
fn open(
  cx: &mut HeadlessAppContext,
  case: &Case,
  locale: &str,
  scale: f32,
) -> Result<(AnyWindowHandle, Option<Feeds>)> {
  cx.update(app::setup);
  views::pinned::SCREEN.set(Some(case.screen()));
  theme::set_interface_size(case.interface_size()?);
  let Some(surface) = case.window.surface() else {
    return open_gallery(cx, case, locale, scale).map(|window| (window, None));
  };
  let conn = fixtures::conn(&case.conn)?;
  let mut app = fixtures::app(&case.app)?;
  if locale == LOCALE {
    ensure!(
      i18n::system_locale() == i18n::Locale::En,
      "the {LOCALE} captures show the system language, which is not English: run with LANGUAGE={LOCALE}"
    );
  } else {
    app.config.locale = Some(locale.to_owned());
  }
  app.config.interface_size = case.interface_size()?;
  let ui = fixtures::ui(&case.ui)?;
  let (conn_tx, conn_rx) = watch::channel(conn);
  let (app_tx, app_rx) = watch::channel(app);
  let (events_tx, events_rx) = broadcast::channel(16);
  let store = cx.update(|cx| store::start(conn_rx, app_rx, events_rx, None, cx));
  store.update(cx, |store, cx| {
    store.ui = ui;
    cx.notify();
  });
  cx.update(|cx| windows::show(surface, cx));
  cx.run_until_parked();
  let window = cx
    .update(|cx| cx.windows())
    .into_iter()
    .next()
    .context("the window did not open")?;
  cx.simulate_window_scale_factor_change(window, scale);
  settle(cx, case, window)?;
  Ok((
    window,
    Some(Feeds {
      _conn: conn_tx,
      _app: app_tx,
      _events: events_tx,
    }),
  ))
}

/// Opens the widget gallery at rest, then stages the case's page on a fresh gallery at `scale`, so a
/// menu the page opens is placed on the frame the capture draws. The fresh gallery gets the `Root`
/// that `gpui_kit::open_window` puts around every view, which also moves the focus on Tab.
fn open_gallery(cx: &mut HeadlessAppContext, case: &Case, locale: &str, scale: f32) -> Result<AnyWindowHandle> {
  let page = case.page()?;
  i18n::apply(Some(locale));
  let opening = cx.update(|cx| Gallery::open(cx, GalleryPage::Rest));
  cx.run_until_parked();
  let (window, _) = opening.now_or_never().context("the gallery window did not open")??;
  cx.simulate_window_scale_factor_change(window, scale);
  cx.run_until_parked();
  cx.update_window(window, |_, window, cx| {
    let gallery = cx.new(|cx| Gallery::new(page, window, cx));
    window.replace_root(cx, |window, cx| gpui_kit::base::Root::new(gallery, window, cx));
  })?;
  settle(cx, case, window)?;
  Ok(window)
}

/// Plays the case's stage on what the first frame drew: every step draws the window first, so a click
/// finds the elements the step before left on screen.
fn stage(cx: &mut HeadlessAppContext, case: &Case, window: AnyWindowHandle) -> Result<()> {
  let mouse = |position: gpui_kit::Point<Pixels>, input: u8| match input {
    0 => PlatformInput::MouseMove(MouseMoveEvent {
      position,
      pressed_button: None,
      modifiers: Modifiers::none(),
    }),
    1 => PlatformInput::MouseDown(MouseDownEvent {
      button: MouseButton::Left,
      position,
      modifiers: Modifiers::none(),
      click_count: 1,
      first_mouse: false,
    }),
    _ => PlatformInput::MouseUp(MouseUpEvent {
      button: MouseButton::Left,
      position,
      modifiers: Modifiers::none(),
      click_count: 1,
    }),
  };
  let center = |step: &str, mark: &str| -> Result<gpui_kit::Point<Pixels>> {
    let bounds = widgets::marks::MARKS
      .with_borrow(|marks| marks.get(mark).copied())
      .with_context(|| format!("{}: {step:?} finds nothing marked {mark:?}", case.name))?;
    Ok(bounds.center())
  };
  for step in &case.stage {
    let parsed = Step::parse(step)?;
    cx.run_until_parked();
    if let Step::Wait(time) = parsed {
      cx.advance_clock(time);
      continue;
    }
    cx.update_window(window, |_, window, cx| -> Result<()> {
      widgets::marks::MARKS.with_borrow_mut(HashMap::clear);
      window.draw(cx).clear(cx);
      match parsed {
        Step::Click(mark) => {
          let at = center(step, &mark)?;
          for input in 0..3 {
            window.dispatch_event(mouse(at, input), cx);
          }
        }
        Step::Scroll(mark) => {
          let at = center(step, &mark)?;
          window.dispatch_event(mouse(at, 0), cx);
          let wheel = PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(gpui_kit::point(exact(0.), exact(-100_000.))),
            ..ScrollEvent::default()
          });
          window.dispatch_event(wheel, cx);
        }
        Step::Type(text) => {
          for c in text.chars() {
            let key = if c == ' ' { "space".to_owned() } else { c.to_string() };
            let keystroke = gpui_kit::Keystroke::parse_with_os(&key, gpui_kit::OperatingSystem::Linux)
              .ok()
              .with_context(|| format!("{step:?}: no key {key:?}"))?;
            window.dispatch_keystroke(keystroke, cx);
          }
        }
        Step::Keys(keys) => {
          for keystroke in keys {
            window.dispatch_keystroke(keystroke, cx);
          }
        }
        Step::Wait(_) => {}
      }
      Ok(())
    })??;
  }
  if !case.stage.is_empty() {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
      window.dispatch_event(mouse(gpui_kit::point(exact(-1.), exact(-1.)), 0), cx);
    })?;
  }
  Ok(())
}

/// Plays the case's stage, runs its phase and draws the window once more for the capture.
fn settle(cx: &mut HeadlessAppContext, case: &Case, window: AnyWindowHandle) -> Result<()> {
  stage(cx, case, window)?;
  cx.run_until_parked();
  if case.phase_ms > 0 {
    cx.advance_clock(Duration::from_millis(case.phase_ms));
    cx.run_until_parked();
  }
  cx.update_window(window, |_, window, _| window.refresh())?;
  cx.run_until_parked();
  Ok(())
}

fn renderer() -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> {
  match gpui_kit::platform::current_headless_renderer() {
    Ok(Some(renderer)) => Ok(Some(renderer)),
    Ok(None) => bail!("no headless renderer on this platform"),
    Err(e) => Err(e.context("no wgpu adapter: a Vulkan or GL driver is needed, such as Mesa lavapipe")),
  }
}

fn capture(text: &Arc<dyn PlatformTextSystem>, case: &Case, scale: f32, png: &Path) -> Result<()> {
  let mut cx = HeadlessAppContext::with_platform(text.clone(), Arc::new(app::Assets), renderer);
  let (window, _feeds) = open(&mut cx, case, &case.locale, scale)?;
  let image = cx.capture_screenshot(window)?;
  let want = case.window_size();
  let want = [want.width, want.height].map(|side| (f32::from(side) * scale).round() as u32);
  ensure!(
    <[u32; 2]>::from(image.dimensions()) == want,
    "the capture is {:?}, the window {want:?}",
    image.dimensions()
  );
  if let Some(dir) = png.parent() {
    std::fs::create_dir_all(dir)?;
  }
  // The window is opaque, and the goldens are copies that stay in git.
  let image = image::DynamicImage::from(image).into_rgb8();
  image.save(png).with_context(|| format!("writing {}", png.display()))
}

fn catalog(locale: &str) -> Result<Vec<String>> {
  let path = format!("{}/../../i18n/messages/{locale}.json", env!("CARGO_MANIFEST_DIR"));
  let text = std::fs::read_to_string(&path).with_context(|| format!("reading {path}"))?;
  let texts: HashMap<String, String> = serde_json::from_str(&text).with_context(|| format!("parsing {path}"))?;
  Ok(texts.into_values().collect())
}

fn probe_with(
  text: &Arc<overflow::Text>,
  locale: &str,
  draw: impl FnOnce(&mut HeadlessAppContext) -> Result<AnyWindowHandle>,
) -> Result<Found> {
  let found = Rc::new(RefCell::new(Found::default()));
  let texts = catalog(locale)?;
  let factory = {
    let (text, found, locale, texts) = (text.clone(), found.clone(), locale.to_owned(), texts);
    move || -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> {
      Ok(Some(Box::new(overflow::Renderer {
        atlas: Arc::default(),
        text: text.clone(),
        found: found.clone(),
        locale: locale.clone(),
        texts: texts.clone(),
      })))
    }
  };
  let mut cx = HeadlessAppContext::with_platform(text.clone(), Arc::new(app::Assets), factory);
  let window = draw(&mut cx)?;
  cx.capture_screenshot(window)?;
  Ok(found.take())
}

/// A [`ScrollArea`](widgets::scroll::ScrollArea) of the case, where it lies in one language.
#[derive(Serialize)]
struct Scroll {
  locale: String,
  rect: [f32; 4],
}

fn probe(text: &Arc<overflow::Text>, case: &Case, locale: &str) -> Result<(Found, Vec<Scroll>)> {
  widgets::marks::MARKS.with_borrow_mut(HashMap::clear);
  let mut feeds = None;
  let found = probe_with(text, locale, |cx| {
    let (window, kept) = open(cx, case, locale, 1.0)?;
    feeds = kept;
    Ok(window)
  })?;
  drop(feeds);
  let scrolls = case.scrolls.iter().map(|name| {
    let bounds = widgets::marks::MARKS.with_borrow(|marks| marks.get(name).copied());
    let bounds = bounds.with_context(|| format!("{}: no scroll area {name:?}", case.name))?;
    let sides = [bounds.left(), bounds.top(), bounds.size.width, bounds.size.height];
    Ok(Scroll {
      locale: locale.to_owned(),
      rect: sides.map(f32::from),
    })
  });
  Ok((found, scrolls.collect::<Result<_>>()?))
}

/// What one case produced, as `golden.rs` reads it from `manifest.json`.
#[derive(Serialize)]
struct Entry<'a> {
  file: &'a str,
  #[serde(flatten)]
  case: &'a Case,
  scrolled: Vec<Scroll>,
  png: String,
  error: Option<String>,
  overflow: Vec<Clip>,
  faults: Vec<Fault>,
}

impl<'a> Entry<'a> {
  /// The overflow pass of `case` in `locales`, up to the first that fails.
  fn probed(file: &'a str, case: &'a Case, locales: &[&str], text: &Arc<overflow::Text>) -> Self {
    let mut entry = Self {
      file,
      case,
      scrolled: Vec::new(),
      png: String::new(),
      error: None,
      overflow: Vec::new(),
      faults: Vec::new(),
    };
    for locale in locales {
      match probe(text, case, locale) {
        Ok((found, scrolls)) => {
          entry.overflow.extend(found.clips);
          entry.faults.extend(found.faults);
          entry.scrolled.extend(scrolls);
        }
        Err(e) => {
          entry.error = Some(format!("{:#}", e.context(format!("the {locale} overflow pass"))));
          break;
        }
      }
    }
    entry
  }
}

#[derive(Serialize)]
struct Manifest<'a> {
  cases: Vec<Entry<'a>>,
}

/// A label wider than its box, a label that fits, a paragraph taller than its box, two texts that lie over
/// each other, two with a background between them, a text of the app that ends in dots, a name that does, a
/// text of the app behind a name that ends in dots after and before its date, a text that is wider than its
/// button, one that is wider than its outlined button and one that fits: the pass must find the first, the
/// third, the fourth, the sixth, the eighth, the ninth, the tenth and the eleventh, and nothing else.
struct Sample;

impl Render for Sample {
  fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{ParentElement as _, div};
    let label = |top: f32, width: f32| {
      div()
        .absolute()
        .left(exact(20.))
        .top(exact(top))
        .w(exact(width))
        .h(exact(24.))
        .overflow_hidden()
        .whitespace_nowrap()
        .child("Verbinding wordt verbroken")
    };
    let behind = format!("A key \u{b7} {}", i18n::manager_expires("2027-06-30"));
    theme::text_root(div())
      // The boxes are made for this size of the text, whatever the design.
      .text_size(exact(theme::tokens::FONT_SIZE_BASE))
      .size_full()
      .relative()
      .child(label(20., 90.))
      .child(label(60., 400.))
      .child(
        div()
          .absolute()
          .left(exact(20.))
          .top(exact(100.))
          .w(exact(120.))
          .h(exact(28.))
          .overflow_hidden()
          .child("Opnij kontrolearje en dan wer ferbine mei de tsjinner"),
      )
      .children(
        [
          (380., 20., 70., i18n::main_manage_identities_title().to_owned()),
          (380., 40., 70., "A long name of someone".to_owned()),
          (20., 140., 130., behind.clone()),
          (20., 160., 80., behind),
        ]
        .map(|(left, top, width, text)| {
          div()
            .absolute()
            .left(exact(left))
            .top(exact(top))
            .w(exact(width))
            .truncate()
            .child(text)
        }),
      )
      .children(
        [
          (100., "Disconnect", true),
          (130., "Reconnect", false),
          (160., "Stop", true),
        ]
        .map(|(top, text, filled)| {
          div()
            .absolute()
            .left(exact(380.))
            .top(exact(top))
            .w(exact(50.))
            .h(exact(24.))
            .flex()
            .justify_center()
            .rounded(exact(6.))
            .map(|button| match filled {
              true => button.bg(theme::tokens::WHITE),
              false => button.border_1().border_color(theme::tokens::WHITE),
            })
            .child(div().flex_none().whitespace_nowrap().child(text))
        }),
      )
      .children([(20., false), (60., true)].map(|(top, covered)| {
        div()
          .absolute()
          .left(exact(300.))
          .top(exact(top + 100.))
          .whitespace_nowrap()
          .child("Portal")
          .child(
            div()
              .absolute()
              .left(exact(10.))
              .top_0()
              .when(covered, |label| label.bg(theme::tokens::WHITE))
              .child("Gateway"),
          )
      }))
  }
}

fn self_test(text: &Arc<overflow::Text>) -> Result<Vec<Clip>> {
  let Found { clips, faults } = probe_with(text, LOCALE, |cx| {
    cx.update(app::setup);
    let window = cx.open_window(size(exact(460.), exact(200.)), |_, cx| cx.new(|_| Sample))?;
    let window: AnyWindowHandle = window.into();
    cx.simulate_window_scale_factor_change(window, 1.0);
    cx.run_until_parked();
    Ok(window)
  })?;
  let at = |top: f32| clips.iter().filter(|c| c.mask[1] == top).collect::<Vec<_>>();
  let narrow = at(20.);
  ensure!(
    narrow.len() == 1 && narrow[0].sides == [overflow::Side::Right],
    "the narrow label: {narrow:?}"
  );
  ensure!(
    narrow[0].text.starts_with("Verbinding") && narrow[0].text != "Verbinding wordt verbroken",
    "the narrow label's clipped text: {:?}",
    narrow[0].text
  );
  ensure!(at(60.).is_empty(), "the wide label: {:?}", at(60.));
  let paragraph = at(100.);
  ensure!(
    paragraph.iter().any(|c| c.sides.contains(&overflow::Side::Bottom)),
    "the paragraph: {paragraph:?}"
  );
  ensure!(
    clips.len() == narrow.len() + paragraph.len(),
    "unexpected clips: {clips:?}"
  );
  let (dots, faults): (Vec<&str>, Vec<&str>) = faults
    .iter()
    .map(|fault| &*fault.what)
    .partition(|what| what.ends_with("is not whole"));
  ensure!(
    faults
      == [
        "the texts of \"PortalGateway\" lie over each other",
        "\"Disconnect\" is larger than its box",
        "\"Reconnect\" is larger than its box",
      ],
    "the faults: {faults:?}"
  );
  let behind: Vec<bool> = dots
    .iter()
    .filter(|what| what.contains("A key"))
    .map(|what| what.contains("20"))
    .collect();
  ensure!(
    dots.len() == 3 && behind.len() == 2 && behind.contains(&true) && behind.contains(&false),
    "the shortened texts: {dots:?}"
  );
  Ok(clips)
}

struct Args {
  cases: PathBuf,
  out: PathBuf,
  only: Vec<String>,
  scale: f32,
  overflow: bool,
  sizes: Option<usize>,
  self_test: bool,
}

fn default_out() -> Result<PathBuf> {
  let exe = std::env::current_exe()?;
  let target = exe
    .parent()
    .and_then(Path::parent)
    .context("the binary sits in target/<profile>")?;
  Ok(target.join("capture"))
}

fn args() -> Result<Args> {
  let mut args = Args {
    cases: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/cases")),
    out: default_out()?,
    only: Vec::new(),
    scale: 1.0,
    overflow: true,
    sizes: None,
    self_test: false,
  };
  let mut it = std::env::args().skip(1);
  while let Some(arg) = it.next() {
    let mut value = || it.next().with_context(|| format!("{arg} needs a value"));
    match arg.as_str() {
      "--cases" => args.cases = value()?.into(),
      "--out" => args.out = value()?.into(),
      "--case" => args.only.push(value()?),
      "--scale" => args.scale = value()?.parse().context("--scale is a number, such as 1.5")?,
      "--no-overflow" => args.overflow = false,
      "--sizes" => args.sizes = Some(value()?.parse().context("--sizes is a number of languages")?),
      "--self-test" => args.self_test = true,
      _ => {
        bail!(
          "usage: capture [--cases DIR] [--out DIR] [--case NAME]... [--scale N] [--no-overflow | --sizes N] | \
           --self-test (unknown {arg})"
        )
      }
    }
  }
  Ok(args)
}

/// The cases to draw in the other sizes of the interface, with the languages for each.
fn sizes(cases: &[Loaded], languages: usize) -> Vec<(Case, Vec<&'static str>)> {
  let locales = i18n::Locale::ALL.map(i18n::Locale::code);
  let mut turns = locales.into_iter().cycle();
  let usual = cases
    .iter()
    .map(|loaded| &loaded.case)
    .filter(|case| case.size == default_size() && case.screen == default_screen());
  let mut drawn = Vec::new();
  for case in usual {
    for step in InterfaceSize::STEPS {
      if step != InterfaceSize::USUAL {
        let case = Case {
          size: step.percent(),
          screen: [10_000.0; 2],
          ..case.clone()
        };
        drawn.push((case, turns.by_ref().take(languages.min(locales.len())).collect()));
      }
    }
  }
  drawn
}

fn run() -> Result<bool> {
  let args = args()?;
  views::pinned::NOW_MS.get_or_init(|| fixtures::NOW * 1000);
  views::pinned::VERSION.get_or_init(|| fixtures::VERSION);
  let text = gpui_kit::platform::current_platform(true).text_system();
  text.add_fonts(theme::fonts::sources())?;
  let probed = Arc::new(overflow::Text::new(text.clone()));
  if args.self_test {
    for clip in self_test(&probed)? {
      println!(
        "capture: found {:?} cut on {:?} by {:?}",
        clip.text, clip.sides, clip.mask
      );
    }
    return Ok(true);
  }
  let cases = load(&args.cases)?;
  std::fs::create_dir_all(&args.out)?;
  let mut entries = Vec::new();
  if let Some(languages) = args.sizes {
    let cases = sizes(&cases, languages);
    for (case, locales) in &cases {
      if args.only.is_empty() || args.only.contains(&case.name) {
        entries.push(Entry::probed("", case, locales, &probed));
      }
    }
    return write(&args.out, entries);
  }
  for Loaded { file, case } in &cases {
    if !args.only.is_empty() && !args.only.contains(&case.name) {
      continue;
    }
    let png = format!("{}/{}.png", case.window.dir(), case.name);
    let captured = capture(&text, case, args.scale, &args.out.join(&png));
    let locales = i18n::Locale::ALL.map(i18n::Locale::code);
    let locales = if args.overflow && captured.is_ok() {
      &locales[..]
    } else {
      &[]
    };
    let mut entry = Entry::probed(file, case, locales, &probed);
    if let Err(e) = captured {
      entry.error = Some(format!("{e:#}"));
    }
    if entry.error.is_none() {
      println!("capture: {png}");
    }
    entry.png = png;
    entries.push(entry);
  }
  write(&args.out, entries)
}

/// Writes the manifest. `false` when a case could not be drawn.
fn write(out: &Path, cases: Vec<Entry<'_>>) -> Result<bool> {
  let failed = cases
    .iter()
    .filter_map(|entry| Some((entry, entry.error.as_ref()?)))
    .inspect(|(entry, e)| {
      eprintln!(
        "capture: {}/{} at {} %: {e}",
        entry.file, entry.case.name, entry.case.size
      );
    })
    .count();
  let manifest = serde_json::to_string_pretty(&Manifest { cases })?;
  std::fs::write(out.join("manifest.json"), manifest)?;
  Ok(failed == 0)
}

fn main() -> ExitCode {
  tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
    .with_writer(std::io::stderr)
    .init();
  match run() {
    Ok(true) => ExitCode::SUCCESS,
    Ok(false) => ExitCode::FAILURE,
    Err(e) => {
      eprintln!("capture: {e:#}");
      ExitCode::from(2)
    }
  }
}
