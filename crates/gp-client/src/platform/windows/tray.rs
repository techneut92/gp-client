//! The tray on Windows, which has no icon yet: closing the main window quits (R27).

use gp_client_core::CoreHandle;
use gpui_kit::App;

pub(crate) fn start(core: CoreHandle, _cx: &mut App) {
  core.set_tray_online(false);
}
