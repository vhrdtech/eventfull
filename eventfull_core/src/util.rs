use std::ops::{Bound, RangeBounds, RangeInclusive};

use crate::time::Instant;

/// Convert a range bound produced by range syntax like `..`, `a..`, `..b`, `..=c`, `d..e`, or `f..=g`
/// into a closed range `[start, end]`.
pub(crate) fn range_bounds_to_range(
    range: impl RangeBounds<Instant>,
    full_range: RangeInclusive<Instant>,
) -> RangeInclusive<Instant> {
    let start = match range.start_bound() {
        Bound::Included(t) => *t,
        Bound::Excluded(t) => Instant(t.0.saturating_add(1)),
        Bound::Unbounded => *full_range.start(),
    };
    let end = match range.end_bound() {
        Bound::Included(t) => Instant(t.0),
        Bound::Excluded(t) => Instant(t.0.saturating_sub(1)),
        Bound::Unbounded => *full_range.end(),
    };
    start..=end
}

pub(crate) fn clamp_to_range(
    src: RangeInclusive<Instant>,
    dst: RangeInclusive<Instant>,
) -> RangeInclusive<Instant> {
    let start = if src.start() < dst.start() {
        dst.start()
    } else {
        src.start()
    };
    let end = if src.end() > dst.end() {
        dst.end()
    } else {
        src.end()
    };
    *start..=*end
}

// Linearly remap a timestamp from time range to index range,
// so that when `x <= from.start()` returns `to.start()` and when `x >= from.end()` returns `to.end()`.
// pub(crate) fn remap_clamp(
//     x: Instant,
//     from: impl Into<RangeInclusive<Instant>>,
//     to: impl Into<RangeInclusive<usize>>,
// ) -> usize {
//     let from = from.into();
//     let to = to.into();
//     if x <= *from.start() {
//         *to.start()
//     } else if x >= *from.end() {
//         *to.end()
//     } else {
//         let to_span = (to.end() - to.start()) as i64;
//         let t = (to_span * (x.0 - from.start().0)) / (from.end().0 - from.start().0);
//         usize::try_from(t).unwrap()
//     }
// }

#[cfg(test)]
mod tests {

    // #[test]
    // fn remap_clamp_sanity() {
    //     assert_eq!(
    //         remap_clamp(Instant(-10), Instant(0)..=Instant(100), 0..=10),
    //         0
    //     );
    //     assert_eq!(
    //         remap_clamp(Instant(0), Instant(0)..=Instant(100), 0..=10),
    //         0
    //     );
    //     assert_eq!(
    //         remap_clamp(Instant(101), Instant(0)..=Instant(100), 0..=10),
    //         10
    //     );
    //     assert_eq!(
    //         remap_clamp(Instant(50), Instant(0)..=Instant(100), 0..=10),
    //         5
    //     );
    //     assert_eq!(
    //         remap_clamp(Instant(5), Instant(0)..=Instant(10), 0..=100),
    //         50
    //     );
    // }
}
