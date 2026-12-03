//! The X11 hints of our windows, and bringing one forward. GPUI maps a window before the root view
//! exists, and a window manager decides on floating and its frame from `_NET_WM_WINDOW_TYPE`,
//! `WM_NORMAL_HINTS` and `_MOTIF_WM_HINTS` on `MapRequest`, so the window is withdrawn, given its hints
//! and mapped again (ICCCM 4.1.4). GPUI's own size hints allow any size up to the texture limit,
//! `WindowKind::Dialog` also sets MODAL, and on a window manager without `_GTK_FRAME_EXTENTS` GPUI
//! turns client decorations into the window manager's frame, so none of those is used.

use std::time::{Duration, Instant};

use anyhow::Context as _;
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
  AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, EventMask, MapState, PropMode,
  UNMAP_NOTIFY_EVENT, UnmapNotifyEvent, Window,
};
use x11rb::wrapper::ConnectionExt as _;

/// How long GPUI may take to map the new window, and the window manager to withdraw it.
const MAP_WAIT: Duration = Duration::from_millis(500);
const WITHDRAW_WAIT: Duration = Duration::from_millis(200);
/// How long the X server may take to report its time.
const TIME_WAIT: Duration = Duration::from_millis(200);

/// `_MOTIF_WM_HINTS` with only the decorations field set, to none: 1.6.1's GTK windows had no frame
/// of the window manager's (1.8).
const NO_DECORATIONS: [u32; 5] = [1 << 1, 0, 0, 0, 0];

/// The EWMH source indication of a pager or tray, whose activation window managers carry out; KWin's
/// focus-stealing prevention refuses GPUI's own request, which names the application as the source
/// and carries no time.
const SOURCE_PAGER: u32 = 2;

#[derive(Debug, Clone, Copy)]
pub struct Hints {
  /// The window's size in device pixels, both its minimum and its maximum, as 1.6.1's GTK windows.
  pub size: (i32, i32),
  /// `_NET_WM_WINDOW_TYPE_DIALOG`, which 1.6.1 set on the main window only.
  pub dialog: bool,
}

/// Applies `hints` to `window` on its own connection to `$DISPLAY`.
pub fn apply(window: Window, hints: Hints) -> anyhow::Result<()> {
  let (conn, screen) = x11rb::connect(None).context("connecting to the X server")?;
  let root = conn.setup().roots.get(screen).context("no such screen")?.root;
  // Withdrawn before GPUI's own map request lands, the window would be mapped again without them.
  let mapped = poll(MAP_WAIT, || {
    Ok(conn.get_window_attributes(window)?.reply()?.map_state != MapState::UNMAPPED)
  })?;
  anyhow::ensure!(mapped, "the window was not mapped within {MAP_WAIT:?}");
  remap(&conn, root, window, hints, WITHDRAW_WAIT)
}

/// Brings `window` forward on its own connection to `$DISPLAY`.
pub fn activate(window: Window) -> anyhow::Result<()> {
  let (conn, screen) = x11rb::connect(None).context("connecting to the X server")?;
  let root = conn.setup().roots.get(screen).context("no such screen")?.root;
  request_activation(&conn, root, window, TIME_WAIT)
}

/// Sends `_NET_ACTIVE_WINDOW` for `window` as a pager does, with the server's current time.
pub fn request_activation(conn: &impl Connection, root: Window, window: Window, wait: Duration) -> anyhow::Result<()> {
  let time = server_time(conn, window, wait)?;
  let active = atom(conn, b"_NET_ACTIVE_WINDOW")?;
  let request = ClientMessageEvent::new(32, window, active, [SOURCE_PAGER, time, 0, 0, 0]);
  let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
  conn.send_event(false, root, mask, request)?;
  conn.flush()?;
  Ok(())
}

/// The X server's time, from the `PropertyNotify` of an empty append to a property of `window`, as GTK
/// reads it. The event mask is this connection's own, so GPUI's events stay as they are.
fn server_time(conn: &impl Connection, window: Window, wait: Duration) -> anyhow::Result<u32> {
  let stamp = atom(conn, b"_GP_CLIENT_TIMESTAMP")?;
  let events = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
  conn.change_window_attributes(window, &events)?;
  conn.change_property8(PropMode::APPEND, window, stamp, AtomEnum::STRING, &[])?;
  conn.flush()?;
  let mut time = None;
  poll(wait, || {
    while let Some(event) = conn.poll_for_event()? {
      if let Event::PropertyNotify(e) = event
        && e.window == window
        && e.atom == stamp
      {
        time = Some(e.time);
      }
    }
    Ok(time.is_some())
  })?;
  time.with_context(|| format!("the X server sent no time within {wait:?}"))
}

/// Calls `done` every 10 ms until it holds or `wait` has passed; returns whether it held.
fn poll(wait: Duration, mut done: impl FnMut() -> anyhow::Result<bool>) -> anyhow::Result<bool> {
  let deadline = Instant::now() + wait;
  loop {
    if done()? {
      return Ok(true);
    }
    if Instant::now() >= deadline {
      return Ok(false);
    }
    std::thread::sleep(Duration::from_millis(10));
  }
}

fn atom(conn: &impl Connection, name: &[u8]) -> anyhow::Result<u32> {
  Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

/// Withdraws `window`, waits up to `wait` for the window manager to drop `WM_STATE` (or mark it
/// Withdrawn), sets `hints` and no decorations, and maps the window again.
pub fn remap(conn: &impl Connection, root: Window, window: Window, hints: Hints, wait: Duration) -> anyhow::Result<()> {
  let wm_state = atom(conn, b"WM_STATE")?;

  conn.unmap_window(window)?;
  let unmap = UnmapNotifyEvent {
    response_type: UNMAP_NOTIFY_EVENT,
    sequence: 0,
    event: root,
    window,
    from_configure: false,
  };
  let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
  conn.send_event(false, root, mask, unmap)?;
  conn.flush()?;

  // A window manager that never withdraws still reads the new hints on the next map request.
  poll(wait, || {
    let state = conn
      .get_property(false, window, wm_state, AtomEnum::ANY, 0, 1)?
      .reply()?;
    Ok(state.value32().and_then(|mut v| v.next()).is_none_or(|s| s == 0))
  })?;

  let mut size = WmSizeHints::new();
  size.min_size = Some(hints.size);
  size.max_size = Some(hints.size);
  size.set_normal_hints(conn, window)?;
  let motif = atom(conn, b"_MOTIF_WM_HINTS")?;
  conn.change_property32(PropMode::REPLACE, window, motif, motif, &NO_DECORATIONS)?;
  if hints.dialog {
    let window_type = atom(conn, b"_NET_WM_WINDOW_TYPE")?;
    let dialog = atom(conn, b"_NET_WM_WINDOW_TYPE_DIALOG")?;
    conn.change_property32(PropMode::REPLACE, window, window_type, AtomEnum::ATOM, &[dialog])?;
  }
  conn.map_window(window)?;
  conn.flush()?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use x11rb::COPY_DEPTH_FROM_PARENT;
  use x11rb::protocol::xproto::{CreateWindowAux, WindowClass};

  use super::*;

  fn mapped_window(conn: &impl Connection, root: Window) -> Window {
    let window = conn.generate_id().unwrap();
    let class = WindowClass::INPUT_OUTPUT;
    let aux = CreateWindowAux::new();
    conn
      .create_window(COPY_DEPTH_FROM_PARENT, window, root, 0, 0, 46, 82, 0, class, 0, &aux)
      .unwrap();
    conn.map_window(window).unwrap();
    conn.flush().unwrap();
    window
  }

  fn property(conn: &impl Connection, window: Window, name: &[u8]) -> Vec<u32> {
    let property = atom(conn, name).unwrap();
    let reply = conn
      .get_property(false, window, property, AtomEnum::ANY, 0, 8)
      .unwrap()
      .reply()
      .unwrap();
    reply.value32().map(Iterator::collect).unwrap_or_default()
  }

  #[test]
  #[ignore = "needs a headless X server: xvfb-run -a with WAYLAND_DISPLAY unset"]
  fn a_mapped_window_comes_back_mapped_at_a_fixed_size_and_only_the_main_one_as_a_dialog() {
    let (conn, screen) = x11rb::connect(None).expect("an X server");
    let root = conn.setup().roots[screen].root;
    let dialog = atom(&conn, b"_NET_WM_WINDOW_TYPE_DIALOG").unwrap();
    let wait = Duration::from_millis(50);
    for (is_dialog, size) in [(true, (920, 1644)), (false, (560, 620))] {
      let window = mapped_window(&conn, root);
      let hints = Hints {
        size,
        dialog: is_dialog,
      };

      remap(&conn, root, window, hints, wait).unwrap();

      let want: &[u32] = if is_dialog { &[dialog] } else { &[] };
      assert_eq!(property(&conn, window, b"_NET_WM_WINDOW_TYPE"), want);
      assert_eq!(property(&conn, window, b"_MOTIF_WM_HINTS"), [2, 0, 0, 0, 0]);
      let normal = WmSizeHints::get_normal_hints(&conn, window)
        .unwrap()
        .reply()
        .unwrap()
        .expect("WM_NORMAL_HINTS is set");
      assert_eq!((normal.min_size, normal.max_size), (Some(size), Some(size)));
      let attributes = conn.get_window_attributes(window).unwrap().reply().unwrap();
      assert_eq!(attributes.map_state, MapState::VIEWABLE);
    }
  }

  #[test]
  #[ignore = "needs a headless X server: xvfb-run -a with WAYLAND_DISPLAY unset"]
  fn an_activation_reaches_the_window_manager_as_a_pager_request_with_the_server_time() {
    let (conn, screen) = x11rb::connect(None).expect("an X server");
    let root = conn.setup().roots[screen].root;
    let window = mapped_window(&conn, root);
    let (wm, _) = x11rb::connect(None).expect("an X server");
    let notify = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    wm.change_window_attributes(root, &notify).unwrap();
    wm.flush().unwrap();
    let active = atom(&wm, b"_NET_ACTIVE_WINDOW").unwrap();

    request_activation(&conn, root, window, Duration::from_secs(2)).unwrap();

    let mut request = None;
    poll(Duration::from_secs(2), || {
      while let Some(event) = wm.poll_for_event()? {
        if let Event::ClientMessage(e) = event
          && e.window == window
          && e.type_ == active
        {
          request = Some(e.data.as_data32());
        }
      }
      Ok(request.is_some())
    })
    .unwrap();
    let [source, time, ..] = request.expect("the window manager got the request");
    assert_eq!(source, 2);
    assert_ne!(time, 0, "CurrentTime");
  }
}
