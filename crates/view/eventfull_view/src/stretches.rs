//! Moving by recorded stretches: where a play to the end of a stretch stops, and the next start or end of one from a
//! time (TL-359). A stretch of [Spans] is time some shown lane has data in; those that overlap or touch are one, while
//! [LaneEdges] keeps where each lane's own start and end.

use eventfull_time::Tick;

use crate::spans::Spans;

/// A player stands on the last tick of what it plays, one before its end: from there the end is reached.
const AT_END_TICKS: i64 = 1;

/// Whose starts and ends of recorded stretches a jump stops at (TL-359).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgesOf {
    /// Of all lanes together: where the first of them starts, or the last of them ends.
    Together,
    /// Of any one lane, the others recording on or not.
    AnyLane,
}

/// Where the recorded stretches of any one lane start and end, each tick once however many lanes do there (TL-359).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaneEdges {
    /// Each tick, in order, and whether a stretch ends there.
    at: Vec<(Tick, bool)>,
}

impl LaneEdges {
    /// The most stretches of all lanes whose edges are kept, 32 MB of them; past it a jump by a lane's edge goes by those of
    /// all lanes together.
    pub const STRETCHES_MAX: usize = 1_000_000;

    /// The edges of the stretches `lanes` hold, one [Spans] a lane; those of `together`, the same stretches merged, past
    /// [Self::STRETCHES_MAX].
    pub fn new<'a>(lanes: impl Iterator<Item = &'a Spans> + Clone, together: &Spans) -> Self {
        if lanes.clone().map(|s| s.as_slice().len()).sum::<usize>() > Self::STRETCHES_MAX {
            return Self::of(std::iter::once(together));
        }
        Self::of(lanes)
    }

    fn of<'a>(lanes: impl Iterator<Item = &'a Spans>) -> Self {
        let edges = lanes.flat_map(Spans::as_slice).flat_map(|s| [(s.start(), false), (s.end(), true)]);
        let mut at: Vec<_> = edges.collect();
        at.sort_unstable();
        // the later of two at one tick says whether one ends there
        at.dedup_by(|next, kept| {
            let same = next.0 == kept.0;
            kept.1 |= same && next.1;
            same
        });
        Self { at }
    }

    /// The nearest start or end before `from`.
    pub fn before(&self, from: Tick) -> Option<Tick> {
        let n = self.at.partition_point(|&(t, _)| t < from);
        self.at.get(n.checked_sub(1)?).map(|&(t, _)| t)
    }

    /// The nearest start or end after `from`; an end one tick on is reached already, as for [Spans::edge_after].
    pub fn after(&self, from: Tick) -> Option<Tick> {
        let next = self.at.get(self.at.partition_point(|&(t, _)| t <= from)..)?;
        next.iter().find(|&&(t, end)| !end || t.0 > from.0.saturating_add(AT_END_TICKS)).map(|&(t, _)| t)
    }
}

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
    fn the_edges_of_any_lane_either_way() {
        let lanes = [spans(&[(10, 20), (40, 60)]), spans(&[(10, 50), (60, 70)]), spans(&[(20, 30)])];
        let together: Spans = lanes.iter().flat_map(|s| s.as_slice().iter().copied()).collect();
        let e = LaneEdges::new(lanes.iter(), &together);
        for (from, before, after) in [
            (0, None, Some(10)),
            (10, None, Some(20)),
            (20, Some(10), Some(30)),
            (45, Some(40), Some(50)),
            (55, Some(50), Some(60)),
            (60, Some(50), Some(70)),
            (70, Some(60), None),
            (99, Some(70), None),
        ] {
            assert_eq!(e.before(Tick(from)), before.map(Tick), "before {from}");
            assert_eq!(e.after(Tick(from)), after.map(Tick), "after {from}");
        }
        assert_eq!(e.after(Tick(49)), Some(Tick(60)), "a player stood on the last tick of one");
        assert_eq!(e.after(Tick(39)), Some(Tick(40)), "a start one tick on");
        assert_eq!(LaneEdges::default().after(Tick(i64::MAX)), None);
    }

    #[test]
    fn too_many_stretches_leave_the_edges_of_all_together() {
        let n = i64::try_from(LaneEdges::STRETCHES_MAX).expect("fits") + 1;
        let many: Spans = (0..n).filter_map(|i| TickSpan::new(Tick(2 * i), Tick(2 * i + 1))).collect();
        let together = spans(&[(0, 2 * n)]);
        let e = LaneEdges::new(std::iter::once(&many), &together);
        assert_eq!((e.after(Tick(0)), e.before(Tick(i64::MAX))), (Some(Tick(2 * n)), Some(Tick(2 * n))));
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
