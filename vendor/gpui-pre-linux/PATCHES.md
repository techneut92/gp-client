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

## The change

A window opened with `is_resizable: false` gets its size as both its minimum
and its maximum size, and on Wayland it keeps that size while it floats:

- Wayland: the window has an own size, the size it was opened at or last
  given by `PlatformWindow::resize`, in the coordinates of its bounds (the
  surface, client inset included). While the window floats (not maximized,
  fullscreen or tiled on any edge) a configure leaves it at its own size,
  whatever size the configure proposes, so it also returns to that size when
  it floats again. A maximized, fullscreen or tiled window takes the
  compositor's size, as in 0.3.16. The own size is kept apart from
  `window_bounds`, which follows the compositor while the window is tiled.
  The limits are `xdg_toplevel.set_min_size` and `set_max_size` with the
  window geometry of the own size: the surface without the client inset on
  edges that are not tiled, in the coordinates `set_window_geometry` takes.
  A configure size never reaches them. They are sent before the first
  commit and again when they change, on `PlatformWindow::resize` or with the
  next configure after a decoration mode switch or a new client inset,
  except while the window is maximized, fullscreen or tiled. A scale change
  leaves the own size, which is in logical pixels, and the limits as they
  are.
- X11: `min_size` and `max_size` of `WM_NORMAL_HINTS` in device pixels, the
  size of the X window, which includes a client inset. They are set before
  the window is mapped, and again before the `ConfigureWindow` of
  `PlatformWindow::resize`, because the window manager holds the window to
  its hints. A size the window manager sets leaves them as they are. The
  scale factor of a window does not change, and neither decorations nor the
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
on the compositor to obey them, and the size of a configure for a floating
window is a hint. COSMIC still proposes sizes while an edge of such a window
is dragged, and 0.3.16 applies the size of every configure to a floating
window. While the limits followed the geometry, as in the first version of
this change, each proposal became the window's new fixed size: a window
dragged a few pixels shorter stayed so.

The files:

- `src/linux/size_limits.rs`, new: `size_limits`, which decides the limits;
  `configured_size`, which decides the size a configure leaves a window at;
  and `SizeLimits`, which keeps what the limits are decided from and returns
  them only when they change. Its unit tests run in the workspace's
  `cargo test`: `crates/gp-client/src/windows.rs` includes this file under
  `cfg(test)`.
- `src/linux.rs`: declares the module.
- `src/linux/wayland/window.rs`: the minimum size moved from
  `WaylandSurfaceState::new` to `WaylandWindowState::new`, next to the
  maximum. `WaylandWindowState` keeps `own_size`, set there and in
  `PlatformWindow::resize`; the configure handler takes a floating window's
  size from `configured_size`; `update_size_limits` sends the limits of the
  own size and runs after each `set_geometry` of a toplevel;
  `window_geometry_of` is the geometry both `set_geometry` calls send.
- `src/linux/x11/window.rs`: `set_size_hints` writes `WM_NORMAL_HINTS`, at
  creation and in `PlatformWindow::resize`.

Each changed file starts with a line saying it was modified for GP Client.
The code is formatted as the published crate, with rustfmt's defaults for
edition 2024. The workspace's `rustfmt.toml` is found first from here, so
pass an empty config:
`rustfmt --edition 2024 --config-path <dir with an empty rustfmt.toml> src/gpui_linux.rs`.

## Dropping this copy

The same change, written against `crates/gpui_platform_linux` of
zed-industries/gpui, is to be offered upstream. Once a `gpui-pre` release
that GP Client can use holds a window that is not resizable at its size on
Linux:

1. Move `gpui-pre`, `gpui-pre-platform` and, if needed, `gpui-kit` to that
   release in the root `Cargo.toml`.
2. Remove the `[patch.crates-io]` entry and this directory, and the
   `size_limits` module that `crates/gp-client/src/windows.rs` includes from
   here.
3. Update `Cargo.lock` and run `packaging/flatpak/cargo-sources.sh`.
4. Check headless that the main window still sends `set_min_size` and
   `set_max_size` with its size under `WAYLAND_DEBUG=client`, that it keeps
   its size when a configure proposes another one while it floats (weston's
   `lua-shell.so` can send one with `surface:set_state_normal(width,
   height)`), and that `WM_NORMAL_HINTS` has the same minimum and maximum
   under Xvfb.

Moving `gpui-pre` to another version while this copy is here needs the
matching `gpui-pre-linux` vendored the same way and the change applied
again: cargo only warns that the patch was not used when the versions no
longer match.
