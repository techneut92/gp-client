//! The file chooser (1.10): the desktop portal's OpenFile with a translated title, parented to the
//! window through its raw handle. GPUI's own prompt has a fixed English title.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;

use ashpd::WindowIdentifier;
use ashpd::desktop::ResponseError;
use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
use gpui_kit::{App, SharedString, Task, Window};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

/// One entry of the dialog's file type list: a label and its glob patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
  pub label: SharedString,
  pub patterns: Vec<SharedString>,
}

/// Asks for one file. `Ok(None)` when the user cancels.
pub fn open_file(
  window: &Window,
  title: impl Into<SharedString>,
  filters: Vec<Filter>,
  cx: &App,
) -> Task<anyhow::Result<Option<PathBuf>>> {
  let raw_window = HasWindowHandle::window_handle(window)
    .ok()
    .map(|handle| handle.as_raw());
  let raw_display = HasDisplayHandle::display_handle(window)
    .ok()
    .map(|handle| handle.as_raw());
  let title: SharedString = title.into();
  cx.spawn(async move |_| {
    let identifier = match raw_window {
      Some(raw) => WindowIdentifier::from_raw_handle(&raw, raw_display.as_ref()).await,
      None => None,
    };
    let request = filters.iter().fold(
      SelectedFiles::open_file()
        .identifier(identifier)
        .title(title.as_ref())
        .modal(true)
        .multiple(false),
      |request, filter| {
        let file_filter = filter
          .patterns
          .iter()
          .fold(FileFilter::new(&filter.label), |f, pattern| f.glob(pattern));
        request.filter(file_filter)
      },
    );
    match request.send().await.and_then(|request| request.response()) {
      Ok(files) => Ok(files.uris().first().and_then(|uri| path_of(uri.as_str()))),
      Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
      Err(error) => Err(error.into()),
    }
  })
}

/// The local path of a `file://` URI, percent-decoded; `None` for anything else.
pub fn path_of(uri: &str) -> Option<PathBuf> {
  let rest = uri.strip_prefix("file://")?;
  let path = rest.strip_prefix("localhost").unwrap_or(rest);
  if !path.starts_with('/') {
    return None;
  }
  let bytes = path.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    if bytes[i] == b'%' {
      let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
      out.push(u8::from_str_radix(hex, 16).ok()?);
      i += 3;
    } else {
      out.push(bytes[i]);
      i += 1;
    }
  }
  Some(PathBuf::from(OsString::from_vec(out)))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn portal_uris_become_local_paths() {
    assert_eq!(
      path_of("file:///home/u/cert.p12"),
      Some(PathBuf::from("/home/u/cert.p12"))
    );
    assert_eq!(
      path_of("file:///home/u/My%20Certs/c%C3%BB.pem"),
      Some(PathBuf::from("/home/u/My Certs/cû.pem"))
    );
    assert_eq!(path_of("file://localhost/tmp/a"), Some(PathBuf::from("/tmp/a")));
    assert_eq!(path_of("https://example.com/a"), None);
    assert_eq!(path_of("file://host/a"), None);
    assert_eq!(path_of("file:///a%2"), None);
  }
}
