# gpui-pre-linux 0.3.16, modified for GP Client

## Origin

This directory is `gpui-pre-linux` 0.3.16 as published on crates.io, the
`.crate` with sha256
`19d6edadbc622a7421c08ba17b2b75a6dcc8a31947f9ec34dca5aeb96ce8d662`, the
checksum `Cargo.lock` had for it. The crate is a snapshot of Zed's
`gpui_linux` crate at zed-industries/zed@344bcda
(`344bcda06a42124147911e689684d48a8853ef6b`, see `[package.metadata.gpui-pre]`
in `Cargo.toml`). It is under the Apache License 2.0, in `LICENSE-APACHE`.
`Cargo.toml` is the manifest cargo normalized for publishing,
`Cargo.toml.orig` the original; both, `Cargo.lock` and `LICENSE-APACHE` are
unchanged.

The workspace uses it through `[patch.crates-io]` in the root `Cargo.toml`.
It is no workspace member, so the workspace's lints, `cargo fmt` and
`--all-features` builds do not reach it.

## The changes

### A window that is not resizable keeps its size

A window opened with `is_resizable: false` gets its size as both its minimum
and its maximum size, and on Wayland it keeps that size unless it is
maximized or fullscreen:

- Wayland: the window has an own size, its window geometry size: the size it
  was opened at or last given by `PlatformWindow::resize`, without the
  client inset on edges that are not tiled. Unless the window is maximized
  or fullscreen, a configure leaves it at its own size whatever size the
  configure proposes, also when the configure reports edges as tiled, so it
  also returns to that size after a maximize. The surface is the own size
  with the client inset on each edge that is not tiled, so a decoration mode
  switch or a new client inset changes the surface and leaves the window
  geometry as it is. A maximized or fullscreen window takes the compositor's
  size, as in 0.3.16, and `PlatformWindow::resize` then only changes the own
  size it goes back to. The own size is kept apart from `window_bounds`, which
  follows the compositor. The limits are `xdg_toplevel.set_min_size` and
  `set_max_size` with the own size, in the coordinates
  `set_window_geometry` takes; a configure size never reaches them. They are
  sent before the first commit and again when the own size changes, on
  `PlatformWindow::resize`, or, while the window is maximized or fullscreen,
  with the first configure after it. A scale change leaves the own size,
  which is in logical pixels, and the limits as they are.
- X11: `min_size` and `max_size` of `WM_NORMAL_HINTS` in device pixels, the
  size of the X window, which includes a client inset. They are set before
  the window is mapped, and again before the `ConfigureWindow` of
  `PlatformWindow::resize`, because the window manager holds the window to
  its hints. While the window is maximized or fullscreen they are all that
  `PlatformWindow::resize` changes. A size the window manager sets leaves them
  as they are. The scale factor of a window does not change, and neither decorations nor the
  client inset change the size of the X window.

A resizable window, a popup and a layer surface take the size a configure
gives them, as in 0.3.16. A resizable window keeps the limits of 0.3.16:
`window_min_size` as the minimum and the GPU's maximum texture size as the
maximum, sent once when the window is created. On X11 that minimum stays in
logical pixels, as in 0.3.16.

Why: 0.3.16 ignores `is_resizable` on Linux. It always sends the maximum
texture size as the maximum size, so GP Client's windows, which are not
resizable, could be enlarged, and COSMIC, which floats a window whose
minimum size equals its maximum size (cosmic-comp
`src/shell/layout/mod.rs`, `is_dialog`), tiled them. GP Client 1.6.1, a GTK
app with windows that are not resizable, floated on its own. Zed's current
code, `crates/gpui_platform_linux` in zed-industries/gpui, still does the
same.

The limits alone do not hold the size. xdg-shell says a client must not rely
on the compositor to obey them and calls the size of a configure a hint, and
its tiled states only tell a client to leave out decorations on those edges.
0.3.16 applies the size of every configure; an earlier version of this copy
also took a window tiled on any edge as one the compositor sizes. cosmic-comp
1.12 reports every floating window as tiled on all four edges while
`clip_floating_windows` is on, as it is by default
(`src/shell/element/window.rs`, `CosmicWindow::new` and `set_tiled`), so there
the tiled states say nothing about tiling. GTK 4
constrains every configure size of a window that is not resizable to its
limits, whatever its state (`gdk/wayland/gdktoplevel-wayland.c`). winit's
open rust-windowing/winit#4847 lets the app's own size request apply to a
window that is not resizable while it is tiled but not maximized or
fullscreen; it still takes the size of every configure.

A window also asks for its decorations before its first commit. In 0.3.16 the
request comes from GPUI right after that commit, so the first configure goes by
the default of the compositor. In cosmic-comp 1.12 that is a title bar of its
own: it adds the 36 pixels of it to the height of the window, keeps that size
when the window turns out to have none, and a drag then takes the window for one
that changes its size and puts it in a wrong place (`src/shell/mod.rs`,
`move_request`). The request says what the window starts with, client-side
decorations; the one of GPUI still follows.

### What a screen has room for

`PlatformDisplay::visible_bounds` says how large a window can be beside the
panels, and `PlatformDisplay::bounds` is right with a fractional scale:

- Wayland: the size of an output is the logical size of xdg-output, when the
  compositor has it. 0.3.16 divides the pixels of the mode by the whole number
  of `wl_output.scale`, which is 2 for a scale of 125 %, and leaves out a
  rotation. The room is the size of `xdg_toplevel.configure_bounds`, which a
  compositor sends before the configure it belongs to; 0.3.16 ignores it. A
  new one is reported as a move of the window, before the size of the same
  configure, so that the app can take another size first. It is forgotten when
  the window goes to another output, because a compositor need not send it
  again, and without one the room is the whole output. Only the size of
  `visible_bounds` says something: the protocol does not tell where on the
  output the room is. Several windows on one output give it the smallest of
  their rooms.
- X11: an X screen spans all monitors. The room is the smallest width and the
  smallest height that `_NET_WORKAREA` leaves of any monitor of RandR 1.5, at
  the place of the first one, so a window of that size fits wherever it is
  moved. It is read anew each time the app asks for a display. `bounds` is the
  whole X screen, as in 0.3.16.

Why: the user of GP Client chooses the size of its interface. The windows
cannot be resized by hand, so the app has to know which size still fits, or
the button to connect ends below the edge of the screen.

### The files

- `src/linux/size_limits.rs`, new: `size_limits`, which decides the limits;
  `Placement`, the states of a configure and the client inset, with what
  counts as sized by the compositor and the surface and geometry sizes;
  `configured_size`, which decides the size a configure leaves a window at;
  and `SizeLimits`, which keeps what the limits are decided from and returns
  them only when they change and the window is not maximized or fullscreen.
  Its unit tests run in the workspace's `cargo test`:
  `crates/gp-client/src/windows.rs` includes this file under `cfg(test)`.
- `src/linux.rs`: declares the module.
- `src/linux/wayland/client.rs`: binds `zxdg_output_manager_v1` and keeps the
  logical size with the output; `finish_output` takes over an output after
  the `done` of either protocol; `Output::display` makes the display that
  `displays` and `PlatformWindow::display` both return.
- `src/linux/wayland/display.rs`: `room` and `visible_bounds`.
- `src/linux/wayland/window.rs`: the minimum size moved from
  `WaylandSurfaceState::new` to `WaylandWindowState::new`, next to the
  maximum. `WaylandWindowState` keeps `own_size`, set there and in
  `PlatformWindow::resize`; the configure handler takes the size of every
  configure from one `configured_size` call, which replaces
  `compute_outer_size`; `update_size_limits` sends the limits of the own
  size and runs after each `set_geometry` of a toplevel;
  `window_geometry_of` is the geometry both `set_geometry` calls send; and
  `WaylandWindow::new` asks for the decorations before the first commit.
  `room` keeps the bounds of the last configure, `room_on` gives them to
  `displays`, and `report_moved` is the callback that was called in one place.
- `src/linux/x11/window.rs`: `set_size_hints` writes `WM_NORMAL_HINTS`, at
  creation and in `PlatformWindow::resize`. The atom `_NET_WORKAREA`.
- `src/linux/x11/display.rs`: `room` and `visible_bounds`.
- `src/linux/x11/client.rs`: gives the atoms to `X11Display::new`.

Each changed file starts with a line saying it was modified for GP Client.
The code is formatted as the published crate, with rustfmt's defaults for
edition 2024. The workspace's `rustfmt.toml` is found first from here, so
pass an empty config:
`rustfmt --edition 2024 --config-path <dir with an empty rustfmt.toml> src/gpui_linux.rs`.

## Dropping this copy

The same change, written against `crates/gpui_platform_linux` of
zed-industries/gpui, is to be offered upstream. Once a `gpui-pre` release
that GP Client can use holds a window that is not resizable at its size on
Linux, asks for its decorations before its first commit, and has a
`visible_bounds` that says what a screen has room for:

1. Move `gpui-pre`, `gpui-pre-platform` and, if needed, `gpui-kit` to that
   release in the root `Cargo.toml`.
2. Remove the `[patch.crates-io]` entry and this directory, and the
   `size_limits` module that `crates/gp-client/src/windows.rs` includes from
   here.
3. Update `Cargo.lock` and run `packaging/flatpak/cargo-sources.sh`.
4. Check headless that the main window still sends `set_min_size` and
   `set_max_size` with its size under `WAYLAND_DEBUG=client`, that it keeps
   its size when a configure that is not maximized or fullscreen proposes
   another one, also with all four tiled states (weston's `lua-shell.so` can
   send one with `surface:set_state_normal(width, height)`; a Wayland proxy
   can add the tiled states, as cosmic-comp does), that `set_mode` of the
   decoration comes before the first `wl_surface.commit`, and that
   `WM_NORMAL_HINTS` has the same minimum and maximum under Xvfb. With 200 %
   as the size of the interface, check that the main window is no higher than
   the bounds of the configure on Wayland and than `_NET_WORKAREA` on X11, and
   that Ctrl with 0 gives it its usual size there.

Moving `gpui-pre` to another version while this copy is here needs the
matching `gpui-pre-linux` vendored the same way and the change applied
again: cargo only warns that the patch was not used when the versions no
longer match.
