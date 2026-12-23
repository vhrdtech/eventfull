//! A lane's value range moved to a new one over some frames (TL-340): the values move with the drawn range, the bounds
//! written are those it moves to, and no value the lane shows leaves the lane on the way.

use core::time::Duration;

use super::scale::{Extents, ValueMap};
use super::zero::Zero;
use super::{SeriesLane, Text};

/// Closer than this to an end of its lane, in points, a value tick is the bound's.
const AT_END_PX: f64 = 0.01;

/// The range one lane draws on its way to another, as its scale spaces values ([ValueMap::spaced]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Eased {
    /// A log axis' floor: a range spaced otherwise is another scale, which nothing moves to.
    floor: Option<f64>,
    /// The range moved to.
    to: (f64, f64),
    /// The range drawn.
    drawn: (f64, f64),
    /// The time left until it is there.
    left: Duration,
}

impl Eased {
    /// At rest on the range of `map`.
    fn at(map: &ValueMap) -> Self {
        let to = map.spaced_bounds();
        Self { floor: map.floor(), to, drawn: to, left: Duration::ZERO }
    }

    /// Goes on by `dt` towards the range of `map`, over `length` from its last change; `data` stays inside it. What is
    /// left of the way shrinks with the square of the time left, so it slows down to its end and is there on time.
    fn step(&mut self, map: &ValueMap, data: Option<(f64, f64)>, (dt, length): (Duration, Duration)) {
        let to = map.spaced_bounds();
        if self.floor != map.floor() || length.is_zero() {
            *self = Self::at(map);
            return;
        }
        if self.to != to {
            (self.to, self.left) = (to, length);
        }
        let left = self.left.saturating_sub(dt);
        if left.is_zero() {
            *self = Self::at(map);
            return;
        }
        let part = (left.as_secs_f64() / self.left.as_secs_f64()).powi(2);
        self.left = left;
        let near = |from: f64, to: f64| to + (from - to) * part;
        self.drawn = (near(self.drawn.0, to.0), near(self.drawn.1, to.1));
        if let Some((lo, hi)) = data {
            // values past the range moved to lie outside the lane at its end as well
            self.drawn.0 = self.drawn.0.min(map.spaced(lo).max(to.0));
            self.drawn.1 = self.drawn.1.max(map.spaced(hi).min(to.1));
        }
    }
}

impl SeriesLane {
    /// Draws the lane's value range on its way from the one drawn before to the one just laid out: called once after
    /// each layout with the wall time gone since the last and how long a change takes, 0 for at once (TL-340). The
    /// first range is drawn at once, as is a change between linear and log. The values shown stay inside: a range grows
    /// at once as far as they need. `shared` is the data of every lane on the range, where several share it, so they
    /// move alike.
    pub fn ease_range(&mut self, shared: Option<&Extents>, step: (Duration, Duration)) {
        let Self { scratch, lanes, ticks, envelopes, traces, digital, .. } = self;
        let super::Scratch { maps, eased, shown, .. } = scratch;
        if *digital || eased.len() != maps.len() {
            eased.clear();
            eased.extend(maps.iter().map(Eased::at));
            return;
        }
        // rows on one range move alike: what any of them shows stays inside
        let one = maps.windows(2).all(|w| matches!(w, [a, b] if a.axis() == b.axis()));
        let join = |a: (f64, f64), b: (f64, f64)| (a.0.min(b.0), a.1.max(b.1));
        let all = shared.and_then(Extents::whole).into_iter().chain(shown.iter().flatten().copied()).reduce(join);
        for (k, ((map, e), l)) in maps.iter_mut().zip(eased.iter_mut()).zip(lanes.iter_mut()).enumerate() {
            e.step(map, if one { all } else { shown.get(k).copied().flatten() }, step);
            if e.left.is_zero() {
                continue;
            }
            let to = *map;
            *map = to.spaced_over(e.drawn);
            l.zero = Some(Zero::on(map));
            let ends = (to.across_lo(), to.across_hi());
            for t in ticks.get_mut(l.ticks.clone()).unwrap_or_default() {
                // a bound's text stays at its end: it says where the range goes
                if (t.across - ends.0).abs() < AT_END_PX || (t.across - ends.1).abs() < AT_END_PX {
                    continue;
                }
                let at = map.across(to.value(t.across));
                t.across = at.clamp(ends.0.min(ends.1), ends.0.max(ends.1));
                if (at - t.across).abs() > AT_END_PX {
                    t.text = Text::EMPTY;
                }
            }
        }
        let drawn = envelopes.iter_mut().map(|e| (e.lane, &mut e.map));
        for (lane, map) in drawn.chain(traces.iter_mut().map(|t| (t.lane, &mut t.map))) {
            if let Some(m) = maps.get(lane) {
                *map = *m;
            }
        }
    }

    /// Whether the value range is still on its way ([Self::ease_range]): the next frame goes on with it.
    pub fn easing(&self) -> bool {
        self.scratch.eased.iter().any(|e| !e.left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::axis::Orientation;
    use crate::series::{Round, ValueAxis, ValueRange, ValueScale};

    const LENGTH: Duration = Duration::from_millis(200);
    const FRAME: Duration = Duration::from_millis(20);

    fn map_of(lo: i64, hi: i64, scale: ValueScale) -> ValueMap {
        let round = |mantissa| Round { mantissa, exp10: 0 };
        let axis = ValueAxis::over(ValueRange { lo: round(lo), hi: round(hi) }, scale);
        ValueMap::new(axis, (0.0, 100.0), 2.0, Orientation::Horizontal)
    }

    fn linear(lo: i64, hi: i64) -> ValueMap {
        map_of(lo, hi, ValueScale::Linear)
    }

    /// TL-340: a range that shrinks moves there frame by frame, slower towards its end, and is there after its length.
    #[test]
    fn a_shrinking_range_moves_and_arrives() {
        let mut e = Eased::at(&linear(-100, 100));
        let to = linear(-10, 10);
        let mut before = (100.0, f64::INFINITY);
        for k in 1..10 {
            e.step(&to, Some((-5.0, 5.0)), (FRAME, LENGTH));
            let moved = before.0 - e.drawn.1;
            assert!(moved > 0.0 && moved < before.1, "frame {k} moved {moved} after {}", before.1);
            before = (e.drawn.1, moved);
        }
        assert!(e.drawn.1 > 10.0, "on its way before the last frame");
        e.step(&to, None, (FRAME, LENGTH));
        assert_eq!((e.drawn, e.left), ((-10.0, 10.0), Duration::ZERO), "there");
    }

    /// TL-340: the way does not depend on how many frames it takes.
    #[test]
    fn few_long_frames_go_as_far_as_many_short_ones() {
        let (mut few, mut many) = (Eased::at(&linear(0, 100)), Eased::at(&linear(0, 100)));
        few.step(&linear(0, 10), None, (FRAME * 4, LENGTH));
        for _ in 0..4 {
            many.step(&linear(0, 10), None, (FRAME, LENGTH));
        }
        assert!((few.drawn.1 - many.drawn.1).abs() < 1e-9, "{few:?} {many:?}");
    }

    /// TL-340: a sudden peak is inside the range from its first frame; the rest of the way to the bound is eased.
    #[test]
    fn a_peak_is_inside_from_its_first_frame() {
        let mut e = Eased::at(&linear(0, 10));
        e.step(&linear(0, 100), Some((1.0, 90.0)), (FRAME, LENGTH));
        assert!(e.drawn.1 >= 90.0 && e.drawn.1 < 100.0, "{e:?}");
        // a range a person fixed cuts values off: they do not widen it on the way
        let mut e = Eased::at(&linear(0, 10));
        e.step(&linear(0, 20), Some((1.0, 90.0)), (FRAME, LENGTH));
        assert!(e.drawn.1 <= 20.0, "{e:?}");
    }

    /// TL-340: with no time to take, and between linear and log, the range is there at once.
    #[test]
    fn no_length_and_another_scale_go_at_once() {
        let mut e = Eased::at(&linear(0, 100));
        e.step(&linear(0, 10), None, (FRAME, Duration::ZERO));
        assert_eq!((e.drawn, e.left), ((0.0, 10.0), Duration::ZERO));
        let log = map_of(1, 1000, ValueScale::Log);
        e.step(&log, None, (FRAME, LENGTH));
        assert_eq!((e.drawn, e.left), (log.spaced_bounds(), Duration::ZERO));
    }
}
