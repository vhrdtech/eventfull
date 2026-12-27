//! A lane laid out on one axis, shown on another ([AxisMove]): what is drawn while the bytes of the new window are on
//! their way from another PC. Its times are exact; what it shows is as fine as it was laid out.

use eventfull_time::FloatSecs;

use crate::axis::TimeAxis;

/// Where points along one axis lie along another of the same clock.
#[derive(Debug, Clone, Copy)]
pub struct AxisMove<'a> {
    from: &'a TimeAxis,
    to: &'a TimeAxis,
    /// The anchor of `from`, counted from the anchor of `to`.
    shift: FloatSecs,
}

impl<'a> AxisMove<'a> {
    /// The move from axis `from` to axis `to`; None when they count different clocks.
    pub fn new(from: &'a TimeAxis, to: &'a TimeAxis) -> Option<Self> {
        let same = from.anchor().clock == to.anchor().clock && from.grid() == to.grid();
        same.then(|| Self { from, to, shift: to.offset_of_instant(from.anchor_instant()) })
    }

    /// Whether both axes show the same window over the same length.
    pub fn is_still(&self) -> bool {
        self.from == self.to
    }

    /// How many times longer the same true time is drawn: under 1 when the view zoomed out.
    pub fn scale(&self) -> f64 {
        self.from.s_per_px() / self.to.s_per_px()
    }

    /// Where the point `along` the first axis lies along the second, also past the ends of either.
    pub fn along(&self, along: f64) -> f64 {
        let (from, to) = (self.from, self.to);
        let past = |s: f64| FloatSecs::of(s * from.s_per_px());
        let offset = if along < 0.0 {
            from.start() + past(along)
        } else if along > from.len_px() {
            from.end() + past(along - from.len_px())
        } else {
            from.offset_through(along)
        };
        let offset = offset + self.shift;
        if offset.get() < to.start().get() {
            (offset - to.start()).get() / to.s_per_px()
        } else if offset.get() > to.end().get() {
            to.len_px() + (offset - to.end()).get() / to.s_per_px()
        } else {
            to.along_clamped(offset)
        }
    }

    /// Moves the point `at`.
    pub(crate) fn point(&self, at: &mut f64) {
        *at = self.along(*at);
    }

    /// Moves both ends of the stretch `at`.
    pub(crate) fn stretch(&self, at: &mut (f64, f64)) {
        *at = (self.along(at.0), self.along(at.1));
    }

    /// The stretches `covered` of the first axis on the second, held to it; those outside it left out.
    pub fn covered(&self, covered: &mut Vec<(f64, f64)>) {
        let len = self.to.len_px();
        for c in covered.iter_mut() {
            self.stretch(c);
            *c = (c.0.max(0.0), c.1.min(len));
        }
        covered.retain(|c| c.1 > c.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::axis::IdleMode;
    use crate::spans::NO_SPANS;
    use crate::window::{Viewport, Window};
    use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;

    fn axis(clock: &Clock, (anchor, start, span): (i64, f64, f64)) -> TimeAxis {
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(anchor)), FloatSecs::of(start), FloatSecs::of(span)).unwrap();
        TimeAxis::new(clock, window, Viewport::new(1000.0).unwrap(), NO_SPANS, IdleMode::TrueTime).unwrap()
    }

    fn wall() -> Clock {
        let rate = Rate::new(Magnitude::ratio(1_000_000_000, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock")
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} is not {b}");
    }

    /// A pan by a tenth of the window moves every point by a tenth of the lane, whichever tick the axes count from.
    #[test]
    fn a_pan_moves_every_point_alike() {
        let clock = wall();
        let (from, to) = (axis(&clock, (0, 0.0, 10.0)), axis(&clock, (1_000_000_000, 0.0, 10.0)));
        let m = AxisMove::new(&from, &to).unwrap();
        for at in [-50.0, 0.0, 100.0, 550.0, 1000.0, 1200.0] {
            near(m.along(at), at - 100.0);
        }
        let mut covered = vec![(0.0, 1000.0)];
        m.covered(&mut covered);
        let [(start, end)] = covered[..] else {
            panic!("one stretch is covered: {covered:?}")
        };
        near(start, 0.0);
        near(end, 900.0);
    }

    /// A zoom out by two leaves what was laid out over the middle half, and nothing over a window elsewhere.
    #[test]
    fn a_zoom_out_covers_the_middle() {
        let clock = wall();
        let (from, to) = (axis(&clock, (0, 5.0, 10.0)), axis(&clock, (0, 0.0, 20.0)));
        let m = AxisMove::new(&from, &to).unwrap();
        near(m.scale(), 0.5);
        near(m.along(0.0), 250.0);
        near(m.along(1000.0), 750.0);
        let elsewhere = axis(&clock, (0, 100.0, 10.0));
        let mut covered = vec![(0.0, 1000.0)];
        AxisMove::new(&from, &elsewhere).unwrap().covered(&mut covered);
        assert!(covered.is_empty(), "nothing of the first window lies in the second");
    }
}
