//! A move of the window to another over some frames (TL-60): the span changes by the same factor in each moment and
//! the middle follows, eased at both ends, so a zoom from seconds to hours reads as one motion.
//! [ViewState::glide](crate::ViewState::glide) steps it by the wall time of each frame.

use core::time::Duration;

use eventfull_time::Clock;

use crate::window::{Window, WindowError};

/// A move of the window under way.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Glide {
    /// The window it started from; its anchor is the one the steps count from.
    from: Window,
    /// The window it ends on, inside the view's limits.
    to: Window,
    /// The wall time it takes, above zero.
    duration: Duration,
    /// The wall time gone, at most [Self::duration].
    gone: Duration,
    /// The window the view showed after the last step: another one means something else moved the view.
    shown: Window,
}

impl Glide {
    /// A move from `from` to `to` over `duration` of wall time, above zero.
    pub(crate) fn new(from: Window, to: Window, duration: Duration) -> Self {
        debug_assert!(!duration.is_zero(), "a glide takes time");
        Self { from, to, duration, gone: Duration::ZERO, shown: from }
    }

    /// Whether the view shows `window`, the one of the last step: the glide goes on from it.
    pub(crate) fn holds(&self, window: Window) -> bool {
        self.shown == window
    }

    /// The window it ends on.
    pub(crate) fn to(&self) -> Window {
        self.to
    }

    /// Goes on by `dt` of wall time: the window to show now, and whether the glide has arrived.
    pub(crate) fn step(&mut self, clock: &Clock, dt: Duration) -> Result<(Window, bool), WindowError> {
        self.gone = self.gone.saturating_add(dt).min(self.duration);
        if self.gone == self.duration {
            return Ok((self.to, true));
        }
        let part = self.gone.as_secs_f64() / self.duration.as_secs_f64();
        Ok((self.at(clock, smoothstep(part))?, false))
    }

    /// Notes the window the view shows after a step: its limits may have moved it from the step's.
    pub(crate) fn shows(&mut self, window: Window) {
        self.shown = window;
    }

    /// The window `eased` of the way, 0 to 1, counted from [Self::from]'s anchor: the span between the ends' spans on
    /// a log scale, the middle on a straight line.
    fn at(&self, clock: &Clock, eased: f64) -> Result<Window, WindowError> {
        let (from, to) = (self.from, self.to);
        let to_middle = from.offset_of(clock, to.anchor().tick)? + to.center();
        let middle = from.center() + (to_middle - from.center()) * eased;
        let span = from.span() * (to.span().get() / from.span().get()).powf(eased);
        Window::new(from.anchor(), middle - span / 2.0, span)
    }
}

/// `part` of the way, 0 to 1, slow at both ends.
pub(crate) fn smoothstep(part: f64) -> f64 {
    part * part * (3.0 - 2.0 * part)
}
