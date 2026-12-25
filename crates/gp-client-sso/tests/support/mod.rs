#[cfg_attr(windows, path = "windows.rs")]
pub mod desktop;
pub mod helper;
#[cfg(target_os = "linux")]
pub mod network;
#[cfg(target_os = "linux")]
pub mod process;
pub mod proxy;
pub mod server;

#[cfg(windows)]
pub use desktop as process;

use std::sync::{Condvar, Mutex, PoisonError};

/// How many tests may show a window at a time. On Linux one: each WebKit run takes a few hundred MiB, and time to draw.
/// With four on Windows, WebView2 was now and then too slow on GitHub for the times that the tests allow.
const AT_ONCE: usize = if cfg!(windows) { 2 } else { 1 };

static RUNNING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

pub struct Turn;

/// Waits for a turn, which ends with the value.
pub fn gui() -> Turn {
  let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
  let running = ENDED.wait_while(running, |running| *running == AT_ONCE);
  *running.unwrap_or_else(PoisonError::into_inner) += 1;
  Turn
}

impl Drop for Turn {
  fn drop(&mut self) {
    *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
    ENDED.notify_one();
  }
}

/// `text` in base64, as a callback and a data address carry it.
pub fn base64(text: &str) -> String {
  use base64::Engine;
  base64::engine::general_purpose::STANDARD.encode(text)
}
