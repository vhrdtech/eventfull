//! Stretches of ticks sorted and apart, the form the axis and the ruler take idle and data stretches in.

use eventfull_time::{Tick, TickSpan};

/// Stretches of ticks sorted by start and apart: each ends before the next starts.
///
/// Built once where the stretches change, then lent to every frame's [TimeAxis](crate::TimeAxis) and ruler, which find
/// the visible ones by bisection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spans(Vec<TickSpan>);

/// No stretches.
pub const NO_SPANS: &Spans = &Spans(Vec::new());

impl Spans {
    /// The stretches of `spans` in order, those that overlap or touch merged into one.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: a merged stretch ends after the start it keeps.
    pub fn new(spans: impl IntoIterator<Item = TickSpan>) -> Self {
        let mut v: Vec<TickSpan> = spans.into_iter().collect();
        v.sort_by_key(|s| s.start());
        let mut out: Vec<TickSpan> = Vec::with_capacity(v.len());
        for s in v {
            match out.last_mut() {
                Some(last) if s.start() <= last.end() => {
                    if s.end() > last.end() {
                        *last = TickSpan::new(last.start(), s.end()).expect("it ends after the start it keeps");
                    }
                }
                _ => out.push(s),
            }
        }
        Self(out)
    }

    /// The stretches, sorted and apart.
    pub fn as_slice(&self) -> &[TickSpan] {
        &self.0
    }

    /// The number of stretches.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The stretches between these, each from one's end to the next one's start: what lies before the first and
    /// after the last is not between two. Two meeting at an instant of these, which holds no tick, join.
    pub fn between(&self) -> Self {
        Self::new(self.0.windows(2).filter_map(|w| TickSpan::new(w.first()?.end(), w.get(1)?.start())))
    }
}

impl FromIterator<TickSpan> for Spans {
    fn from_iter<I: IntoIterator<Item = TickSpan>>(iter: I) -> Self {
        Self::new(iter)
    }
}

/// The stretches of `spans` (sorted and apart) that reach into `lo..=hi`, found by bisection.
pub(crate) fn within(spans: &[TickSpan], lo: Tick, hi: Tick) -> &[TickSpan] {
    let a = spans.partition_point(|s| s.end() < lo);
    let b = spans.partition_point(|s| s.start() <= hi);
    debug_check_apart(spans, a);
    debug_check_apart(spans, b);
    spans.get(a..b.max(a)).unwrap_or_default()
}

/// The first index from `from` on where `before` no longer holds, `before` holding for a prefix of `spans`: a
/// galloping search, cheap when the answer is near `from`.
pub(crate) fn gallop(spans: &[TickSpan], from: usize, before: impl Fn(&TickSpan) -> bool) -> usize {
    let mut step = 1;
    while spans.get(from + step - 1).is_some_and(&before) {
        step *= 2;
    }
    let lo = from + step / 2;
    let hi = (from + step).min(spans.len()).max(lo);
    let at = lo + spans.get(lo..hi).unwrap_or_default().partition_point(before);
    debug_check_apart(spans, at);
    at
}

/// Checks in debug builds that the stretches either side of index `at`, where a bisection or a gallop landed, are in
/// order and apart.
pub(crate) fn debug_check_apart(spans: &[TickSpan], at: usize) {
    if let (Some(a), Some(b)) = (spans.get(at.wrapping_sub(1)), spans.get(at)) {
        debug_assert!(a.end() < b.start(), "spans must be sorted and apart: {a:?} then {b:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a), Tick(b)).expect("ordered")
    }

    #[test]
    fn sorts_and_merges() {
        let x = Spans::new([s(10, 20), s(0, 5), s(5, 7), s(15, 30), s(40, 40), s(31, 35), s(35, 35)]);
        assert_eq!(x.as_slice(), [s(0, 7), s(10, 30), s(31, 35), s(40, 40)]);
        assert!(Spans::new([]).is_empty());
        assert_eq!(NO_SPANS.len(), 0);
        assert_eq!(within(x.as_slice(), Tick(8), Tick(31)), [s(10, 30), s(31, 35)]);
        assert_eq!(gallop(x.as_slice(), 0, |v| v.end() <= Tick(32)), 2);
    }

    #[test]
    fn the_stretches_between() {
        let x = Spans::new([s(0, 7), s(10, 30), s(31, 35), s(40, 40), s(50, 60)]);
        assert_eq!(
            x.between().as_slice(),
            [s(7, 10), s(30, 31), s(35, 50)],
            "each gap, not the ends; an instant joins two"
        );
        assert!(Spans::new([s(0, 7)]).between().is_empty(), "one stretch has nothing between");
        assert!(NO_SPANS.between().is_empty(), "none has nothing between");
    }
}
