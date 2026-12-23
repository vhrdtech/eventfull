//! Moving by recorded stretches: where a play to the end of a stretch stops, and the next start or end of one from a
//! time (TL-359). A stretch of [Spans] is time some shown lane has data in; those that overlap or touch are one.

use eventfull_time::Tick;

use crate::spans::Spans;

/// A player stands on the last tick of what it plays, one before its end: from there the end is reached.
const AT_END_TICKS: i64 = 1;

impl Spans {
    /// Where a play from `from` stops: forward, the end of the stretch under it, else of the next one; backward
    /// (`reverse`), the start of the stretch under it, else of the one before. From a stretch's end forward, or its
    /// start backward, the next one that way. None when no stretch lies that way.
    pub fn stretch_stop(&self, from: Tick, reverse: bool) -> Option<Tick> {
        if reverse {
            return self.as_slice().iter().rev().map(|s| s.start()).find(|&s| s < from);
        }
        let from = Tick(from.0.saturating_add(AT_END_TICKS));
        self.as_slice().iter().map(|s| s.end()).find(|&e| e > from)
    }

    /// The nearest start or end of a stretch before `from`.
    pub fn edge_before(&self, from: Tick) -> Option<Tick> {
        let edges = self.as_slice().iter().rev().flat_map(|s| [s.end(), s.start()]);
        edges.into_iter().find(|&t| t < from)
    }

    /// The nearest start or end of a stretch after `from`.
    pub fn edge_after(&self, from: Tick) -> Option<Tick> {
        let mut edges = self.as_slice().iter().flat_map(|s| [(s.start(), 0), (s.end(), AT_END_TICKS)]);
        edges.find(|&(t, near)| t.0 > from.0.saturating_add(near)).map(|(t, _)| t)
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::TickSpan;

    use super::*;

    fn spans(of: &[(i64, i64)]) -> Spans {
        of.iter().map(|&(a, b)| TickSpan::new(Tick(a), Tick(b)).expect("ordered")).collect()
    }

    #[test]
    fn a_play_stops_where_the_stretch_under_it_or_the_next_one_ends() {
        let s = spans(&[(10, 20), (40, 60)]);
        for (from, stop) in [
            (0, Some(20)),
            (10, Some(20)),
            (15, Some(20)),
            (20, Some(60)),
            (30, Some(60)),
            (60, None),
            (90, None),
        ] {
            assert_eq!(s.stretch_stop(Tick(from), false), stop.map(Tick), "forward from {from}");
        }
        assert_eq!(s.stretch_stop(Tick(19), false), Some(Tick(60)), "a player stood on the last tick of the first");
        for (from, stop) in [
            (90, Some(40)),
            (60, Some(40)),
            (50, Some(40)),
            (40, Some(10)),
            (25, Some(10)),
            (10, None),
            (0, None),
        ] {
            assert_eq!(s.stretch_stop(Tick(from), true), stop.map(Tick), "backward from {from}");
        }
    }

    #[test]
    fn stretches_that_overlap_or_touch_are_one() {
        let s = spans(&[(10, 20), (20, 30), (25, 50), (70, 80)]);
        assert_eq!(s.stretch_stop(Tick(12), false), Some(Tick(50)), "it stops where nothing goes on");
        assert_eq!(s.stretch_stop(Tick(48), true), Some(Tick(10)));
        assert_eq!(s.edge_after(Tick(10)), Some(Tick(50)), "no edge inside");
    }

    #[test]
    fn the_edges_either_way() {
        let s = spans(&[(10, 20), (40, 60)]);
        for (from, before, after) in [
            (0, None, Some(10)),
            (10, None, Some(20)),
            (15, Some(10), Some(20)),
            (20, Some(10), Some(40)),
            (30, Some(20), Some(40)),
            (60, Some(40), None),
            (99, Some(60), None),
        ] {
            assert_eq!(s.edge_before(Tick(from)), before.map(Tick), "before {from}");
            assert_eq!(s.edge_after(Tick(from)), after.map(Tick), "after {from}");
        }
        assert_eq!(s.edge_after(Tick(19)), Some(Tick(40)), "a player stood on the last tick of the first");
    }

    #[test]
    fn nothing_recorded_has_no_stop_and_no_edge() {
        let s = spans(&[]);
        assert_eq!((s.stretch_stop(Tick(5), false), s.stretch_stop(Tick(5), true)), (None, None));
        assert_eq!((s.edge_before(Tick(5)), s.edge_after(Tick(5))), (None, None));
        let whole = spans(&[(i64::MIN, i64::MAX)]);
        assert_eq!(whole.stretch_stop(Tick(i64::MAX), false), None, "the last tick there is does not overflow");
    }
}
