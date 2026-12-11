//! Golden tests (design 7.5): runs the `capture` binary over every case in `golden/cases/`, compares each
//! capture with its 1.6.1 re-shot reference or its committed 2.0 golden, checks the nl and fy overflow
//! pass, and writes `target/capture/report.html` with reference, capture and difference side by side.
//! A case with neither fails, unless it is marked `pending_review`: then its capture waits in the
//! report for the owner, and the release check fails until no case is pending.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use image::{Rgba, RgbaImage};
use serde::Deserialize;

const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
/// Mesa's software drivers, the first present one picked when the caller chose none: every machine
/// renders alike, and the tests never touch the desktop's GPU. Fedora names the lavapipe ICD with the
/// architecture, Debian and Ubuntu without.
const SOFTWARE_DRIVERS: [(&str, &[&str]); 2] = [
  (
    "VK_DRIVER_FILES",
    &[
      "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
      "/usr/share/vulkan/icd.d/lvp_icd.json",
    ],
  ),
  (
    "__EGL_VENDOR_LIBRARY_FILENAMES",
    &["/usr/share/glvnd/egl_vendor.d/50_mesa.json"],
  ),
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Limits {
  /// A pixel fails when a channel differs by more than this, of 255.
  channel: u8,
  /// A case fails when more than this share of its compared pixels fail.
  pixels_percent: f64,
  /// Or when the mean channel difference exceeds this, of 255.
  mean: f64,
}

/// Against a 1.6.1 reference, which WebKit drew.
const REFERENCE_LIMITS: Limits = Limits {
  channel: 16,
  pixels_percent: 0.5,
  mean: 2.0,
};

/// Against a 2.0 golden. Lavapipe of Mesa 26.2 and 26.3 draws these byte for byte alike, and without
/// SSE4 and AVX is off by at most 2 in at most 10 pixels. The two goldens most alike differ by more than
/// 4 in 0.098 % of their pixels.
const GOLDEN_LIMITS: Limits = Limits {
  channel: 4,
  pixels_percent: 0.005,
  mean: 0.02,
};

#[derive(Debug, Deserialize)]
struct Thresholds {
  channel: Option<u8>,
  pixels_percent: Option<f64>,
  mean: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct Mask {
  rect: Option<[f32; 4]>,
  corners: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct Allow {
  rect: [f32; 4],
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Clip {
  locale: String,
  text: String,
  rect: [f32; 4],
  mask: [f32; 4],
  sides: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Entry {
  file: String,
  name: String,
  window: String,
  reference: Option<String>,
  #[serde(default)]
  pending_review: bool,
  thresholds: Option<Thresholds>,
  mask: Vec<Mask>,
  clip: Vec<Allow>,
  png: String,
  error: Option<String>,
  overflow: Vec<Clip>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
  cases: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Reshoot {
  #[serde(default)]
  case: Vec<ReshootCase>,
}

#[derive(Debug, Deserialize)]
struct ReshootCase {
  name: String,
  window: String,
}

/// The content size of each 1.6.1 window, as the re-shoot captured it; 2.0's editor and settings
/// windows are larger (design 1.8).
fn window_size(window: &str) -> Option<(u32, u32)> {
  match window {
    "main" => Some((460, 822)),
    "editor" => Some((600, 640)),
    "settings" => Some((560, 620)),
    _ => None,
  }
}

fn reshoot_cases() -> Vec<ReshootCase> {
  let path = Path::new(GOLDEN).join("reshoot.toml");
  let text = std::fs::read_to_string(&path).expect("reshoot.toml exists");
  toml::from_str::<Reshoot>(&text).expect("reshoot.toml parses").case
}

/// Pixels left out of the compare.
fn masked(masks: &[Mask], width: u32, height: u32) -> Vec<bool> {
  let mut out = vec![false; (width * height) as usize];
  let mut fill = |x0: f32, y0: f32, w: f32, h: f32| {
    let (x1, y1) = ((x0 + w).ceil().min(width as f32), (y0 + h).ceil().min(height as f32));
    for y in (y0.floor().max(0.0) as u32)..(y1 as u32) {
      for x in (x0.floor().max(0.0) as u32)..(x1 as u32) {
        out[(y * width + x) as usize] = true;
      }
    }
  };
  for mask in masks {
    if let Some([x, y, w, h]) = mask.rect {
      fill(x, y, w, h);
    }
    if let Some(n) = mask.corners {
      let (w, h) = (width as f32, height as f32);
      for (x, y) in [(0.0, 0.0), (w - n, 0.0), (0.0, h - n), (w - n, h - n)] {
        fill(x, y, n, n);
      }
    }
  }
  out
}

#[derive(Debug)]
struct Diff {
  failing: usize,
  compared: usize,
  mean: f64,
  image: RgbaImage,
}

impl Diff {
  fn percent(&self) -> f64 {
    if self.compared == 0 {
      0.0
    } else {
      self.failing as f64 * 100.0 / self.compared as f64
    }
  }

  fn passes(&self, limits: Limits) -> bool {
    self.percent() <= limits.pixels_percent && self.mean <= limits.mean
  }
}

/// The difference per colour channel of each pixel, `None` where a mask covers it. Alpha is ignored
/// because both images are opaque windows.
fn deltas<'a>(
  capture: &'a RgbaImage,
  reference: &'a RgbaImage,
  masks: &[Mask],
) -> impl Iterator<Item = Option<[u8; 3]>> + use<'a> {
  let skip = masked(masks, capture.width(), capture.height());
  capture
    .pixels()
    .zip(reference.pixels())
    .zip(skip)
    .map(|((a, b), skip)| (!skip).then(|| [0, 1, 2].map(|c| a.0[c].abs_diff(b.0[c]))))
}

/// Whether more pixels fail than the limits allow: looks no further than the first one too many, and
/// not at the mean.
fn over_limit(capture: &RgbaImage, reference: &RgbaImage, limits: Limits, masks: &[Mask]) -> bool {
  let pixels = capture.width() * capture.height();
  let allowed = (f64::from(pixels) * limits.pixels_percent / 100.0) as usize;
  deltas(capture, reference, masks)
    .flatten()
    .filter(|deltas| deltas.iter().any(|d| *d > limits.channel))
    .nth(allowed)
    .is_some()
}

fn compare(capture: &RgbaImage, reference: &RgbaImage, limits: Limits, masks: &[Mask]) -> Result<Diff, String> {
  if capture.dimensions() != reference.dimensions() {
    return Err(format!(
      "the capture is {:?} and the reference {:?}",
      capture.dimensions(),
      reference.dimensions()
    ));
  }
  let (width, height) = capture.dimensions();
  let mut image = RgbaImage::new(width, height);
  let (mut failing, mut compared, mut total) = (0usize, 0usize, 0u64);
  for (i, deltas) in deltas(capture, reference, masks).enumerate() {
    let (x, y) = (i as u32 % width, i as u32 / width);
    let Some(deltas) = deltas else {
      image.put_pixel(x, y, Rgba([20, 30, 90, 255]));
      continue;
    };
    let a = capture.get_pixel(x, y);
    compared += 1;
    total += deltas.iter().map(|d| u64::from(*d)).sum::<u64>();
    let worst = deltas.into_iter().max().unwrap_or(0);
    let pixel = if worst > limits.channel {
      failing += 1;
      Rgba([255, 40, 40, 255])
    } else {
      let grey = (u16::from(a.0[0]) + u16::from(a.0[1]) + u16::from(a.0[2])) / 9 + u16::from(worst) * 8;
      let grey = u8::try_from(grey).unwrap_or(u8::MAX);
      Rgba([grey, grey, grey, 255])
    };
    image.put_pixel(x, y, pixel);
  }
  let mean = if compared == 0 {
    0.0
  } else {
    total as f64 / (3 * compared) as f64
  };
  Ok(Diff {
    failing,
    compared,
    mean,
    image,
  })
}

fn limits(reference: Option<&str>, thresholds: Option<&Thresholds>) -> Limits {
  let default = if reference.is_some() {
    REFERENCE_LIMITS
  } else {
    GOLDEN_LIMITS
  };
  let t = thresholds;
  Limits {
    channel: t.and_then(|t| t.channel).unwrap_or(default.channel),
    pixels_percent: t.and_then(|t| t.pixels_percent).unwrap_or(default.pixels_percent),
    mean: t.and_then(|t| t.mean).unwrap_or(default.mean),
  }
}

const EDGE: f32 = 1.0;

/// A cut is accepted when the case names the rectangle whose edges cut it: the clip's mask lies inside
/// the rectangle and meets it on every side the text crosses (a scrolling pane, a label 1.6.1
/// truncates). Text cut by a mask of its own inside that rectangle is still found.
fn allowed(clip: &Clip, allows: &[Allow]) -> bool {
  let [mx, my, mw, mh] = clip.mask;
  allows.iter().any(|allow| {
    let [ax, ay, aw, ah] = allow.rect;
    let inside = mx >= ax - EDGE && my >= ay - EDGE && mx + mw <= ax + aw + EDGE && my + mh <= ay + ah + EDGE;
    inside
      && clip.sides.iter().all(|side| match side.as_str() {
        "left" => (mx - ax).abs() <= EDGE,
        "top" => (my - ay).abs() <= EDGE,
        "right" => (mx + mw - ax - aw).abs() <= EDGE,
        "bottom" => (my + mh - ay - ah).abs() <= EDGE,
        _ => false,
      })
  })
}

#[derive(Debug, PartialEq)]
enum Verdict {
  Pass,
  /// Marked `pending_review`, with no reviewed 2.0 golden yet: listed for the owner's review.
  Pending,
  Fail(String),
}

struct Row<'a> {
  entry: &'a Entry,
  verdict: Verdict,
  reference: Option<String>,
  diff: Option<String>,
  metrics: String,
  clipped: Vec<&'a Clip>,
}

/// The case's reviewed 2.0 golden, relative to the crate.
fn golden(file: &str, name: &str) -> String {
  format!("tests/golden/v2/{file}/{name}.png")
}

fn golden_path(file: &str, name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join(golden(file, name))
}

fn reference_path(entry: &Entry, reshoot: &[ReshootCase]) -> Result<Option<PathBuf>, String> {
  match &entry.reference {
    Some(name) => {
      let known = reshoot.iter().any(|r| &r.name == name && r.window == entry.window);
      if !known {
        return Err(format!(
          "the reference {name} is no {} case of reshoot.toml",
          entry.window
        ));
      }
      Ok(Some(
        Path::new(GOLDEN)
          .join("v161")
          .join(&entry.window)
          .join(format!("{name}.png")),
      ))
    }
    None => {
      let path = golden_path(&entry.file, &entry.name);
      Ok(path.exists().then_some(path))
    }
  }
}

fn judge<'a>(entry: &'a Entry, out: &Path, reshoot: &[ReshootCase]) -> Row<'a> {
  let clipped: Vec<&Clip> = entry
    .overflow
    .iter()
    .filter(|clip| !allowed(clip, &entry.clip))
    .collect();
  let mut row = Row {
    entry,
    verdict: Verdict::Pass,
    reference: None,
    diff: None,
    metrics: String::new(),
    clipped,
  };
  if let Some(error) = &entry.error {
    row.verdict = Verdict::Fail(error.clone());
    return row;
  }
  let reference = match reference_path(entry, reshoot) {
    Ok(Some(_)) if entry.pending_review => {
      row.verdict = Verdict::Fail(format!(
        "{} is committed, so the case is reviewed: remove pending_review",
        golden(&entry.file, &entry.name)
      ));
      return row;
    }
    Ok(Some(path)) => path,
    Ok(None) if entry.pending_review => {
      row.verdict = Verdict::Pending;
      return finish(row);
    }
    Ok(None) => {
      row.verdict = Verdict::Fail(format!(
        "no 1.6.1 reference and no 2.0 golden: review the capture and commit it as {}, or mark the case \
         pending_review = true",
        golden(&entry.file, &entry.name)
      ));
      return finish(row);
    }
    Err(e) => {
      row.verdict = Verdict::Fail(e);
      return row;
    }
  };
  let load = |path: &Path| {
    image::open(path)
      .map(|i| i.into_rgba8())
      .map_err(|e| format!("{}: {e}", path.display()))
  };
  let (capture, expected) = match (load(&out.join(&entry.png)), load(&reference)) {
    (Ok(c), Ok(r)) => (c, r),
    (Err(e), _) | (_, Err(e)) => {
      row.verdict = Verdict::Fail(e);
      return row;
    }
  };
  let stem = entry.png.trim_end_matches(".png");
  let (ref_png, diff_png) = (format!("{stem}.ref.png"), format!("{stem}.diff.png"));
  let _ = std::fs::copy(&reference, out.join(&ref_png));
  row.reference = Some(ref_png);
  let limits = limits(entry.reference.as_deref(), entry.thresholds.as_ref());
  match compare(&capture, &expected, limits, &entry.mask) {
    Ok(diff) => {
      row.metrics = format!(
        "{:.4} % of pixels over {}/255 (limit {} %), mean {:.3}/255 (limit {})",
        diff.percent(),
        limits.channel,
        limits.pixels_percent,
        diff.mean,
        limits.mean
      );
      if diff.image.save(out.join(&diff_png)).is_ok() {
        row.diff = Some(diff_png);
      }
      if !diff.passes(limits) {
        row.verdict = Verdict::Fail(row.metrics.clone());
      }
    }
    Err(e) => row.verdict = Verdict::Fail(e),
  }
  finish(row)
}

fn finish(mut row: Row<'_>) -> Row<'_> {
  if !row.clipped.is_empty() {
    let texts: Vec<String> = row
      .clipped
      .iter()
      .map(|c| {
        format!(
          "{}: {:?} at {:?} cut {:?} by {:?}",
          c.locale, c.text, c.rect, c.sides, c.mask
        )
      })
      .collect();
    let message = format!("clipped text: {}", texts.join("; "));
    row.verdict = match row.verdict {
      Verdict::Fail(e) => Verdict::Fail(format!("{e}; {message}")),
      _ => Verdict::Fail(message),
    };
  }
  row
}

fn escape(text: &str) -> String {
  text
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
}

fn report(rows: &[Row<'_>], out: &Path) -> std::io::Result<()> {
  let mut html = String::from(
    "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>GP Client golden report</title>\n\
     <style>body{font:14px sans-serif;background:#111;color:#ddd;margin:24px}h2{font-size:16px;margin:28px 0 6px}\
     .pass{color:#6ee7b7}.new{color:#fbbf24}.fail{color:#fb7185}figure{display:inline-block;margin:0 12px 0 0;vertical-align:top}\
     figcaption{font-size:12px;color:#999}img{border:1px solid #333;max-width:600px}p{margin:4px 0}</style></head><body>\n\
     <h1>GP Client golden report</h1>\n",
  );
  let count = |f: fn(&Verdict) -> bool| rows.iter().filter(|r| f(&r.verdict)).count();
  let _ = writeln!(
    html,
    "<p>{} cases: {} pass, {} pending owner review, {} fail.</p>",
    rows.len(),
    count(|v| *v == Verdict::Pass),
    count(|v| *v == Verdict::Pending),
    count(|v| matches!(v, Verdict::Fail(_)))
  );
  let anchor = |e: &Entry| format!("{}-{}", e.file, e.name);
  let pending: Vec<&Row<'_>> = rows.iter().filter(|r| r.verdict == Verdict::Pending).collect();
  if !pending.is_empty() {
    html.push_str(
      "<h1 class=\"new\">Pending owner review</h1>\n<p>New 2.0 surfaces without a golden. Review each capture, \
       commit it as its golden and remove <code>pending_review</code> from its case; a release fails while one \
       is left.</p>\n<ul>\n",
    );
    for row in pending {
      let e = row.entry;
      let _ = writeln!(
        html,
        "<li><a href=\"#{}\">{} / {}</a>: commit the capture <a href=\"{}\">{}</a> as <code>{}</code></li>",
        escape(&anchor(e)),
        escape(&e.file),
        escape(&e.name),
        escape(&e.png),
        escape(&e.png),
        escape(&golden(&e.file, &e.name))
      );
    }
    html.push_str("</ul>\n<h1>Cases</h1>\n");
  }
  for row in rows {
    let e = row.entry;
    let (class, label) = match &row.verdict {
      Verdict::Pass => ("pass", "pass".to_owned()),
      Verdict::Pending => ("new", "pending owner review".to_owned()),
      Verdict::Fail(why) => ("fail", format!("fail: {why}")),
    };
    let _ = writeln!(
      html,
      "<h2 id=\"{}\">{} / {} <span class=\"{class}\">{}</span></h2>\n<p>window {}, reference {}</p>",
      escape(&anchor(e)),
      escape(&e.file),
      escape(&e.name),
      escape(&label),
      escape(&e.window),
      escape(e.reference.as_deref().unwrap_or("2.0 golden"))
    );
    if !row.metrics.is_empty() {
      let _ = writeln!(html, "<p>{}</p>", escape(&row.metrics));
    }
    let mut figure = |caption: &str, src: Option<&String>| {
      if let Some(src) = src {
        let _ = writeln!(
          html,
          "<figure><img src=\"{}\" alt=\"{caption}\"><figcaption>{caption}</figcaption></figure>",
          escape(src)
        );
      }
    };
    figure("reference", row.reference.as_ref());
    figure("capture", Some(&e.png));
    figure("difference", row.diff.as_ref());
    for clip in &e.overflow {
      let state = if row.clipped.contains(&clip) { "fail" } else { "pass" };
      let _ = writeln!(
        html,
        "<p class=\"{state}\">{}: \"{}\" cut on {:?} at {:?} by the mask {:?}</p>",
        escape(&clip.locale),
        escape(&clip.text),
        clip.sides,
        clip.rect,
        clip.mask
      );
    }
  }
  html.push_str("</body></html>\n");
  std::fs::write(out.join("report.html"), html)
}

fn capture_dir() -> PathBuf {
  let exe = Path::new(env!("CARGO_BIN_EXE_capture"));
  exe
    .parent()
    .and_then(Path::parent)
    .expect("the capture binary sits in target/<profile>")
    .join("capture")
}

fn capture_command() -> Command {
  let mut command = Command::new(env!("CARGO_BIN_EXE_capture"));
  command.env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY");
  // The English cases show the system language, as the 1.6.1 reshoot did.
  command.env("LANGUAGE", "en");
  let vulkan_chosen = std::env::var_os("VK_ICD_FILENAMES").is_some();
  for (var, paths) in SOFTWARE_DRIVERS {
    let chosen = std::env::var_os(var).is_some() || (var == "VK_DRIVER_FILES" && vulkan_chosen);
    if !chosen && let Some(path) = paths.iter().find(|path| Path::new(path).exists()) {
      command.env(var, path);
    }
  }
  if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
    command.env("LIBGL_ALWAYS_SOFTWARE", "1");
  }
  command
}

#[test]
fn every_case_matches_its_reference_and_no_translation_is_clipped() {
  let out = capture_dir();
  let status = capture_command()
    .arg("--out")
    .arg(&out)
    .status()
    .expect("the capture binary runs");
  assert!(
    status.code().is_some_and(|c| c < 2),
    "the capture could not run the cases: {status}"
  );
  let manifest: Manifest =
    serde_json::from_slice(&std::fs::read(out.join("manifest.json")).expect("the capture wrote its manifest"))
      .expect("the manifest parses");
  let reshoot = reshoot_cases();
  let rows: Vec<Row<'_>> = manifest.cases.iter().map(|e| judge(e, &out, &reshoot)).collect();
  report(&rows, &out).expect("the report is written");
  let pending: Vec<String> = rows
    .iter()
    .filter(|r| r.verdict == Verdict::Pending)
    .map(|r| format!("{}/{}", r.entry.file, r.entry.name))
    .collect();
  if !pending.is_empty() {
    eprintln!("golden: pending owner review, see the report: {}", pending.join(", "));
  }
  let failed: Vec<String> = rows
    .iter()
    .filter_map(|r| match &r.verdict {
      Verdict::Fail(why) => Some(format!("{}/{}: {why}", r.entry.file, r.entry.name)),
      _ => None,
    })
    .collect();
  assert!(
    failed.is_empty(),
    "{} of {} cases failed (see {}):\n{}",
    failed.len(),
    rows.len(),
    out.join("report.html").display(),
    failed.join("\n")
  );
}

#[test]
fn the_overflow_pass_finds_clipped_text() {
  let output = capture_command()
    .arg("--self-test")
    .output()
    .expect("the capture binary runs");
  assert!(
    output.status.success(),
    "{}{}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
}

/// Every reshoot.toml case has its PNG at its window's content size, and every PNG has its case.
#[test]
fn the_1_6_1_references_are_the_reshoot_cases_at_their_window_size() {
  let cases = reshoot_cases();
  let mut names = HashMap::new();
  let mut problems = Vec::new();
  for case in &cases {
    let size = window_size(&case.window).unwrap_or_else(|| panic!("{}: unknown window {}", case.name, case.window));
    assert!(names.insert(&case.name, ()).is_none(), "{} is named twice", case.name);
    let path = Path::new(GOLDEN)
      .join("v161")
      .join(&case.window)
      .join(format!("{}.png", case.name));
    match image::open(&path) {
      Ok(image) if (image.width(), image.height()) == size => {}
      Ok(image) => problems.push(format!(
        "{} is {}x{}, not {}x{}",
        path.display(),
        image.width(),
        image.height(),
        size.0,
        size.1
      )),
      Err(e) => problems.push(format!("{}: {e}", path.display())),
    }
  }
  assert!(problems.is_empty(), "{}", problems.join("\n"));
  let mut stray = BTreeMap::new();
  for window in ["main", "editor", "settings"] {
    let dir = Path::new(GOLDEN).join("v161").join(window);
    let Ok(read) = std::fs::read_dir(&dir) else {
      continue;
    };
    for file in read.flatten() {
      let name = file.file_name().to_string_lossy().into_owned();
      if let Some(stem) = name.strip_suffix(".png")
        && !cases.iter().any(|c| c.name == stem && c.window == window)
      {
        stray.insert(format!("{window}/{name}"), ());
      }
    }
  }
  assert!(stray.is_empty(), "PNGs without a reshoot.toml case: {:?}", stray.keys());
}

fn image(width: u32, height: u32, pixel: [u8; 3]) -> RgbaImage {
  RgbaImage::from_pixel(width, height, Rgba([pixel[0], pixel[1], pixel[2], 255]))
}

#[test]
fn small_differences_pass_and_a_changed_block_fails() {
  let reference = image(100, 100, [40, 50, 60]);
  let mut capture = image(100, 100, [41, 52, 59]);
  let diff = compare(&capture, &reference, REFERENCE_LIMITS, &[]).unwrap();
  assert_eq!(diff.failing, 0);
  assert!(diff.passes(REFERENCE_LIMITS));

  for x in 0..10 {
    for y in 0..6 {
      capture.put_pixel(x, y, Rgba([200, 50, 60, 255]));
    }
  }
  let diff = compare(&capture, &reference, REFERENCE_LIMITS, &[]).unwrap();
  assert_eq!(diff.failing, 60);
  assert!((diff.percent() - 0.6).abs() < 1e-9);
  assert!(!diff.passes(REFERENCE_LIMITS));

  let masks = [Mask {
    rect: Some([0.0, 0.0, 10.0, 6.0]),
    corners: None,
  }];
  let diff = compare(&capture, &reference, REFERENCE_LIMITS, &masks).unwrap();
  assert_eq!((diff.failing, diff.compared), (0, 9940));
  assert!(diff.passes(REFERENCE_LIMITS));
}

#[test]
fn a_shift_under_the_channel_limit_fails_on_the_mean() {
  let reference = image(50, 50, [100, 100, 100]);
  let capture = image(50, 50, [103, 103, 103]);
  let diff = compare(&capture, &reference, REFERENCE_LIMITS, &[]).unwrap();
  assert_eq!(diff.failing, 0);
  assert!((diff.mean - 3.0).abs() < 1e-9);
  assert!(!diff.passes(REFERENCE_LIMITS));
  let looser = Thresholds {
    channel: None,
    pixels_percent: None,
    mean: Some(3.0),
  };
  assert!(diff.passes(limits(Some("main-idle"), Some(&looser))));
}

#[test]
fn a_2_0_golden_has_stricter_limits_unless_its_case_overrides_them() {
  let looser = Thresholds {
    channel: None,
    pixels_percent: Some(0.1),
    mean: None,
  };
  assert_eq!(limits(Some("main-idle"), None), REFERENCE_LIMITS);
  assert_eq!(limits(None, None), GOLDEN_LIMITS);
  assert_eq!(
    limits(None, Some(&looser)),
    Limits {
      pixels_percent: 0.1,
      ..GOLDEN_LIMITS
    }
  );
}

#[test]
fn corner_masks_cover_the_four_corner_squares() {
  let skip = masked(
    &[Mask {
      rect: None,
      corners: Some(14.0),
    }],
    460,
    822,
  );
  let at = |x: u32, y: u32| skip[(y * 460 + x) as usize];
  assert!(at(0, 0) && at(13, 13) && at(459, 0) && at(446, 821) && at(0, 808));
  assert!(!at(14, 0) && !at(0, 14) && !at(445, 821) && !at(230, 400));
  assert_eq!(skip.iter().filter(|s| **s).count(), 4 * 14 * 14);
}

#[test]
fn the_difference_image_saturates_under_a_raised_channel_limit() {
  let reference = image(4, 4, [0, 0, 0]);
  let capture = image(4, 4, [250, 250, 250]);
  let limits = Limits {
    channel: 255,
    ..REFERENCE_LIMITS
  };
  let diff = compare(&capture, &reference, limits, &[]).unwrap();
  assert_eq!(diff.failing, 0);
  assert!(diff.image.pixels().all(|p| p.0 == [255, 255, 255, 255]));
}

#[derive(Deserialize)]
struct CaseFile {
  #[serde(default)]
  case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
  name: String,
  reference: Option<String>,
  #[serde(default)]
  pending_review: bool,
  thresholds: Option<Thresholds>,
  #[serde(default)]
  mask: Vec<Mask>,
}

/// The cases of `golden/cases/`, each with the stem of its file.
fn cases() -> Vec<(String, Case)> {
  let dir = Path::new(GOLDEN).join("cases");
  let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
    .expect("the case directory exists")
    .map(|e| e.expect("a case file entry").path())
    .filter(|p| p.extension().is_some_and(|e| e == "toml"))
    .collect();
  files.sort();
  let mut cases = Vec::new();
  for path in files {
    let text = std::fs::read_to_string(&path).expect("a case file is readable");
    let parsed: CaseFile = toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    cases.extend(parsed.case.into_iter().map(|case| (stem.to_owned(), case)));
  }
  cases
}

/// A golden that passes for another case's cannot tell when the app shows that other state.
#[test]
fn no_2_0_golden_passes_for_another() {
  let goldens: Vec<(String, Case, RgbaImage)> = cases()
    .into_iter()
    .filter(|(file, case)| case.reference.is_none() && golden_path(file, &case.name).exists())
    .map(|(file, case)| {
      let path = golden_path(&file, &case.name);
      let image = image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
      (golden(&file, &case.name), case, image.into_rgba8())
    })
    .collect();
  let mut alike = Vec::new();
  for (name, case, expected) in &goldens {
    let limits = limits(None, case.thresholds.as_ref());
    for (other, _, picture) in goldens.iter().filter(|(other, ..)| other != name) {
      if picture.dimensions() == expected.dimensions() && !over_limit(picture, expected, limits, &case.mask) {
        alike.push(format!("{other} passes for {name}"));
      }
    }
  }
  assert!(alike.is_empty(), "{}", alike.join("\n"));
}

/// A 2.0 surface may wait for the owner's review during development, never in a release (X1 runs this
/// before the tag).
#[test]
#[ignore = "release check: cargo test -p gp-client --features capture at_release -- --ignored"]
fn at_release_no_case_is_pending_review() {
  let pending: Vec<String> = cases()
    .into_iter()
    .filter(|(_, case)| case.pending_review)
    .map(|(file, case)| format!("{file}/{}", case.name))
    .collect();
  assert!(
    pending.is_empty(),
    "cases still pending owner review (commit their goldens and remove pending_review): {}",
    pending.join(", ")
  );
}

#[test]
fn a_case_without_a_golden_fails_unless_it_is_pending_review() {
  let entry = |name: &str, pending_review: bool| Entry {
    file: "t1-self-test".into(),
    name: name.into(),
    window: "main".into(),
    reference: None,
    pending_review,
    thresholds: None,
    mask: Vec::new(),
    clip: Vec::new(),
    png: format!("main/{name}.png"),
    error: None,
    overflow: Vec::new(),
  };
  let out = Path::new("/nonexistent");
  let missing = entry("no-golden", false);
  let row = judge(&missing, out, &[]);
  assert!(
    matches!(&row.verdict, Verdict::Fail(why) if why.contains("pending_review")),
    "{:?}",
    row.verdict
  );
  let pending = entry("awaits-review", true);
  assert_eq!(judge(&pending, out, &[]).verdict, Verdict::Pending);
}

#[test]
fn a_size_mismatch_is_reported() {
  let error = compare(&image(460, 822, [0; 3]), &image(512, 874, [0; 3]), GOLDEN_LIMITS, &[]).unwrap_err();
  assert!(error.contains("(512, 874)"), "{error}");
}

#[test]
fn a_cut_is_accepted_only_at_the_edges_the_case_names() {
  let pane = Allow {
    rect: [0.0, 52.0, 560.0, 500.0],
  };
  let clip = |mask: [f32; 4], sides: &[&str]| Clip {
    locale: "nl".into(),
    text: "Systeemvakpictogram".into(),
    rect: [0.0; 4],
    mask,
    sides: sides.iter().map(|s| (*s).to_owned()).collect(),
  };
  let allows = [pane];
  assert!(allowed(&clip([0.0, 52.0, 560.0, 500.0], &["bottom"]), &allows));
  assert!(allowed(&clip([20.0, 52.0, 200.0, 80.0], &["top"]), &allows));
  assert!(!allowed(&clip([20.0, 60.0, 200.0, 80.0], &["right"]), &allows));
  assert!(!allowed(&clip([0.0, 600.0, 560.0, 100.0], &["bottom"]), &allows));
  assert!(!allowed(&clip([0.0, 52.0, 560.0, 500.0], &["bottom"]), &[]));
}
