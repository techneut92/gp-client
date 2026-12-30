//! The size of an open window. GPUI's own way puts the window before all others and gives it the keyboard, so with two
//! windows open the one of the settings could end behind the other.

use std::ptr::null_mut;

use gpui_kit::{App, DevicePixels, Pixels, Size, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{
  GetClientRect, GetWindowRect, IsIconic, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
};

/// See [`super::resize`].
pub fn resize(window: &mut Window, size: Size<Pixels>, cx: &App) {
  let handle = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw());
  let Ok(RawWindowHandle::Win32(handle)) = handle else {
    // One of a test.
    window.resize(size);
    return;
  };
  let size = size.to_device_pixels(window.scale_factor());
  let window = handle.hwnd.get();
  // Windows reports the new size to GPUI at once, which must not be busy with the window then.
  cx.spawn(async move |_| set_size(window as HWND, size)).detach();
}

#[expect(
  unsafe_code,
  reason = "GetWindowRect, GetClientRect, GetMonitorInfoW and SetWindowPos"
)]
fn set_size(window: HWND, size: Size<DevicePixels>) {
  let (mut outer, mut content) = (RECT::default(), RECT::default());
  let mut screen = MONITORINFO {
    cbSize: size_of::<MONITORINFO>() as u32,
    ..MONITORINFO::default()
  };
  // SAFETY: the three are live locals, and `screen` says its size. A window that is gone makes the second call fail. A
  // minimized one has no place on the screen, and gets its size when it is back.
  let known = unsafe {
    IsIconic(window) == 0
      && GetWindowRect(window, &raw mut outer) != 0
      && GetClientRect(window, &raw mut content) != 0
      && GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &raw mut screen) != 0
  };
  if !known {
    return;
  }
  let outer = resized(outer, content, size);
  let (left, top) = inside(outer, screen.rcWork);
  let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
  // SAFETY: the call takes no pointers but the window, which it checks.
  unsafe {
    SetWindowPos(
      window,
      null_mut(),
      left,
      top,
      width,
      height,
      SWP_NOZORDER | SWP_NOACTIVATE,
    )
  };
}

/// `window` with room for `size` in place of `content`, which starts at zero, and the same frame around it.
fn resized(window: RECT, content: RECT, size: Size<DevicePixels>) -> RECT {
  RECT {
    right: window.right + size.width.0 - content.right,
    bottom: window.bottom + size.height.0 - content.bottom,
    ..window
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

  fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
      left,
      top,
      right,
      bottom,
    }
  }

  #[test]
  fn the_frame_stays_around_a_window_that_gets_another_size() {
    let size = |width, height| Size {
      width: DevicePixels(width),
      height: DevicePixels(height),
    };
    let sides = |window: RECT| (window.left, window.top, window.right, window.bottom);
    let (window, content) = (rect(100, 50, 522, 779), rect(0, 0, 406, 721));
    assert_eq!(sides(resized(window, content, size(812, 1442))), (100, 50, 928, 1500));
    assert_eq!(sides(resized(window, content, size(325, 577))), (100, 50, 441, 635));
  }

  #[test]
  fn a_window_that_grew_over_the_edge_comes_back() {
    let area = rect(0, 0, 1920, 1032);
    assert_eq!(inside(rect(700, 100, 1106, 821), area), (700, 100));
    assert_eq!(inside(rect(1600, 700, 2410, 1100), area), (1110, 632));
    assert_eq!(inside(rect(-20, -20, 400, 1200), area), (0, 0));
    // A screen left of the first one.
    assert_eq!(inside(rect(-300, 10, 100, 400), rect(-1366, 0, 0, 728)), (-400, 10));
  }
}
