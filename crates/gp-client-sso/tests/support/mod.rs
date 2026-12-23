pub mod desktop;
pub mod helper;
pub mod network;
pub mod proxy;
pub mod server;

use std::sync::{Mutex, MutexGuard};

static GUI: Mutex<()> = Mutex::new(());

/// One helper window at a time: each WebKit run takes a few hundred MiB.
pub fn gui() -> MutexGuard<'static, ()> {
  GUI.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
