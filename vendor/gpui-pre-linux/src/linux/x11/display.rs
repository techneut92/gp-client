// Modified for GP Client, see PATCHES.md.

use anyhow::Context as _;
use uuid::Uuid;
use x11rb::{
    connection::Connection as _,
    protocol::{
        randr::ConnectionExt as _,
        xproto::{AtomEnum, ConnectionExt as _, Window},
    },
    xcb_ffi::XCBConnection,
};

use gpui::{
    Bounds, DevicePixels, DisplayId, Pixels, PlatformDisplay, Size, bounds, point, px, size,
};

use super::XcbAtoms;

#[derive(Debug)]
pub(crate) struct X11Display {
    x_screen_index: usize,
    bounds: Bounds<Pixels>,
    visible_bounds: Bounds<Pixels>,
    uuid: Uuid,
}

impl X11Display {
    pub(crate) fn new(
        xcb: &XCBConnection,
        atoms: &XcbAtoms,
        scale_factor: f32,
        x_screen_index: usize,
    ) -> anyhow::Result<Self> {
        let screen = xcb
            .setup()
            .roots
            .get(x_screen_index)
            .with_context(|| format!("No screen found with index {x_screen_index}"))?;
        let bounds = Bounds {
            origin: Default::default(),
            size: Size {
                width: px(screen.width_in_pixels as f32 / scale_factor),
                height: px(screen.height_in_pixels as f32 / scale_factor),
            },
        };
        let visible_bounds =
            room(xcb, atoms, screen.root).map_or(bounds, |room| room.to_pixels(scale_factor));
        Ok(Self {
            x_screen_index,
            bounds,
            visible_bounds,
            uuid: Uuid::from_bytes([0; 16]),
        })
    }
}

/// The part of the first monitor that is no larger than what the window manager leaves of any
/// monitor: an X screen spans them all, so a window of this size fits wherever it is moved. `None`
/// when neither the X server nor the window manager tells.
fn room(xcb: &XCBConnection, atoms: &XcbAtoms, root: Window) -> Option<Bounds<DevicePixels>> {
    let area = |x: i32, y: i32, width: i32, height: i32| {
        bounds(
            point(DevicePixels(x), DevicePixels(y)),
            size(DevicePixels(width), DevicePixels(height)),
        )
    };
    let work_area = xcb
        .get_property(false, root, atoms._NET_WORKAREA, AtomEnum::CARDINAL, 0, 4)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| {
            let values: Vec<i32> = reply.value32()?.map(|value| value as i32).collect();
            let [x, y, width, height] = values[..] else {
                return None;
            };
            Some(area(x, y, width, height))
        });
    let monitors = xcb
        .randr_get_monitors(root, true)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.monitors)
        .unwrap_or_default();
    monitors
        .iter()
        .map(|monitor| {
            let monitor = area(
                monitor.x.into(),
                monitor.y.into(),
                monitor.width.into(),
                monitor.height.into(),
            );
            work_area.map_or(monitor, |work_area| monitor.intersect(&work_area))
        })
        .filter(|free| free.size.width.0 > 0 && free.size.height.0 > 0)
        .reduce(|first, free| Bounds::new(first.origin, first.size.min(&free.size)))
        .or(work_area)
}

impl PlatformDisplay for X11Display {
    // An X screen spans every monitor, so it has no single refresh rate.
    fn refresh_interval(&self) -> Option<std::time::Duration> {
        None
    }

    fn id(&self) -> DisplayId {
        DisplayId::new(self.x_screen_index as u64)
    }

    fn uuid(&self) -> anyhow::Result<Uuid> {
        Ok(self.uuid)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    fn visible_bounds(&self) -> Bounds<Pixels> {
        self.visible_bounds
    }
}
