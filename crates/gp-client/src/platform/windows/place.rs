//! The place of a window on the screen, which GPUI only sets when it opens one.

use std::ptr::null_mut;

use gpui_kit::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{
  GetWindowRect, IsIconic, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

/// See [`super::keep_on_screen`].
pub fn keep_on_screen(window: &Window, cx: &App) {
  let Ok(RawWindowHandle::Win32(handle)) = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else {
    return;
  };
  let window = handle.hwnd.get();
  // GPUI resizes a window on a later turn of the same queue.
  cx.spawn(async move |_| move_inside(window as HWND)).detach();
}

#[expect(unsafe_code, reason = "GetWindowRect, GetMonitorInfoW and SetWindowPos")]
fn move_inside(window: HWND) {
  let mut rect = RECT::default();
  let mut screen = MONITORINFO {
    cbSize: size_of::<MONITORINFO>() as u32,
    ..MONITORINFO::default()
  };
  // SAFETY: `rect` and `screen` are live locals, and `screen` says its size. A window that is gone makes the second
  // call fail. A minimized one is not on the screen.
  let known = unsafe {
    IsIconic(window) == 0
      && GetWindowRect(window, &raw mut rect) != 0
      && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &raw mut screen) != 0
  };
  let (left, top) = inside(rect, screen.rcWork);
  if known && (left, top) != (rect.left, rect.top) {
    // SAFETY: the call takes no pointers but the window, which it checks.
    unsafe {
      SetWindowPos(
        window,
        null_mut(),
        left,
        top,
        0,
        0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
      )
    };
  }
}

/// Where `window` goes to lie inside `area`. One that is larger starts at its top left corner.
fn inside(window: RECT, area: RECT) -> (i32, i32) {
  let place = |start: i32, end: i32, from: i32, to: i32| start.min(to - (end - start)).max(from);
  (
    place(window.left, window.right, area.left, area.right),
    place(window.top, window.bottom, area.top, area.bottom),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_window_that_grew_over_the_edge_comes_back() {
    let rect = |left, top, right, bottom| RECT {
      left,
      top,
      right,
      bottom,
    };
    let area = rect(0, 0, 1920, 1032);
    assert_eq!(inside(rect(700, 100, 1106, 821), area), (700, 100));
    assert_eq!(inside(rect(1600, 700, 2410, 1100), area), (1110, 632));
    assert_eq!(inside(rect(-20, -20, 400, 1200), area), (0, 0));
    // A screen left of the first one.
    assert_eq!(inside(rect(-300, 10, 100, 400), rect(-1366, 0, 0, 728)), (-400, 10));
  }
}
