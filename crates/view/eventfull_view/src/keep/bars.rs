//! Kept stretches as bars along a lane, and where the window of its rule ends.

use eventfull_core::{FactRef, KeepWindow};
use eventfull_store::KeptSpanOf;
use eventfull_time::{Clock, Tick, TickSpan};

/// The least length of a bar, in points: a stretch of one tick is seen too.
pub const KEPT_BAR_MIN_PX: f64 = 3.0;
/// Bars closer than this are drawn as one, in points.
const JOIN_PX: f64 = 1.0;
/// Nanoseconds of a second.
const NANOS_PER_S: u128 = 1_000_000_000;

/// The kept stretches of a lane, in order, ready to be drawn at any zoom.
///
/// [Self::bars] takes as many steps as bars fit on the lane, however many stretches there are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptSpans {
    /// By their start.
    spans: Vec<KeptSpanOf>,
    /// The latest end of each and all before it.
    reach: Vec<Tick>,
}

/// The kept stretch under a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptUnder {
    /// The one that starts last.
    pub of: FactRef,
    /// Its ticks, on the clock of the lane.
    pub span: TickSpan,
    /// How many others lie there.
    pub others: usize,
}

impl KeptSpans {
    /// Takes `spans` in place of those it has, in any order.
    pub fn fill(&mut self, spans: impl IntoIterator<Item = KeptSpanOf>) {
        self.spans.clear();
        self.spans.extend(spans);
        self.spans.sort_by_key(|k| (k.span.start(), k.span.end()));
        self.reach.clear();
        let mut reach = Tick(i64::MIN);
        self.reach.extend(self.spans.iter().map(|k| {
            reach = reach.max(k.span.end());
            reach
        }));
    }

    /// How many it has.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Whether it has none.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Fills `out` with the bars of a lane `len_px` long, from and to in points, in order: `along` is where a tick lies, held to
    /// the lane. Stretches that overlap or nearly touch are one bar.
    pub fn bars(&self, along: impl Fn(Tick) -> f64, len_px: f64, out: &mut Vec<(f64, f64)>) {
        out.clear();
        let mut k = self.reach.partition_point(|t| along(*t) <= 0.0);
        while let Some(first) = self.spans.get(k) {
            let from = along(first.span.start());
            if from >= len_px {
                return;
            }
            let mut to = (from + KEPT_BAR_MIN_PX).max(self.reach.get(k).map_or(from, |t| along(*t)));
            let mut next = k + 1;
            loop {
                let rest = self.spans.get(next..).unwrap_or_default();
                let joined = rest.partition_point(|s| along(s.span.start()) <= to + JOIN_PX);
                if joined == 0 {
                    break;
                }
                next += joined;
                to = to.max(self.reach.get(next - 1).map_or(to, |t| along(*t)));
            }
            k = next;
            out.push((from, to.min(len_px)));
        }
    }

    /// The stretch whose bar lies at `at` points, `along` as [Self::bars] takes it.
    pub fn under(&self, along: impl Fn(Tick) -> f64, at: f64) -> Option<KeptUnder> {
        let started = self.spans.partition_point(|k| along(k.span.start()) <= at + JOIN_PX);
        let before = self.spans.iter().zip(&self.reach).take(started).rev();
        // a bar is drawn longer than a short stretch is
        let from = at - KEPT_BAR_MIN_PX;
        let mut there = before.take_while(|(_, reach)| along(**reach) >= from).filter(|(k, _)| along(k.span.end()) >= from);
        let (k, _) = there.next()?;
        Some(KeptUnder { of: k.of, span: k.span, others: there.count() })
    }
}

/// Where the window of a rule ends, on the track's `clock`: data that gets older than it goes next, unless it is kept.
///
/// `live` is how far the track is recorded, `gone_to` where the newest stretch ends that went. A window of bytes alone has no
/// edge until something went.
pub fn window_edge(window: &KeepWindow, clock: &Clock, live: Option<Tick>, gone_to: Option<Tick>) -> Option<Tick> {
    let by_age = window.age.zip(live).and_then(|(age, live)| {
        let (num, den) = clock.ticks_per_second()?.parts();
        let ticks = u128::from(age.get()).checked_mul(u128::from(num))? / (u128::from(den) * NANOS_PER_S);
        Some(Tick(live.0.checked_sub(i64::try_from(ticks).ok()?)?))
    });
    by_age.max(gone_to)
}

#[cfg(test)]
mod tests {
    use eventfull_core::RunId;
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::{Bytes, Magnitude, Nanos};

    use super::*;

    fn kept(n: u64, from: i64, to: i64) -> KeptSpanOf {
        let run = RunId { record: [1; 16], nonce: 1 };
        let span = TickSpan::new(Tick(from), Tick(to)).expect("ordered");
        KeptSpanOf { of: FactRef { run, ordinal: n }, span }
    }

    fn of(spans: impl IntoIterator<Item = KeptSpanOf>) -> KeptSpans {
        let mut out = KeptSpans::default();
        out.fill(spans);
        out
    }

    /// A lane of 1000 points, `per_px` ticks each, from tick 0.
    fn along(per_px: f64) -> impl Fn(Tick) -> f64 {
        move |t| (t.0 as f64 / per_px).clamp(0.0, 1000.0)
    }

    #[test]
    fn stretches_apart_are_bars_apart_and_those_that_overlap_are_one() {
        let k = of([kept(1, 100, 200), kept(0, 10, 20), kept(2, 150, 260), kept(3, 500, 500)]);
        let mut bars = Vec::new();
        k.bars(along(1.0), 1000.0, &mut bars);
        assert_eq!(bars, [(10.0, 20.0), (100.0, 260.0), (500.0, 503.0)], "one of a tick is as long as is seen");
    }

    #[test]
    fn only_those_in_view_are_bars() {
        let k = of([kept(0, -500, -10), kept(1, -50, 5), kept(2, 990, 2000), kept(3, 3000, 3100)]);
        let mut bars = Vec::new();
        k.bars(along(1.0), 1000.0, &mut bars);
        assert_eq!(bars, [(0.0, 5.0), (990.0, 1000.0)]);
    }

    /// As many stretches as a run may have make no more bars than there is room for, and take as few steps.
    #[test]
    fn many_stretches_make_few_bars_in_few_steps() {
        let k = of((0..4096).map(|n| kept(n, 1000 * i64::try_from(n).expect("small"), 1000 * i64::try_from(n).expect("small") + 400)));
        let steps = std::cell::Cell::new(0_usize);
        let counted = |t: Tick| {
            steps.set(steps.get() + 1);
            along(4096.0)(t)
        };
        let mut bars = Vec::new();
        k.bars(counted, 1000.0, &mut bars);
        assert!((1..=1000).contains(&bars.len()), "{}", bars.len());
        assert!(steps.get() < 40_000, "a search per point, not a walk: {}", steps.get());
        k.bars(along(1.0), 1000.0, &mut bars);
        assert_eq!(bars, [(0.0, 400.0)], "zoomed in, the one in view");
    }

    #[test]
    fn a_point_is_over_the_stretch_that_starts_last() {
        let k = of([kept(0, 0, 900), kept(1, 100, 200), kept(2, 150, 160)]);
        let at = |px: f64| k.under(along(1.0), px).map(|u| (u.of.ordinal, u.others));
        assert_eq!(at(155.0), Some((2, 2)));
        assert_eq!(at(190.0), Some((1, 1)));
        assert_eq!(at(500.0), Some((0, 0)));
        assert_eq!(at(950.0), None);
    }

    #[test]
    fn the_edge_is_the_age_behind_the_live_end_and_never_before_what_went() {
        let rate = Rate::new(Magnitude::ratio(1_000, 1));
        let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "ms".to_owned()).expect("a clock");
        let age = KeepWindow { age: Some(Nanos::new(60_000_000_000)), bytes: None };
        let bytes = KeepWindow { age: None, bytes: Some(Bytes::new(1)) };
        assert_eq!(window_edge(&age, &clock, Some(Tick(100_000)), None), Some(Tick(40_000)));
        assert_eq!(window_edge(&age, &clock, Some(Tick(100_000)), Some(Tick(70_000))), Some(Tick(70_000)));
        assert_eq!(window_edge(&age, &clock, None, None), None);
        assert_eq!(window_edge(&bytes, &clock, Some(Tick(100_000)), None), None, "nothing went yet");
        assert_eq!(window_edge(&bytes, &clock, Some(Tick(100_000)), Some(Tick(5))), Some(Tick(5)));
    }
}
