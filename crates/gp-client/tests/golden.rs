//! Golden tests (design 7.5): runs the `capture` binary over every case in `golden/cases/`, compares each
//! capture with its committed golden, checks the overflow pass of every language, and writes
//! `target/capture/report.html` with golden, capture and difference side by side. A case marked
//! `pending_review` waits in the report for the owner, and the release check fails until no case is
//! pending. Its golden may be committed before that review and is compared like any other; a case
//! without a golden fails unless it is pending.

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

/// Against a golden. Lavapipe of Mesa 26.2 and 26.3 draws these byte for byte alike, and without
/// SSE4 and AVX is off by at most 2 in at most 10 pixels. The two goldens most alike differ by more than
/// 4 in 0.096 % of their pixels.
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
  rect: [f32; 4],
}

/// A scroll area that the case names, where it lies in one language.
#[derive(Debug, Deserialize)]
struct Scroll {
  locale: String,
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

/// A text that is not whole, without a mask that cuts it.
#[derive(Debug, Clone, Deserialize)]
struct Fault {
  locale: String,
  what: String,
  rect: [f32; 4],
}

#[derive(Debug, Deserialize)]
struct Entry {
  file: String,
  name: String,
  window: String,
  /// The size of the interface, in percent.
  size: u16,
  /// Why the capture waits for the owner's review.
  pending_review: Option<String>,
  thresholds: Option<Thresholds>,
  mask: Vec<Mask>,
  scrolled: Vec<Scroll>,
  png: String,
  error: Option<String>,
  overflow: Vec<Clip>,
  faults: Vec<Fault>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
  cases: Vec<Entry>,
}

/// Pixels left out of the compare.
fn masked(masks: &[Mask], width: u32, height: u32) -> Vec<bool> {
  let mut out = vec![false; (width * height) as usize];
  for Mask { rect: [x0, y0, w, h] } in masks {
    let (x1, y1) = ((x0 + w).ceil().min(width as f32), (y0 + h).ceil().min(height as f32));
    for y in (y0.floor().max(0.0) as u32)..(y1 as u32) {
      for x in (x0.floor().max(0.0) as u32)..(x1 as u32) {
        out[(y * width + x) as usize] = true;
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
  golden: &'a RgbaImage,
  masks: &[Mask],
) -> impl Iterator<Item = Option<[u8; 3]>> + use<'a> {
  let skip = masked(masks, capture.width(), capture.height());
  capture
    .pixels()
    .zip(golden.pixels())
    .zip(skip)
    .map(|((a, b), skip)| (!skip).then(|| [0, 1, 2].map(|c| a.0[c].abs_diff(b.0[c]))))
}

/// Whether more pixels fail than the limits allow: looks no further than the first one too many, and
/// not at the mean.
fn over_limit(capture: &RgbaImage, golden: &RgbaImage, limits: Limits, masks: &[Mask]) -> bool {
  let pixels = capture.width() * capture.height();
  let allowed = (f64::from(pixels) * limits.pixels_percent / 100.0) as usize;
  deltas(capture, golden, masks)
    .flatten()
    .filter(|deltas| deltas.iter().any(|d| *d > limits.channel))
    .nth(allowed)
    .is_some()
}

fn compare(capture: &RgbaImage, golden: &RgbaImage, limits: Limits, masks: &[Mask]) -> Result<Diff, String> {
  if capture.dimensions() != golden.dimensions() {
    return Err(format!(
      "the capture is {:?} and the golden {:?}",
      capture.dimensions(),
      golden.dimensions()
    ));
  }
  let (width, height) = capture.dimensions();
  let mut image = RgbaImage::new(width, height);
  let (mut failing, mut compared, mut total) = (0usize, 0usize, 0u64);
  for (i, deltas) in deltas(capture, golden, masks).enumerate() {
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

fn limits(thresholds: Option<&Thresholds>) -> Limits {
  let t = thresholds;
  Limits {
    channel: t.and_then(|t| t.channel).unwrap_or(GOLDEN_LIMITS.channel),
    pixels_percent: t.and_then(|t| t.pixels_percent).unwrap_or(GOLDEN_LIMITS.pixels_percent),
    mean: t.and_then(|t| t.mean).unwrap_or(GOLDEN_LIMITS.mean),
  }
}

const EDGE: f32 = 1.0;

/// A cut is accepted at the top and the bottom of a scroll area that the case names: the clip's mask lies
/// inside the area and meets it on every side the text crosses. Text cut at the left or the right, or by a
/// mask of its own inside the area, is still found.
fn allowed(clip: &Clip, areas: &[Scroll]) -> bool {
  let [mx, my, mw, mh] = clip.mask;
  areas.iter().filter(|area| area.locale == clip.locale).any(|area| {
    let [ax, ay, aw, ah] = area.rect;
    let inside = mx >= ax - EDGE && my >= ay - EDGE && mx + mw <= ax + aw + EDGE && my + mh <= ay + ah + EDGE;
    inside
      && clip.sides.iter().all(|side| match side.as_str() {
        "top" => (my - ay).abs() <= EDGE,
        "bottom" => (my + mh - ay - ah).abs() <= EDGE,
        _ => false,
      })
  })
}

#[derive(Debug, PartialEq)]
enum Verdict {
  Pass,
  /// Marked `pending_review`, and no different from its golden where it has one: listed for the owner.
  Pending,
  Fail(String),
}

struct Row<'a> {
  entry: &'a Entry,
  verdict: Verdict,
  golden: Option<String>,
  diff: Option<String>,
  metrics: String,
  clipped: Vec<&'a Clip>,
}

/// The case's golden, relative to the crate.
fn golden(file: &str, name: &str) -> String {
  format!("tests/golden/v2/{file}/{name}.png")
}

fn golden_path(file: &str, name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join(golden(file, name))
}

fn judge<'a>(entry: &'a Entry, out: &Path) -> Row<'a> {
  let mut row = Row {
    entry,
    verdict: if entry.pending_review.is_some() {
      Verdict::Pending
    } else {
      Verdict::Pass
    },
    golden: None,
    diff: None,
    metrics: String::new(),
    clipped: clipped(entry),
  };
  if let Some(error) = &entry.error {
    row.verdict = Verdict::Fail(error.clone());
    return row;
  }
  let path = golden_path(&entry.file, &entry.name);
  if !path.exists() {
    if row.verdict != Verdict::Pending {
      row.verdict = Verdict::Fail(format!(
        "no golden: review the capture and commit it as {}, or give the case a pending_review",
        golden(&entry.file, &entry.name)
      ));
    }
    return finish(row);
  }
  let load = |path: &Path| {
    image::open(path)
      .map(|i| i.into_rgba8())
      .map_err(|e| format!("{}: {e}", path.display()))
  };
  let (capture, expected) = match (load(&out.join(&entry.png)), load(&path)) {
    (Ok(c), Ok(r)) => (c, r),
    (Err(e), _) | (_, Err(e)) => {
      row.verdict = Verdict::Fail(e);
      return row;
    }
  };
  let stem = entry.png.trim_end_matches(".png");
  let (golden_png, diff_png) = (format!("{stem}.golden.png"), format!("{stem}.diff.png"));
  let _ = std::fs::copy(&path, out.join(&golden_png));
  row.golden = Some(golden_png);
  let limits = limits(entry.thresholds.as_ref());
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

/// The cuts that no scroll area accounts for.
fn clipped(entry: &Entry) -> Vec<&Clip> {
  let clips = entry.overflow.iter();
  clips.filter(|clip| !allowed(clip, &entry.scrolled)).collect()
}

/// What the overflow pass found, as one line.
fn unfit(entry: &Entry) -> Option<String> {
  let clipped = clipped(entry).into_iter().map(|c| {
    format!(
      "{}: {:?} at {:?} cut {:?} by {:?}",
      c.locale, c.text, c.rect, c.sides, c.mask
    )
  });
  let faults = entry.faults.iter();
  let faults = faults.map(|fault| format!("{}: {} at {:?}", fault.locale, fault.what, fault.rect));
  let texts: Vec<String> = clipped.chain(faults).collect();
  (!texts.is_empty()).then(|| format!("texts that do not fit: {}", texts.join("; ")))
}

fn finish(mut row: Row<'_>) -> Row<'_> {
  if let Some(message) = unfit(row.entry) {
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
      "<h1 class=\"new\">Pending owner review</h1>\n<p>Review each capture, commit it as its golden if it has none \
       and remove <code>pending_review</code> from its case; a release fails while one is left.</p>\n<ul>\n",
    );
    for row in pending {
      let e = row.entry;
      let _ = writeln!(
        html,
        "<li><a href=\"#{}\">{} / {}</a>: {}. Its golden is <code>{}</code></li>",
        escape(&anchor(e)),
        escape(&e.file),
        escape(&e.name),
        escape(e.pending_review.as_deref().unwrap_or_default()),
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
      "<h2 id=\"{}\">{} / {} <span class=\"{class}\">{}</span></h2>\n<p>window {}</p>",
      escape(&anchor(e)),
      escape(&e.file),
      escape(&e.name),
      escape(&label),
      escape(&e.window)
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
    figure("golden", row.golden.as_ref());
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
    for fault in &e.faults {
      let _ = writeln!(
        html,
        "<p class=\"fail\">{}: {} at {:?}</p>",
        escape(&fault.locale),
        escape(&fault.what),
        fault.rect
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
  // The English cases show the system language.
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

/// Runs the capture into `out` and reads what it found.
fn captured(out: &Path, args: &[&str]) -> Vec<Entry> {
  let status = capture_command()
    .arg("--out")
    .arg(out)
    .args(args)
    .status()
    .expect("the capture binary runs");
  assert!(
    status.code().is_some_and(|c| c < 2),
    "the capture could not run the cases: {status}"
  );
  let manifest = std::fs::read(out.join("manifest.json")).expect("the capture wrote its manifest");
  let manifest: Manifest = serde_json::from_slice(&manifest).expect("the manifest parses");
  manifest.cases
}

/// One language for each case and size, in turns. `capture --sizes 15` takes them all, which lasts minutes.
#[test]
fn every_case_fits_in_every_size_of_the_interface() {
  let entries = captured(&capture_dir().join("sizes"), &["--sizes", "1"]);
  let failed: Vec<String> = entries
    .iter()
    .filter_map(|e| {
      Some(format!(
        "{} at {} %: {}",
        e.name,
        e.size,
        e.error.clone().or_else(|| unfit(e))?
      ))
    })
    .collect();
  assert!(
    failed.is_empty(),
    "{} of {} failed:\n{}",
    failed.len(),
    entries.len(),
    failed.join("\n")
  );
}

#[test]
fn every_case_matches_its_golden_and_every_translation_fits() {
  let out = capture_dir();
  let entries = captured(&out, &[]);
  let cases = entries.iter();
  let rows: Vec<Row<'_>> = cases.map(|e| judge(e, &out)).collect();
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
fn the_overflow_pass_finds_texts_that_do_not_fit() {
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

#[test]
fn every_golden_has_its_case() {
  let mut stray: Vec<PathBuf> = Vec::new();
  let mut goldens: Vec<PathBuf> = cases()
    .iter()
    .map(|(file, case)| golden_path(file, &case.name))
    .collect();
  goldens.sort();
  for dir in std::fs::read_dir(Path::new(GOLDEN).join("v2"))
    .expect("the goldens exist")
    .flatten()
  {
    let files = std::fs::read_dir(dir.path()).expect("a directory of goldens").flatten();
    stray.extend(
      files
        .map(|file| file.path())
        .filter(|path| goldens.binary_search(path).is_err()),
    );
  }
  assert!(stray.is_empty(), "goldens without a case: {stray:?}");
}

fn image(width: u32, height: u32, pixel: [u8; 3]) -> RgbaImage {
  RgbaImage::from_pixel(width, height, Rgba([pixel[0], pixel[1], pixel[2], 255]))
}

const LOOSE: Limits = Limits {
  channel: 16,
  pixels_percent: 0.5,
  mean: 2.0,
};

#[test]
fn small_differences_pass_and_a_changed_block_fails() {
  let golden = image(100, 100, [40, 50, 60]);
  let mut capture = image(100, 100, [41, 52, 59]);
  let diff = compare(&capture, &golden, LOOSE, &[]).unwrap();
  assert_eq!(diff.failing, 0);
  assert!(diff.passes(LOOSE));

  for x in 0..10 {
    for y in 0..6 {
      capture.put_pixel(x, y, Rgba([200, 50, 60, 255]));
    }
  }
  let diff = compare(&capture, &golden, LOOSE, &[]).unwrap();
  assert_eq!(diff.failing, 60);
  assert!((diff.percent() - 0.6).abs() < 1e-9);
  assert!(!diff.passes(LOOSE));

  let masks = [Mask {
    rect: [0.0, 0.0, 10.0, 6.0],
  }];
  let diff = compare(&capture, &golden, LOOSE, &masks).unwrap();
  assert_eq!((diff.failing, diff.compared), (0, 9940));
  assert!(diff.passes(LOOSE));
}

#[test]
fn a_shift_under_the_channel_limit_fails_on_the_mean() {
  let golden = image(50, 50, [100, 100, 100]);
  let capture = image(50, 50, [103, 103, 103]);
  let diff = compare(&capture, &golden, LOOSE, &[]).unwrap();
  assert_eq!(diff.failing, 0);
  assert!((diff.mean - 3.0).abs() < 1e-9);
  assert!(!diff.passes(LOOSE));
  assert!(diff.passes(Limits { mean: 3.0, ..LOOSE }));
}

#[test]
fn a_case_can_override_a_limit() {
  let looser = Thresholds {
    channel: None,
    pixels_percent: Some(0.1),
    mean: None,
  };
  assert_eq!(limits(None), GOLDEN_LIMITS);
  assert_eq!(
    limits(Some(&looser)),
    Limits {
      pixels_percent: 0.1,
      ..GOLDEN_LIMITS
    }
  );
}

#[test]
fn the_difference_image_saturates_under_a_raised_channel_limit() {
  let golden = image(4, 4, [0, 0, 0]);
  let capture = image(4, 4, [250, 250, 250]);
  let limits = Limits { channel: 255, ..LOOSE };
  let diff = compare(&capture, &golden, limits, &[]).unwrap();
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
  pending_review: Option<String>,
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
fn no_golden_passes_for_another() {
  let goldens: Vec<(String, Case, RgbaImage)> = cases()
    .into_iter()
    .filter(|(file, case)| golden_path(file, &case.name).exists())
    .map(|(file, case)| {
      let path = golden_path(&file, &case.name);
      let image = image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
      (golden(&file, &case.name), case, image.into_rgba8())
    })
    .collect();
  let mut alike = Vec::new();
  for (name, case, expected) in &goldens {
    let limits = limits(case.thresholds.as_ref());
    for (other, _, picture) in goldens.iter().filter(|(other, ..)| other != name) {
      if picture.dimensions() == expected.dimensions() && !over_limit(picture, expected, limits, &case.mask) {
        alike.push(format!("{other} passes for {name}"));
      }
    }
  }
  assert!(alike.is_empty(), "{}", alike.join("\n"));
}

/// A capture may wait for the owner's review during development, never in a release (X1 runs this
/// before the tag).
#[test]
#[ignore = "release check: cargo test -p gp-client --features capture at_release -- --ignored"]
fn at_release_no_case_is_pending_review() {
  let pending: Vec<String> = cases()
    .into_iter()
    .filter_map(|(file, case)| Some(format!("{file}/{}: {}", case.name, case.pending_review?)))
    .collect();
  assert!(
    pending.is_empty(),
    "cases still pending owner review (commit their goldens and remove pending_review):\n{}",
    pending.join("\n")
  );
}

#[test]
fn a_case_fails_without_a_golden_unless_it_is_pending_and_with_a_wrong_one_either_way() {
  let entry = |name: &str, pending: bool| Entry {
    file: "main".into(),
    name: name.into(),
    window: "main".into(),
    size: 100,
    pending_review: pending.then(|| "new".to_owned()),
    thresholds: None,
    mask: Vec::new(),
    scrolled: Vec::new(),
    png: format!("main/{name}.png"),
    error: None,
    overflow: Vec::new(),
    faults: Vec::new(),
  };
  let out = tempfile::tempdir().unwrap();
  let judged = |entry: &Entry| judge(entry, out.path()).verdict;
  assert!(matches!(judged(&entry("no-golden", false)), Verdict::Fail(why) if why.contains("pending_review")));
  assert_eq!(judged(&entry("no-golden", true)), Verdict::Pending);

  let capture = out.path().join("main/idle.png");
  std::fs::create_dir_all(capture.parent().unwrap()).unwrap();
  std::fs::copy(golden_path("main", "idle"), &capture).unwrap();
  assert_eq!(judged(&entry("idle", false)), Verdict::Pass);
  assert_eq!(judged(&entry("idle", true)), Verdict::Pending);
  let mut short = entry("idle", false);
  short.faults.push(Fault {
    locale: "de".into(),
    what: "shortened".into(),
    rect: [0.0; 4],
  });
  assert!(matches!(judged(&short), Verdict::Fail(_)));

  let (width, height) = image::image_dimensions(&capture).unwrap();
  image(width, height, [0; 3]).save(&capture).unwrap();
  for pending in [false, true] {
    assert!(
      matches!(judged(&entry("idle", pending)), Verdict::Fail(why) if why.contains("% of pixels")),
      "pending: {pending}"
    );
  }
}

#[test]
fn a_size_mismatch_is_reported() {
  let error = compare(&image(406, 721, [0; 3]), &image(460, 824, [0; 3]), GOLDEN_LIMITS, &[]).unwrap_err();
  assert!(error.contains("(460, 824)"), "{error}");
}

#[test]
fn a_cut_is_accepted_only_at_the_top_and_the_bottom_of_a_scroll_area() {
  let area = |locale: &str| Scroll {
    locale: locale.into(),
    rect: [0.0, 52.0, 560.0, 500.0],
  };
  let clip = |mask: [f32; 4], sides: &[&str]| Clip {
    locale: "nl".into(),
    text: "Systeemvakpictogram".into(),
    rect: [0.0; 4],
    mask,
    sides: sides.iter().map(|s| (*s).to_owned()).collect(),
  };
  let areas = [area("en"), area("nl")];
  assert!(allowed(&clip([0.0, 52.0, 560.0, 500.0], &["bottom"]), &areas));
  assert!(allowed(&clip([20.0, 52.0, 200.0, 80.0], &["top"]), &areas));
  assert!(!allowed(&clip([20.0, 60.0, 200.0, 80.0], &["top"]), &areas));
  assert!(!allowed(&clip([0.0, 52.0, 560.0, 500.0], &["left"]), &areas));
  assert!(!allowed(&clip([0.0, 52.0, 560.0, 500.0], &["bottom", "right"]), &areas));
  assert!(!allowed(&clip([0.0, 600.0, 560.0, 100.0], &["bottom"]), &areas));
  assert!(!allowed(&clip([0.0, 52.0, 560.0, 500.0], &["bottom"]), &areas[..1]));
}
