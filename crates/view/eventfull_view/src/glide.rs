//! A move of the window to another over some frames (TL-60): the span changes by the same factor in each moment and
//! the middle follows, eased at both ends, so a zoom from seconds to hours reads as one motion.
//! [ViewState::glide](crate::ViewState::glide) steps it by the wall time of each frame.

use core::time::Duration;

use eventfull_time::{Clock, ClockKey, FloatSecs};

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

    /// The same move under the name `clock` of the reference clock.
    pub(crate) fn rename_clock(&mut self, clock: ClockKey) {
        for w in [&mut self.from, &mut self.to, &mut self.shown] {
            *w = w.with_clock(clock);
        }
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
pub fn smoothstep(part: f64) -> f64 {
    part * part * (3.0 - 2.0 * part)
}

/// Follow taking the window over while the playhead plays (TL-197): the window goes to where follow holds it over some
/// frames, while the playhead plays on, in place of jumping there.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TakeOver {
    /// Follow holds the window already: a zoom about its place, or another place, shows at once.
    held: bool,
    /// How far the window stood from follow's when it was taken over, in seconds, while it still goes there.
    off: Option<Off>,
}

/// The way the window still has to go.
#[derive(Debug, Clone, Copy)]
struct Off {
    /// Seconds from where follow holds the window to where it stood.
    by: FloatSecs,
    duration: Duration,
    gone: Duration,
}

impl TakeOver {
    /// The seconds to add to follow's window start `to`, `window` being the one shown and `to` told from its anchor;
    /// a move of `length` starts where follow did not hold the window yet.
    pub(crate) fn off(&mut self, window: Window, to: FloatSecs, length: Duration) -> FloatSecs {
        if !core::mem::replace(&mut self.held, true) {
            let by = window.start() - to;
            let far = by.get().abs() > window.span().get() * TAKE_OVER_MIN;
            self.off = (far && !length.is_zero()).then_some(Off { by, duration: length, gone: Duration::ZERO });
        }
        let Some(off) = self.off else { return FloatSecs::of(0.0) };
        off.by * (1.0 - smoothstep(off.gone.as_secs_f64() / off.duration.as_secs_f64()))
    }

    /// Goes on by `dt` of wall time; whether it is still on its way.
    pub(crate) fn step(&mut self, dt: Duration) -> bool {
        if let Some(off) = &mut self.off {
            off.gone = off.gone.saturating_add(dt).min(off.duration);
            if off.gone == off.duration {
                self.off = None;
            }
        }
        self.off.is_some()
    }

    /// Whether the window is on its way.
    pub(crate) fn moves(&self) -> bool {
        self.off.is_some()
    }

    /// Follow holds the window no more: it takes it over anew.
    pub(crate) fn forget(&mut self) {
        *self = Self::default();
    }
}

/// The share of the window's width follow moves it by at once when it takes it over; a wider step takes time.
const TAKE_OVER_MIN: f64 = 0.01;
