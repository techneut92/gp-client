// Modified for GP Client: this file is new, see PATCHES.md.

//! The minimum and maximum size a window asks the window manager for. A window that is not
//! resizable gets its size as both, which tiling window managers read as a window to float.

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
    use super::{SizeLimits, size_limits};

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
        assert_eq!(
            limits.update((800, 600)),
            Some((Some((400, 300)), MAX_TEXTURE))
        );
        assert_eq!(limits.update((1024, 768)), None);
        assert_eq!(limits.update((800, 600)), None);
    }
}
