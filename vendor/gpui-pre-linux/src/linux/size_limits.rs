// Modified for GP Client: this file is new, see PATCHES.md.

//! The minimum and maximum size a window asks the window manager for, and the size a configure
//! leaves it at. A window that is not resizable gets its size as both limits, which tiling window
//! managers read as a window to float, and keeps that size unless it is maximized or fullscreen.

/// A width and height in the units the window manager compares them in: window geometry
/// coordinates on Wayland, device pixels on X11.
pub(crate) type Extent = (i32, i32);

/// The size limits of a window at `size`, as `(min, max)`. A window that is not resizable is
/// held at `size`; a resizable one keeps `min` and `max`.
pub(crate) fn size_limits(
    resizable: bool,
    size: Extent,
    min: Option<Extent>,
    max: Extent,
) -> (Option<Extent>, Extent) {
    if resizable {
        (min, max)
    } else {
        (Some(size), size)
    }
}

/// A width and height in logical pixels, as GPUI sizes a window on Wayland.
pub(crate) type Logical = (f32, f32);

/// How the compositor shows a toplevel, from the states of its last configure, and the client
/// inset the window draws outside its window geometry on each edge that is not tiled.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub(crate) maximized: bool,
    pub(crate) fullscreen: bool,
    pub(crate) tiled_top: bool,
    pub(crate) tiled_bottom: bool,
    pub(crate) tiled_left: bool,
    pub(crate) tiled_right: bool,
    pub(crate) inset: f32,
}

impl Placement {
    /// Whether the compositor decides the window's size: it is maximized or fullscreen. Tiled edges
    /// alone do not count, since COSMIC reports every floating window as tiled on all four.
    pub(crate) fn sized_by_compositor(&self) -> bool {
        self.maximized || self.fullscreen
    }

    fn inset(&self, tiled: bool) -> f32 {
        if tiled { 0.0 } else { self.inset }
    }

    /// The surface size of a window whose window geometry is `geometry`.
    pub(crate) fn surface_size(&self, geometry: Logical) -> Logical {
        (
            geometry.0 + self.inset(self.tiled_left) + self.inset(self.tiled_right),
            geometry.1 + self.inset(self.tiled_top) + self.inset(self.tiled_bottom),
        )
    }

    /// The window geometry size of a surface of `size`.
    pub(crate) fn geometry_size(&self, size: Logical) -> Logical {
        (
            size.0 - self.inset(self.tiled_left) - self.inset(self.tiled_right),
            size.1 - self.inset(self.tiled_top) - self.inset(self.tiled_bottom),
        )
    }
}

/// The surface size a configure leaves a toplevel at, or `None` to leave it as it is. `own` is the
/// window geometry size the window was opened or last resized at, `proposed` the window geometry
/// size of the configure and `restored` the surface size to return to when it ends a maximize.
///
/// A window that is not resizable keeps its own size unless it is maximized or fullscreen, as a
/// floating window's configure size is only a hint, also when the compositor reports it as tiled.
/// Any other window takes the compositor's size.
pub(crate) fn configured_size(
    resizable: bool,
    placement: Placement,
    own: Logical,
    proposed: Option<Logical>,
    restored: Option<Logical>,
) -> Option<Logical> {
    if placement.sized_by_compositor() {
        proposed
    } else if !resizable {
        Some(placement.surface_size(own))
    } else {
        restored.or_else(|| proposed.map(|size| placement.surface_size(size)))
    }
}

/// The size limits of one window: what [`size_limits`] decides them from, and the ones last sent.
pub(crate) struct SizeLimits {
    resizable: bool,
    min: Option<Extent>,
    max: Extent,
    sent: Option<(Option<Extent>, Extent)>,
}

impl SizeLimits {
    pub(crate) fn new(resizable: bool, min: Option<Extent>, max: Extent) -> Self {
        Self {
            resizable,
            min,
            max,
            sent: None,
        }
    }

    pub(crate) fn resizable(&self) -> bool {
        self.resizable
    }

    /// The limits to send for the window at `size`, or `None` when they are the ones last sent.
    pub(crate) fn update(&mut self, size: Extent) -> Option<(Option<Extent>, Extent)> {
        let limits = size_limits(self.resizable, size, self.min, self.max);
        if self.sent == Some(limits) {
            return None;
        }
        self.sent = Some(limits);
        Some(limits)
    }

    /// The limits to send for a toplevel whose window geometry size is `size`, or `None` when they
    /// are the ones last sent or the compositor sizes the window.
    pub(crate) fn update_placed(
        &mut self,
        placement: Placement,
        size: Extent,
    ) -> Option<(Option<Extent>, Extent)> {
        if placement.sized_by_compositor() {
            return None;
        }
        self.update(size)
    }
}

#[cfg(test)]
mod tests {
    use super::{Placement, SizeLimits, configured_size, size_limits};

    const MAX_TEXTURE: (i32, i32) = (16384, 16384);

    #[test]
    fn a_window_that_is_not_resizable_is_held_at_its_size() {
        let size = (460, 822);
        assert_eq!(
            size_limits(false, size, Some(size), MAX_TEXTURE),
            (Some(size), size)
        );
        assert_eq!(
            size_limits(false, size, None, MAX_TEXTURE),
            (Some(size), size)
        );
        assert_eq!(
            size_limits(false, size, Some((200, 100)), MAX_TEXTURE),
            (Some(size), size)
        );
    }

    #[test]
    fn a_resizable_window_keeps_its_min_size_and_the_texture_limit() {
        let size = (800, 600);
        assert_eq!(
            size_limits(true, size, Some((400, 300)), MAX_TEXTURE),
            (Some((400, 300)), MAX_TEXTURE)
        );
        assert_eq!(
            size_limits(true, size, None, MAX_TEXTURE),
            (None, MAX_TEXTURE)
        );
    }

    #[test]
    fn the_limits_of_a_window_that_is_not_resizable_follow_its_size() {
        let mut limits = SizeLimits::new(false, Some((460, 822)), MAX_TEXTURE);
        assert!(!limits.resizable());
        assert_eq!(
            limits.update((460, 822)),
            Some((Some((460, 822)), (460, 822)))
        );
        assert_eq!(limits.update((460, 822)), None);
        assert_eq!(
            limits.update((560, 620)),
            Some((Some((560, 620)), (560, 620)))
        );
        assert_eq!(limits.update((560, 620)), None);
    }

    #[test]
    fn the_limits_of_a_resizable_window_are_sent_once() {
        let mut limits = SizeLimits::new(true, Some((400, 300)), MAX_TEXTURE);
        assert!(limits.resizable());
        assert_eq!(
            limits.update((800, 600)),
            Some((Some((400, 300)), MAX_TEXTURE))
        );
        assert_eq!(limits.update((1024, 768)), None);
        assert_eq!(limits.update((800, 600)), None);
    }

    /// COSMIC marks a floating window as tiled on all four edges while its "Match system corners
    /// and apply shadows" setting is on, as it is by default.
    const COSMIC_FLOATING: Placement = Placement {
        maximized: false,
        fullscreen: false,
        tiled_top: true,
        tiled_bottom: true,
        tiled_left: true,
        tiled_right: true,
        inset: 0.0,
    };

    const FLOATING: Placement = Placement {
        maximized: false,
        fullscreen: false,
        tiled_top: false,
        tiled_bottom: false,
        tiled_left: false,
        tiled_right: false,
        inset: 0.0,
    };

    const MAXIMIZED: Placement = Placement {
        maximized: true,
        ..COSMIC_FLOATING
    };

    const FULLSCREEN: Placement = Placement {
        fullscreen: true,
        ..COSMIC_FLOATING
    };

    /// Tiled into the left half of the screen.
    const TILED_LEFT: Placement = Placement {
        tiled_right: false,
        ..COSMIC_FLOATING
    };

    #[test]
    fn a_window_that_is_not_resizable_keeps_its_own_size_on_cosmic() {
        let own = (560.0, 620.0);
        assert_eq!(
            configured_size(false, COSMIC_FLOATING, own, Some((560.0, 617.0)), None),
            Some(own)
        );
        assert_eq!(
            configured_size(false, COSMIC_FLOATING, own, Some((960.0, 1080.0)), None),
            Some(own)
        );
        assert_eq!(
            configured_size(false, COSMIC_FLOATING, own, None, None),
            Some(own)
        );
        assert!(!COSMIC_FLOATING.sized_by_compositor());
    }

    #[test]
    fn a_window_that_is_not_resizable_keeps_its_own_size_floating_or_tiled() {
        let own = (460.0, 822.0);
        // A compositor that proposes a few pixels less than the window has, again and again.
        let mut size = own;
        for _ in 0..5 {
            size =
                configured_size(false, FLOATING, own, Some((size.0, size.1 - 3.0)), None).unwrap();
            assert_eq!(size, own);
        }
        assert_eq!(
            configured_size(false, FLOATING, own, Some((500.0, 850.0)), None),
            Some(own)
        );
        assert_eq!(configured_size(false, FLOATING, own, None, None), Some(own));
        assert_eq!(
            configured_size(false, TILED_LEFT, own, Some((960.0, 1080.0)), None),
            Some(own)
        );
    }

    #[test]
    fn a_window_that_is_not_resizable_takes_the_size_of_a_maximize_or_fullscreen() {
        let own = (460.0, 822.0);
        let screen = (1920.0, 1080.0);
        for placement in [MAXIMIZED, FULLSCREEN] {
            assert!(placement.sized_by_compositor());
            assert_eq!(
                configured_size(false, placement, own, Some(screen), None),
                Some(screen)
            );
            assert_eq!(configured_size(false, placement, own, None, None), None);
        }
        assert_eq!(
            configured_size(false, COSMIC_FLOATING, own, None, Some(screen)),
            Some(own)
        );
    }

    #[test]
    fn a_resizable_window_takes_the_size_the_compositor_gives_it() {
        let own = (800.0, 600.0);
        let restored = (1000.0, 700.0);
        let csd = |placement: Placement| Placement {
            inset: 10.0,
            ..placement
        };
        assert_eq!(
            configured_size(true, csd(FLOATING), own, Some((800.0, 597.0)), None),
            Some((820.0, 617.0))
        );
        assert_eq!(
            configured_size(true, csd(TILED_LEFT), own, Some((960.0, 1080.0)), None),
            Some((970.0, 1080.0))
        );
        assert_eq!(
            configured_size(true, csd(COSMIC_FLOATING), own, Some((800.0, 597.0)), None),
            Some((800.0, 597.0))
        );
        for placement in [MAXIMIZED, FULLSCREEN] {
            assert_eq!(
                configured_size(true, csd(placement), own, Some((1920.0, 1080.0)), None),
                Some((1920.0, 1080.0))
            );
        }
        assert_eq!(
            configured_size(
                true,
                csd(FLOATING),
                own,
                Some((800.0, 597.0)),
                Some(restored)
            ),
            Some(restored)
        );
        assert_eq!(configured_size(true, csd(FLOATING), own, None, None), None);
        assert_eq!(configured_size(true, csd(MAXIMIZED), own, None, None), None);
    }

    #[test]
    fn the_own_size_of_a_window_leaves_out_its_client_inset() {
        let csd = Placement {
            inset: 10.0,
            ..FLOATING
        };
        let ssd = FLOATING;
        // Resized to 480x842 with a client inset of 10: its own size is its window geometry.
        let own = csd.geometry_size((480.0, 842.0));
        assert_eq!(own, (460.0, 822.0));
        assert_eq!(
            configured_size(false, csd, own, Some((460.0, 822.0)), None),
            Some((480.0, 842.0))
        );
        // The compositor switches it to server-side decorations: no inset, the same geometry.
        let surface = configured_size(false, ssd, own, Some((460.0, 822.0)), None).unwrap();
        assert_eq!(surface, (460.0, 822.0));
        assert_eq!(ssd.geometry_size(surface), own);
        // No inset is drawn on a tiled edge.
        let cosmic = Placement {
            inset: 10.0,
            ..COSMIC_FLOATING
        };
        assert_eq!(cosmic.geometry_size((480.0, 842.0)), (480.0, 842.0));
        assert_eq!(
            configured_size(false, cosmic, own, Some((470.0, 830.0)), None),
            Some(own)
        );
    }

    #[test]
    fn tiled_edges_leave_the_limits_of_a_window_to_be_sent() {
        let mut limits = SizeLimits::new(false, None, MAX_TEXTURE);
        assert_eq!(
            limits.update_placed(COSMIC_FLOATING, (560, 620)),
            Some((Some((560, 620)), (560, 620)))
        );
        // PlatformWindow::resize while COSMIC reports the window as tiled.
        assert_eq!(
            limits.update_placed(COSMIC_FLOATING, (600, 700)),
            Some((Some((600, 700)), (600, 700)))
        );
        assert_eq!(limits.update_placed(COSMIC_FLOATING, (600, 700)), None);
        // A resize while maximized waits until the window floats again.
        assert_eq!(limits.update_placed(MAXIMIZED, (640, 480)), None);
        assert_eq!(limits.update_placed(FULLSCREEN, (640, 480)), None);
        assert_eq!(
            limits.update_placed(COSMIC_FLOATING, (640, 480)),
            Some((Some((640, 480)), (640, 480)))
        );
    }
}
