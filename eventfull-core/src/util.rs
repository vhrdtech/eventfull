use std::ops::{Bound, Range, RangeBounds};

use crate::Instant;

/// Convert a range bound produced by range syntax like `..`, `a..`, `..b`, `..=c`, `d..e`, or `f..=g`
/// into a half-open range [start, end).
pub(crate) fn range_bounds_to_range(
    range: impl RangeBounds<Instant>,
    full_range: &Range<Instant>,
) -> Range<Instant> {
    let start = match range.start_bound() {
        Bound::Included(t) => *t,
        Bound::Excluded(t) => Instant(t.0.saturating_add(1)),
        Bound::Unbounded => full_range.start,
    };
    let end = match range.end_bound() {
        Bound::Included(t) => Instant(t.0.saturating_add(1)),
        Bound::Excluded(t) => Instant(t.0.saturating_sub(1)),
        Bound::Unbounded => full_range.end,
    };
    start..end
}
