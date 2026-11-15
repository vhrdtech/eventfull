//! Properties of clock maps: composition agrees with converting step by step, the inverse undoes a map, images round
//! outward, and a query converted through the inverse never misses an item.

use eventfull_time::{At, ClockKey, ClockMap, MapSegment, Ratio64, Refit, Rounding, Tick, TickSpan};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

const A: ClockKey = ClockKey(1);
const B: ClockKey = ClockKey(2);
const C: ClockKey = ClockKey(3);

/// Slopes of real clock pairs: equal rates, ns per µs, µs per ns, 48 kHz and 60000/1001 fps on 1 ns, a fitted drift.
const SLOPES: &[(u64, u64)] = &[
    (1, 1),
    (1000, 1),
    (1, 1000),
    (3, 2),
    (62_500, 3),
    (3, 62_500),
    (50_050_000, 3),
    (1_000_000_007, 999_999_931),
    (999_999_931, 1_000_000_007),
];

fn slope() -> impl Strategy<Value = Ratio64> {
    proptest::sample::select(SLOPES).prop_map(|(n, d)| Ratio64::new(n, d).expect("non-zero"))
}

/// A strictly increasing map of 1 to 4 segments with gaps, its source ticks within ±10^7.
fn map(from: ClockKey, to: ClockKey) -> impl Strategy<Value = ClockMap> {
    (
        -10_000_000_i64..10_000_000,
        -10_000_000_i64..10_000_000,
        proptest::collection::vec((1_i64..2_000_000, 0_i64..500_000, 0_i64..1_000, slope(), 0_u64..3), 1..5),
        any::<bool>(),
    )
        .prop_map(move |(mut a, b_start, parts, open_end)| {
            let mut segments: Vec<MapSegment> = Vec::new();
            let mut b = b_start;
            let n = parts.len();
            for (i, (len, gap, jump, slope, error)) in parts.into_iter().enumerate() {
                let a1 = (i + 1 < n || !open_end).then_some(Tick(a + len));
                let s = MapSegment::new(Tick(a), a1, Tick(b), slope, error).expect("non-empty");
                // the next segment starts above the line at its last tick, plus a jump forward
                let last = s.map(Tick(a + len - 1), Rounding::Floor).expect("fits");
                segments.push(s);
                a += len + gap;
                b = last.0 + 1 + jump;
            }
            ClockMap::new(from, to, segments).expect("built increasing")
        })
}

/// A source tick near the map's segments.
fn near(m: &ClockMap, pick: u64) -> Tick {
    let first = m.segments().first().expect("one segment").a0().0;
    let last = m.segments().last().expect("one segment");
    let end = last.a1().map_or(last.a0().0 + 3_000_000, |t| t.0);
    let span = u64::try_from(end - first + 200).expect("positive");
    Tick(first - 100 + i64::try_from(pick % span).expect("fits"))
}

/// The line of `s` at `a` in f64: exact enough for the tick ranges here (below 2^35, slopes near 1 or simple).
fn line(s: &MapSegment, a: f64) -> f64 {
    let (n, d) = s.slope().parts();
    s.b0().0 as f64 + (a - s.a0().0 as f64) * n as f64 / d as f64
}

proptest! {
    // a fixed seed: the same cases on every run; more of them through PROPTEST_CASES
    #![proptest_config(Config { rng_seed: RngSeed::Fixed(0x0e7e_47f0), failure_persistence: None, cases: 512, ..Config::default() })]

    #[test]
    fn composition_agrees_with_converting_step_by_step(first in map(A, B), second in map(B, C), picks in proptest::collection::vec(any::<u64>(), 64)) {
        let Ok(m) = first.then(&second, Refit::Within(4)) else {
            // only drift composed with drift passes u64 on an open end; both are refused, never rounded
            return Ok(());
        };
        for p in picks {
            let a = near(&first, p);
            let step = first.convert(At::new(A, a), Rounding::Floor).ok().and_then(|b| {
                second.segment_at(b.at.tick).map(|_| ())
            });
            let composed = m.convert(At::new(A, a), Rounding::Floor);
            // where the first line lands in a segment of the second, the composition maps
            prop_assert_eq!(step.is_some(), m.segment_at(a).is_some(), "domain at {:?}", a);
            if let Ok(c) = composed {
                let s1 = first.segment_at(a).expect("mapped");
                let b = line(s1, a.0 as f64);
                let s2 = second.segment_at(Tick(b.floor() as i64)).expect("mapped");
                let truth = line(s2, b);
                let s = m.segment_at(a).expect("mapped");
                let own = line(s, a.0 as f64);
                // the composed line stays within its error bound of the composed lines (inputs carry theirs)
                prop_assert!((own - truth).abs() <= s.error() as f64 + 1e-3 + truth.abs() * 1e-12, "{} vs {} at {:?}, bound {}", own, truth, a, s.error());
                prop_assert_eq!(c.error, s.error());
            }
        }
    }

    #[test]
    fn the_inverse_undoes_a_map(m in map(A, B), picks in proptest::collection::vec(any::<u64>(), 64)) {
        let inv = m.inverse().expect("fits");
        for p in picks {
            let a = near(&m, p);
            let Ok(b) = m.convert(At::new(A, a), Rounding::Floor) else { continue };
            // b = floor(line(a)), so the inverse line at b is at or before a and after a - 1
            let back = inv.convert(b.at, Rounding::Floor).expect("an image is mapped back");
            prop_assert!(back.at.tick <= a, "{:?} -> {:?} -> {:?}", a, b.at.tick, back.at.tick);
            let next = m.segment_at(Tick(back.at.tick.0 + 1));
            if let Some(s) = next {
                prop_assert!(s.map(Tick(back.at.tick.0 + 1), Rounding::Ceil).expect("fits") > b.at.tick);
            }
        }
    }

    #[test]
    fn an_image_rounds_outward_and_partitions_the_span(m in map(A, B), x in any::<u64>(), len in 0_i64..3_000_000) {
        let start = near(&m, x);
        let span = TickSpan::new(start, Tick(start.0 + len)).expect("ordered");
        let img = m.image(span);
        let step = usize::try_from((len / 997).max(1)).expect("fits");
        for t in (span.start().0..span.end().0.max(span.start().0 + 1)).step_by(step) {
            let t = Tick(t);
            let mapped = m.segment_at(t).is_some();
            let gaps = img.unmapped.iter().filter(|g| g.contains(t)).count();
            prop_assert_eq!(gaps, usize::from(!mapped), "tick {:?} is mapped or in exactly one gap", t);
            if mapped {
                let hull = img.hull.expect("something is mapped");
                let lo = m.convert(At::new(A, t), Rounding::Floor).expect("mapped").at.tick;
                let hi = m.convert(At::new(A, t), Rounding::Ceil).expect("mapped").at.tick;
                prop_assert!(hull.start() <= lo && hi <= hull.end(), "{:?}: [{:?}, {:?}] outside {:?}", t, lo, hi, hull);
            }
        }
    }

    #[test]
    fn a_query_through_the_inverse_never_misses_an_item(m in map(A, B), x in any::<u64>(), len in 1_i64..3_000_000) {
        let inv = m.inverse().expect("fits");
        // the query in the target clock, around the image of a source tick
        let centre = m.convert(At::new(A, near(&m, x)), Rounding::Floor).map_or(Tick(0), |b| b.at.tick);
        let q = TickSpan::new(Tick(centre.0 - len / 2), Tick(centre.0 + len / 2 + 1)).expect("ordered");
        let hull = inv.image(q).hull;
        let first = m.segments().first().expect("one").a0().0;
        let step = usize::try_from((len / 499).max(1)).expect("fits");
        for a in (first..first + 3_000_000).step_by(step) {
            let Ok(b) = m.convert(At::new(A, Tick(a)), Rounding::Floor) else { continue };
            if q.contains(b.at.tick) {
                let h = hull.expect("an item is in the query");
                prop_assert!(h.start() <= Tick(a) && Tick(a) < h.end(), "item {} at {:?} outside {:?}", a, b.at.tick, h);
            }
        }
    }
}
