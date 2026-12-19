//! A layer on another clock than its track's, placed on the track's clock through the route of the clock graph
//! (CORE-196).
//!
//! The route is a two-way map from the layer's clock to the track's: strictly increasing, so it keeps the order of
//! items. An item's start maps by the segment holding it, rounded down; its end by its own segment, else by the start
//! segment's line, rounded up. A span maps to the hull of its image, rounded outward. A tick no segment holds maps
//! nowhere: an item starting there doesn't show.

use std::sync::Arc;

use eventfull_time::{ClockMap, Rounding, Tick, TickSpan};

use crate::{DamagedChunk, EventSummary, ItemTimes, Segment};

/// Where a layer on another clock than its track's lies on the track's clock (TL-263).
///
/// Its route, applied to what a read of its run gives: a reader of the layer's run counts its own ticks; through
/// this, times come out in the track's and a tick of the track's goes back to the run's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerPlace {
    /// The map from the run's clock to the track's.
    map: Arc<ClockMap>,
}

impl LayerPlace {
    /// The place `map` gives, a route from a layer's clock to its track's.
    pub fn new(map: Arc<ClockMap>) -> Self {
        Self { map }
    }

    /// The route.
    pub fn map(&self) -> &Arc<ClockMap> {
        &self.map
    }

    /// An item's times on the track's clock; None where no segment holds its start.
    pub fn times(&self, t: ItemTimes) -> Option<ItemTimes> {
        let (start, end, _) = item_times(&self.map, t.start, t.end)?;
        Some(ItemTimes { start: start.0, end: end.0, ..t })
    }

    /// An item's start `t` on the track's clock; None where no segment holds it.
    pub fn start(&self, t: i64) -> Option<i64> {
        item_times(&self.map, t, t).map(|(s, _, _)| s.0)
    }

    /// A tick of the track's clock no item starting at `t` of the run's or later maps before: `t`'s image where a
    /// segment holds it, else the image of the next segment's first tick, else the end of the tick line.
    pub fn bound(&self, t: i64) -> i64 {
        first_on(&self.map, t)
    }

    /// A summary of items on the track's clock: its first start no later than any item's, its last start and latest
    /// end no earlier. None where no segment holds any of its ticks.
    pub fn summary(&self, s: EventSummary) -> Option<EventSummary> {
        let reach = TickSpan::new(Tick(s.first_start), Tick(s.latest_end.max(s.first_start)))?;
        let hull = span_on(&self.map, reach)?;
        let starts = TickSpan::new(Tick(s.first_start), Tick(s.last_start.max(s.first_start)))?;
        let last_start = span_on(&self.map, starts).map_or(hull.start(), TickSpan::end).0;
        Some(EventSummary {
            first_start: first_on(&self.map, s.first_start).min(last_start),
            last_start,
            latest_end: hull.end().0.max(last_start),
            ..s
        })
    }

    /// A segment of the run's reads on the track's clock: its first start and latest end moved as an item's times;
    /// None where no segment of the route holds its start.
    pub fn segment(&self, s: Segment) -> Option<Segment> {
        let (start, end, _) = item_times(&self.map, s.start(), s.end())?;
        let (start, end) = (start.0, end.0);
        Some(match s {
            Segment::Single { ordinal, flags, .. } => Segment::Single { ordinal, start, end, flags },
            Segment::Group { first, past, count, flags, unread, .. } => Segment::Group { first, past, count, start, end, flags, unread },
            Segment::Entries { first, past, count, flags, unread, .. } => {
                Segment::Entries { first, past, count, start, end, flags, unread }
            }
        })
    }

    /// A damaged chunk with the starts of its first and last items on the track's clock; None where no segment holds
    /// any of them.
    pub fn damaged(&self, d: DamagedChunk) -> Option<DamagedChunk> {
        let starts = TickSpan::new(Tick(d.first_tick), Tick(d.last_tick.max(d.first_tick)))?;
        let hull = span_on(&self.map, starts)?;
        Some(DamagedChunk {
            first_tick: first_on(&self.map, d.first_tick).clamp(hull.start().0, hull.end().0),
            last_tick: hull.end().0,
            ..d
        })
    }

    /// The first tick of the run's clock whose start maps at or after `t` of the track's; `i64::MAX` where none does.
    /// Rising with `t`: a lower bound of the track's clock taken back to the run's.
    pub fn from_track(&self, t: i64) -> i64 {
        let at = TickSpan::new(Tick(t), Tick(t.saturating_add(1)));
        let Some(piece) = at.and_then(|at| self.map.pieces(at).into_iter().next()) else {
            // `t` lies before a segment or between two: the next segment's first tick
            let next = self.map.segments().iter().find(|s| s.map(s.a0(), Rounding::Floor).is_some_and(|on| on.0 >= t));
            return next.map_or(i64::MAX, |s| s.a0().0);
        };
        // the piece starts at the floor of `t`'s preimage, whose image may fall short of `t`
        let s = piece.source.start();
        match piece.segment.map(s, Rounding::Floor) {
            Some(on) if on.0 < t => s.0.saturating_add(1),
            _ => s.0,
        }
    }

    /// The ticks of the run's clock whose starts may map into `span` of the track's; None where no segment reaches it.
    pub fn source(&self, span: TickSpan) -> Option<TickSpan> {
        source_range(&self.map, span)
    }
}

/// An item's `start` and `end` through `map`, with the bound of their error. None where no segment holds the start or
/// a time leaves `i64`.
pub(crate) fn item_times(map: &ClockMap, start: i64, end: i64) -> Option<(Tick, Tick, u64)> {
    let s = map.segment_at(Tick(start))?;
    let on = s.map(Tick(start), Rounding::Floor)?;
    if end == start {
        return Some((on, on, s.error()));
    }
    let (end, error) = match map.segment_at(Tick(end)) {
        Some(e) => (e.map(Tick(end), Rounding::Ceil)?, s.error().max(e.error())),
        None => (s.map_line(Tick(end), Rounding::Ceil)?, s.error()),
    };
    Some((on, end.max(on), error))
}

/// The hull of `span`'s image through `map`; None where no segment holds any of it.
pub(crate) fn span_on(map: &ClockMap, span: TickSpan) -> Option<TickSpan> {
    map.image(span).hull
}

/// `spans` (in order, apart) through `map`: in order, those that touch after rounding joined.
pub(crate) fn spans_on(map: &ClockMap, spans: &[TickSpan]) -> Vec<TickSpan> {
    let mut out: Vec<TickSpan> = Vec::with_capacity(spans.len());
    for s in spans.iter().filter_map(|s| span_on(map, *s)) {
        match out.last_mut() {
            Some(last) if s.start() <= last.end() => *last = last.hull(s),
            _ => out.push(s),
        }
    }
    out
}

/// A tick of the track's clock no item starting at `t` or later maps before: `t`'s image where a segment holds it,
/// else the image of the next segment's first tick, else the end of the tick line. Rising with `t`.
pub(crate) fn first_on(map: &ClockMap, t: i64) -> i64 {
    if let Some(s) = map.segment_at(Tick(t)) {
        return s.map(Tick(t), Rounding::Floor).map_or(i64::MAX, |m| m.0);
    }
    let next = map.segments().iter().find(|s| s.a0().0 > t);
    next.and_then(|s| s.map(s.a0(), Rounding::Floor)).map_or(i64::MAX, |m| m.0)
}

/// The ticks of `map`'s source clock whose images may meet `range`, a span of its target clock: every piece's source,
/// one tick wider at the end, as a hull. None where no segment reaches `range`.
pub(crate) fn source_range(map: &ClockMap, range: TickSpan) -> Option<TickSpan> {
    let hull = map.pieces(range).into_iter().map(|p| p.source).reduce(TickSpan::hull)?;
    TickSpan::new(hull.start(), Tick(hull.end().0.saturating_add(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_time::ClockKey;

    fn span(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a), Tick(b)).expect("ordered")
    }

    #[test]
    fn an_offset_moves_items_and_spans_by_its_shift() {
        let map = ClockMap::offset(ClockKey(1), ClockKey(2), Tick(0), Tick(1000));
        assert_eq!(item_times(&map, 5, 9), Some((Tick(1005), Tick(1009), 0)), "item moved");
        assert_eq!(item_times(&map, -1, 9), None, "a start before the segment maps nowhere");
        assert_eq!(
            spans_on(&map, &[span(0, 10), span(20, 30)]),
            vec![span(1000, 1010), span(1020, 1030)],
            "spans moved"
        );
        assert_eq!(first_on(&map, 7), 1007, "a held tick maps");
        assert_eq!(first_on(&map, -50), 1000, "an unheld tick takes the next segment's start");
        assert_eq!(source_range(&map, span(1003, 1005)), Some(span(3, 6)), "source ticks, one wider");
        assert_eq!(source_range(&map, span(-10, 5)), None, "no segment reaches");
    }

    fn sloped(num: u64, den: u64) -> LayerPlace {
        let slope = exact_units::Ratio64::new(num, den).expect("non-zero");
        let segment = eventfull_time::MapSegment::new(Tick(0), None, Tick(1000), slope, 0).expect("not empty");
        let map = ClockMap::new(ClockKey(1), ClockKey(2), vec![segment]).expect("one segment");
        LayerPlace::new(Arc::new(map))
    }

    #[test]
    fn a_layer_place_maps_times_out_and_a_lower_bound_back() {
        let place = LayerPlace::new(Arc::new(ClockMap::offset(ClockKey(1), ClockKey(2), Tick(0), Tick(1000))));
        let item = ItemTimes { ordinal: 3, start: 5, end: 9, flags: 1 };
        assert_eq!(place.times(item), Some(ItemTimes { start: 1005, end: 1009, ..item }), "moved, the rest kept");
        assert_eq!(place.start(-1), None, "a start no segment holds");
        assert_eq!(place.from_track(1005), 5, "an offset goes back exactly");
        assert_eq!(place.from_track(-50), 0, "before the segment: its first tick");
        // two run ticks to a track tick: the first whose image reaches 1001 is 2
        let (half, double) = (sloped(1, 2), sloped(2, 1));
        assert_eq!(half.from_track(1001), 2);
        assert_eq!(half.start(1), Some(1000), "run tick 1 falls short of 1001");
        // a track tick between two images goes to the later
        assert_eq!(double.from_track(1001), 1);
        assert_eq!(double.start(1), Some(1002));
        for (place, t) in [(&half, 1003), (&double, 1007)] {
            let back = place.from_track(t);
            assert!(place.start(back).is_some_and(|s| s >= t), "{t} back to {back} reaches it");
            assert!(place.start(back - 1).is_none_or(|s| s < t), "{t} back to {back} is the first that does");
        }
    }

    #[test]
    fn a_layer_place_moves_a_summary_by_its_hull() {
        let place = sloped(2, 1);
        let s = EventSummary {
            first_start: 1,
            last_start: 4,
            flags: 2,
            latest_end: 6,
            unread: 0,
        };
        let on = place.summary(s).expect("held");
        assert_eq!((on.first_start, on.last_start, on.latest_end, on.flags), (1002, 1008, 1012, 2));
    }

    #[test]
    fn a_layer_place_moves_a_segment_and_keeps_its_items() {
        let place = sloped(2, 1);
        let group = Segment::Group {
            first: 4,
            past: 9,
            count: 5,
            start: 3,
            end: 7,
            flags: 1,
            unread: 2,
        };
        let on = Segment::Group {
            first: 4,
            past: 9,
            count: 5,
            start: 1006,
            end: 1014,
            flags: 1,
            unread: 2,
        };
        assert_eq!(place.segment(group), Some(on));
        let single = Segment::Single { ordinal: 2, start: -1, end: 0, flags: 0 };
        assert_eq!(place.segment(single), None, "a start before the route shows nowhere");
    }
}
