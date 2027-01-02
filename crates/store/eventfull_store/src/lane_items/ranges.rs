//! Ranges in order and apart, and which of them one read takes.

use eventfull_time::{Tick, TickSpan};

use crate::read::overlaps;
use crate::timeline::{Hole, TimelineItem};

/// `ranges` in order of start, those that overlap or touch as one: what overlaps one of them overlaps one of the result, and
/// the other way. An instant where a range ends stays apart, as the range does not hold it.
pub(super) fn normal(ranges: &[TickSpan]) -> Vec<TickSpan> {
    let (mut instants, mut spans): (Vec<TickSpan>, Vec<TickSpan>) = ranges.iter().partition(|r| r.is_instant());
    spans.sort_by_key(|r| r.start());
    let mut joined: Vec<TickSpan> = Vec::with_capacity(ranges.len());
    for r in spans {
        match joined.last_mut() {
            Some(last) if r.start() <= last.end() => *last = last.hull(r),
            _ => joined.push(r),
        }
    }
    instants.sort_by_key(|r| r.start());
    instants.dedup();
    // the last range starting at the instant or before it is the only one that may hold it
    let is_held = |t: Tick| {
        let after = joined.partition_point(|r| r.start() <= t);
        after.checked_sub(1).and_then(|i| joined.get(i)).is_some_and(|r| t < r.end())
    };
    instants.retain(|i| !is_held(i.start()));
    joined.extend(instants);
    joined.sort_by_key(|r| r.start());
    joined
}

/// The end of a read over `range`: one that ends with an instant goes a tick further to hold it. None past the last tick.
fn end_over(range: TickSpan) -> Option<Tick> {
    if range.is_instant() {
        range.end().0.checked_add(1).map(Tick)
    } else {
        Some(range.end())
    }
}

/// Near ranges that one read takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Group {
    /// The ticks read, from the first range to the last; None for every item
    pub read: Option<TickSpan>,
    ranges: Vec<TickSpan>,
    /// The range before the first one, which another read took
    before: Option<TickSpan>,
}

impl Group {
    /// The read of every item.
    pub(super) fn all() -> Self {
        Self { read: None, ranges: Vec::new(), before: None }
    }

    /// The reads of `ranges`, in order and apart. Neighbours are one read where `is_near` says of the ticks between them that one
    /// over both costs no more.
    pub(super) fn of(ranges: &[TickSpan], is_near: impl Fn(Tick, Tick) -> bool) -> Vec<Self> {
        let mut groups: Vec<Self> = Vec::new();
        let mut before: Option<TickSpan> = None;
        for &r in ranges {
            let end = end_over(r);
            let near = before.and_then(end_over).is_some_and(|b| is_near(b, r.start()));
            match (groups.last_mut(), end) {
                (Some(g), Some(end)) if near => {
                    g.read = g.read.and_then(|read| TickSpan::new(read.start(), end));
                    g.ranges.push(r);
                }
                _ => groups.push(Self { read: Some(r), ranges: vec![r], before }),
            }
            before = Some(r);
        }
        groups
    }

    /// Whether `item`, which the read gave, is of its ranges and was not given by the read before.
    pub(super) fn gives(&self, item: &TimelineItem) -> bool {
        // one that reaches over an earlier range too overlaps every range between
        if self.before.is_some_and(|b| overlaps(item.start, item.end, Some(b))) {
            return false;
        }
        self.ranges.len() < 2 || self.near(item.start, item.end).any(|r| overlaps(item.start, item.end, Some(r)))
    }

    /// The ranges that ticks `start..=end` touch.
    fn near(&self, start: i64, end: i64) -> impl Iterator<Item = TickSpan> + '_ {
        let from = self.ranges.partition_point(|r| r.end().0 < start);
        self.ranges.iter().copied().skip(from).take_while(move |r| r.start().0 <= end)
    }

    /// The parts of `hole` within the ranges: an instant one only for an instant range or hole.
    pub(super) fn cut(&self, hole: Hole, into: &mut Vec<Hole>) {
        if self.read.is_none() {
            into.push(hole);
            return;
        }
        let part = |r: TickSpan| {
            if hole.span.is_instant() {
                return overlaps(hole.span.start().0, hole.span.end().0, Some(r)).then_some(hole.span);
            }
            if r.is_instant() {
                return hole.span.contains(r.start()).then_some(r);
            }
            hole.span.intersect(r).filter(|s| !s.is_instant())
        };
        let (start, end) = (hole.span.start().0, hole.span.end().0);
        into.extend(self.near(start, end).filter_map(part).map(|span| Hole { span, ..hole }));
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::RunId;
    use proptest::prelude::*;

    use super::*;
    use crate::timeline::HoleWhy;

    fn span(start: i64, end: i64) -> TickSpan {
        TickSpan::new(Tick(start), Tick(end)).expect("ordered")
    }

    fn a_span() -> impl Strategy<Value = TickSpan> {
        (0i64..24, 0i64..5).prop_map(|(start, len)| span(start, start + len))
    }

    fn item(at: TickSpan) -> TimelineItem {
        let run = RunId { record: [0; 16], nonce: 0 };
        let name = crate::ItemName::Sealed(eventfull_core::ItemRef { run, track: eventfull_core::TrackId(1), ordinal: 0 });
        let (start, end) = (at.start().0, at.end().0);
        TimelineItem {
            name,
            layer: run,
            start,
            end,
            flags: 0,
            payload: Vec::new(),
            suspect: false,
        }
    }

    #[test]
    fn an_instant_at_a_ranges_end_stays_apart() {
        let asked = [span(9, 9), span(5, 9), span(0, 5), span(3, 3), span(9, 9)];
        assert_eq!(normal(&asked), [span(0, 9), span(9, 9)]);
        assert_eq!(normal(&[span(4, 4), span(4, 6)]), [span(4, 6)]);
    }

    #[test]
    fn the_last_tick_is_read_by_itself() {
        let last = span(i64::MAX, i64::MAX);
        let groups = Group::of(&[span(0, 4), last], |_, _| true);
        assert_eq!(groups.iter().map(|g| g.read).collect::<Vec<_>>(), [Some(span(0, 4)), Some(last)]);
    }

    proptest! {
        /// Each item that overlaps a range asked for is given by exactly one read, no other by any.
        #[test]
        fn each_item_of_the_ranges_is_given_once(
            asked in prop::collection::vec(a_span(), 0..8), at in a_span(), near in 0i64..6,
        ) {
            let groups = Group::of(&normal(&asked), |from, to| to.0 - from.0 < near);
            let item = item(at);
            let given = groups.iter().filter(|g| overlaps(item.start, item.end, g.read) && g.gives(&item)).count();
            let wanted = asked.iter().any(|r| overlaps(item.start, item.end, Some(*r)));
            prop_assert_eq!(given, usize::from(wanted));
        }

        /// The ticks of a hole that the ranges hold are told, each once.
        #[test]
        fn a_hole_is_told_within_the_ranges(
            asked in prop::collection::vec(a_span(), 0..8), at in a_span(), near in 0i64..6,
        ) {
            let run = RunId { record: [0; 16], nonce: 0 };
            let mut told = Vec::new();
            for g in Group::of(&normal(&asked), |from, to| to.0 - from.0 < near) {
                g.cut(Hole { layer: run, run, span: at, why: HoleWhy::Gap }, &mut told);
            }
            for t in (0..30).map(Tick) {
                let holds = |s: TickSpan| s.contains(t) || s == span(t.0, t.0);
                let wanted = holds(at) && asked.iter().any(|r| holds(*r));
                prop_assert_eq!(told.iter().filter(|h| holds(h.span)).count(), usize::from(wanted), "tick {:?} of {:?}", t, told);
            }
        }
    }
}
