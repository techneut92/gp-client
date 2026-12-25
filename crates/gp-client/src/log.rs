//! Where the log goes: to standard output, and in a release build for Windows, which has no console, to a
//! file.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::Mutex;

use gp_client_core::paths;
use tracing_subscriber::EnvFilter;

/// A start puts a log that is larger aside and begins a new one.
const LIMIT: u64 = 5 << 20;

pub(crate) fn start() {
  let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
  let log = tracing_subscriber::fmt().with_env_filter(filter);
  let file = if cfg!(all(windows, not(debug_assertions))) {
    paths::log_file().and_then(|path| open(&path, LIMIT).ok())
  } else {
    None
  };
  match file {
    Some(file) => {
      log.with_ansi(false).with_writer(Mutex::new(file)).init();
      // Standard error goes nowhere either.
      std::panic::set_hook(Box::new(|panic| tracing::error!("{panic}")));
    }
    None => log.init(),
  }
}

/// Appends, because a second start writes to the same file.
fn open(path: &Path, limit: u64) -> io::Result<File> {
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir)?;
  }
  if std::fs::metadata(path).is_ok_and(|file| file.len() > limit) {
    let _ = std::fs::rename(path, path.with_extension("log.1"));
  }
  OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
  use std::io::Write as _;

  use super::*;

  #[test]
  fn a_start_appends_and_puts_a_large_log_aside() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("logs/gp-client.log");
    let read = |name: &str| std::fs::read_to_string(dir.path().join("logs").join(name)).unwrap_or_default();
    for line in ["one ", "two "] {
      open(&path, 8)
        .expect("the log")
        .write_all(line.as_bytes())
        .expect("a line");
    }
    assert_eq!(read("gp-client.log"), "one two ");
    let mut running = open(&path, 8).expect("the log");
    running.write_all(b"three").expect("a line");
    open(&path, 8).expect("a new log").write_all(b"four").expect("a line");
    assert_eq!(
      (read("gp-client.log.1"), read("gp-client.log")),
      ("one two three".into(), "four".into())
    );
    running.write_all(b", still").expect("the first start keeps its file");
    assert_eq!(read("gp-client.log.1"), "one two three, still");
  }
}
