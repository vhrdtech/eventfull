//! A layer on another clock than its track's, placed on the track's clock through the route of the clock graph
//! (CORE-196).
//!
//! The route is a two-way map from the layer's clock to the track's: strictly increasing, so it keeps the order of
//! items. An item's start maps by the segment holding it, rounded down; its end by its own segment, else by the start
//! segment's line, rounded up. A span maps to the hull of its image, rounded outward. A tick no segment holds maps
//! nowhere: an item starting there doesn't show.

use eventfull_time::{ClockMap, Rounding, Tick, TickSpan};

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
}
