//! Desktop specifics the toolkit does not cover.

#[cfg(windows)]
#[path = "windows/notify.rs"]
pub mod notify;
#[cfg(windows)]
#[path = "windows/place.rs"]
mod place;
#[cfg(unix)]
pub mod x11;

use gpui_kit::{App, Pixels, Size, Window};
#[cfg(unix)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Opens `url` in the browser; every URL the app opens goes through here. As in 1.6.1, only http and
/// https URLs open; anything else, such as `file:` or another app's scheme, is logged and dropped
/// (gpui-capabilities 8.2).
pub fn open_url(url: &str, cx: &App) {
  if is_web_url(url) {
    cx.open_url(url);
  } else {
    // Not the URL itself: another scheme's URL may carry a sign-in.
    tracing::warn!("a URL that is not http or https was not opened");
  }
}

fn is_web_url(url: &str) -> bool {
  ["https://", "http://"].iter().any(|scheme| {
    url
      .get(..scheme.len())
      .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
  })
}

/// Gives the window manager what the toolkit does not tell it of a new `window`: on X11 the hints of [`x11_hints`].
pub fn prepare(window: &Window, dialog: bool) {
  #[cfg(unix)]
  x11_hints(window, dialog);
  #[cfg(windows)]
  let _ = (window, dialog);
}

/// Brings `window` forward where it is; `false` where only a window that is opened anew comes forward, as on
/// Wayland (1.8).
pub fn activate(window: &Window) -> bool {
  #[cfg(unix)]
  return x11_activate(window);
  #[cfg(windows)]
  {
    // The windows of the tests have nothing to bring forward, as on Linux.
    if cfg!(test) {
      return false;
    }
    window.activate_window();
    true
  }
}

/// Gives an open `window` another size. It stays on its screen, and behind the windows that are before it, which the
/// window managers of Linux see to themselves.
pub fn resize(window: &mut Window, size: Size<Pixels>, cx: &App) {
  #[cfg(unix)]
  {
    let _ = cx;
    window.resize(size);
  }
  #[cfg(windows)]
  place::resize(window, size, cx);
}

/// The X11 id of `window`; `None` on Wayland and on the test platform.
#[cfg(unix)]
fn x11_window(window: &Window) -> Option<u32> {
  match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
    Ok(RawWindowHandle::Xcb(handle)) => Some(handle.window.get()),
    Ok(RawWindowHandle::Xlib(handle)) => u32::try_from(handle.window).ok(),
    _ => None,
  }
}

/// On X11, gives the window manager the hints 1.6.1's GTK windows gave it (1.8): no decorations of its
/// own, and with `dialog` the dialog type, so tiling window managers float the window. GPUI fixes the
/// size. Does nothing on Wayland.
#[cfg(unix)]
fn x11_hints(window: &Window, dialog: bool) {
  let Some(xid) = x11_window(window) else {
    return;
  };
  spawn("x11-hints", "the X11 window hints were not set", move || {
    x11::apply(xid, dialog)
  });
}

/// On X11, asks the window manager to bring `window` forward where it is, unminimized and focused.
/// Returns `false` on Wayland.
#[cfg(unix)]
fn x11_activate(window: &Window) -> bool {
  let Some(xid) = x11_window(window) else {
    return false;
  };
  spawn("x11-activate", "the X11 window was not activated", move || {
    x11::activate(xid)
  });
  true
}

/// Runs an X11 request on a thread of its own: it waits on the window manager and the X server.
#[cfg(unix)]
fn spawn(name: &str, failed: &'static str, job: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
  let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
    if let Err(e) = job() {
      tracing::warn!("{failed}: {e:#}");
    }
  });
  if let Err(e) = spawned {
    tracing::warn!("{failed}: {e}");
  }
}

#[cfg(test)]
mod tests {
  use super::is_web_url;

  #[test]
  fn only_http_and_https_urls_open() {
    for url in [
      "https://example.com/releases/tag/v2.0.0",
      "http://127.0.0.1:41823/9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d",
      "HTTPS://example.com/",
    ] {
      assert!(is_web_url(url), "{url}");
    }
    for url in [
      "file:///etc/passwd",
      "smb://host/share",
      "javascript:alert(1)",
      "mailto:help@example.com",
      "globalprotectcallback:cas-as=1",
      "httpx://example.com",
      " https://example.com",
      "https:/example.com",
      "",
    ] {
      assert!(!is_web_url(url), "{url}");
    }
  }
}
