// Modified for GP Client: this file is new, see PATCHES.md.

//! The minimum and maximum size a window asks the window manager for, and the size a configure
//! leaves it at. A window that is not resizable gets its size as both limits, which tiling window
//! managers read as a window to float, and keeps that size while it floats.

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

/// The size a configure leaves a window at, or `None` to leave it as it is: `configured` is the
/// size the configure gives it, `own` the size it was opened or last resized at. A floating window
/// that is not resizable keeps `own`, since a compositor need not hold a window to its size limits
/// and a floating window's configure size is only a hint. A maximized, fullscreen or tiled window
/// takes the compositor's size.
pub(crate) fn configured_size<S>(
    resizable: bool,
    floating: bool,
    own: S,
    configured: Option<S>,
) -> Option<S> {
    if resizable || !floating {
        configured
    } else {
        Some(own)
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
}

#[cfg(test)]
mod tests {
    use super::{SizeLimits, configured_size, size_limits};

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

    #[test]
    fn a_floating_window_that_is_not_resizable_keeps_its_own_size() {
        let own = (460, 822);
        // A compositor that proposes a few pixels less than the window has, again and again.
        let mut size = own;
        for _ in 0..5 {
            size = configured_size(false, true, own, Some((size.0, size.1 - 3))).unwrap();
            assert_eq!(size, own);
        }
        assert_eq!(
            configured_size(false, true, own, Some((500, 850))),
            Some(own)
        );
        assert_eq!(configured_size(false, true, own, None), Some(own));
    }

    #[test]
    fn a_window_that_is_not_resizable_returns_to_its_own_size_when_it_floats_again() {
        let own = (460, 822);
        let tiled = (960, 1080);
        assert_eq!(configured_size(false, false, own, Some(tiled)), Some(tiled));
        assert_eq!(configured_size(false, false, own, None), None);
        assert_eq!(configured_size(false, true, own, Some(tiled)), Some(own));
        assert_eq!(configured_size(false, true, own, None), Some(own));
    }

    #[test]
    fn a_resizable_window_takes_the_configured_size() {
        let own = (800, 600);
        for floating in [true, false] {
            assert_eq!(
                configured_size(true, floating, own, Some((800, 597))),
                Some((800, 597))
            );
            assert_eq!(configured_size(true, floating, own, None), None);
        }
    }
}
