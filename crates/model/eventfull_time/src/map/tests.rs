use alloc::vec;

use super::*;

const A: ClockKey = ClockKey(1);
const B: ClockKey = ClockKey(2);
const C: ClockKey = ClockKey(3);

fn ratio(num: u64, den: u64) -> Ratio64 {
    Ratio64::new(num, den).expect("non-zero")
}

fn seg(a0: i64, a1: Option<i64>, b0: i64, num: u64, den: u64, error: u64) -> MapSegment {
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), ratio(num, den), error).expect("non-empty")
}

fn span(start: i64, end: i64) -> TickSpan {
    TickSpan::new(Tick(start), Tick(end)).expect("ordered")
}

#[test]
fn a_segment_maps_with_a_named_rounding() {
    // 60000/1001 fps media ticks to ns: 1001/60000 s per tick, 50050000/3 ns
    let s = seg(0, None, 1_000, 50_050_000, 3, 0);
    assert_eq!(s.map_exact(Tick(3)), Some(Tick(50_051_000)));
    assert_eq!(s.map_exact(Tick(1)), None);
    assert_eq!(s.map(Tick(1), Rounding::Floor), Some(Tick(16_684_333)));
    assert_eq!(s.map(Tick(1), Rounding::Ceil), Some(Tick(16_684_334)));
    assert_eq!(s.map(Tick(-1), Rounding::Floor), None, "before the segment");
    assert_eq!(MapSegment::new(Tick(5), Some(Tick(5)), Tick(0), Ratio64::ONE, 0), None);
}

#[test]
fn a_map_is_ordered_and_strictly_increasing() {
    let ok = ClockMap::new(A, B, vec![seg(0, Some(10), 0, 1, 1, 0), seg(20, None, 10, 1, 1, 0)]);
    assert!(ok.is_ok(), "a gap, then a segment going on from the end of the first line");
    assert_eq!(
        ClockMap::new(A, B, vec![seg(0, Some(10), 0, 1, 1, 0), seg(5, None, 100, 1, 1, 0)]),
        Err(MapError::Unordered { index: 1 })
    );
    assert_eq!(
        ClockMap::new(A, B, vec![seg(0, None, 0, 1, 1, 0), seg(5, None, 100, 1, 1, 0)]),
        Err(MapError::Unordered { index: 1 })
    );
    // a wall clock stepped back by 5: refused, the step is a gap or a new clock
    assert_eq!(
        ClockMap::new(A, B, vec![seg(0, Some(10), 0, 1, 1, 0), seg(10, None, 5, 1, 1, 0)]),
        Err(MapError::NotIncreasing { index: 1 })
    );
    // slope 3/2 is at 13.5 on the last tick 9: a next start at 14 increases, at 13 it doesn't
    assert!(ClockMap::new(A, B, vec![seg(0, Some(10), 0, 3, 2, 0), seg(10, None, 14, 1, 1, 0)]).is_ok());
    assert_eq!(
        ClockMap::new(A, B, vec![seg(0, Some(10), 0, 3, 2, 0), seg(10, None, 13, 1, 1, 0)]),
        Err(MapError::NotIncreasing { index: 1 })
    );
}

#[test]
fn convert_says_what_is_unmapped() {
    let m = ClockMap::new(A, B, vec![seg(0, Some(10), 100, 1, 1, 2), seg(20, None, 200, 1, 1, 3)]).expect("valid");
    assert_eq!(m.convert(At::new(A, Tick(5)), Rounding::Floor), Ok(Mapped { at: At::new(B, Tick(105)), error: 2 }));
    assert_eq!(m.convert(At::new(A, Tick(15)), Rounding::Floor), Err(ConvertError::Unmapped { tick: Tick(15) }));
    assert_eq!(m.convert(At::new(A, Tick(-1)), Rounding::Floor), Err(ConvertError::Unmapped { tick: Tick(-1) }));
    assert_eq!(
        m.convert(At::new(B, Tick(5)), Rounding::Floor),
        Err(ConvertError::WrongClock { expected: A, got: B })
    );
    assert_eq!(m.convert(At::new(A, Tick(25)), Rounding::Floor).map(|p| p.at.tick), Ok(Tick(205)));
}

#[test]
fn the_inverse_is_exact() {
    let m = ClockMap::new(A, B, vec![seg(0, Some(7), 10, 3, 2, 4), seg(7, None, 30, 1, 1, 0)]).expect("valid");
    let inv = m.inverse().expect("fits");
    assert_eq!(inv.from(), B);
    let s = inv.segments().first().expect("one");
    // b in [10, ceil(10 + 7·3/2)) = [10, 21), slope 2/3, error 4·2/3 rounded up
    assert_eq!((s.a0(), s.a1(), s.b0(), s.slope(), s.error()), (Tick(10), Some(Tick(21)), Tick(0), ratio(2, 3), 3));
    for a in 0..40 {
        let b = m.convert(At::new(A, Tick(a)), Rounding::Floor).expect("mapped").at;
        let back = inv.convert(b, Rounding::Floor).expect("mapped").at.tick;
        assert!(back.0 <= a, "{a} -> {b:?} -> {back:?}");
    }
    assert_eq!(inv.inverse().expect("fits").segments().get(1), m.segments().get(1));
}

#[test]
fn an_image_rounds_outward_and_lists_gaps() {
    let m = ClockMap::new(A, B, vec![seg(0, Some(10), 0, 1, 3, 0), seg(20, Some(30), 100, 1, 3, 0)]).expect("valid");
    let img = m.image(span(-5, 25));
    // [0, 10) lands on [0, 10/3), [20, 25) on [100, 100 + 5/3): outward [0, 102)
    assert_eq!(img.hull, Some(span(0, 102)));
    assert_eq!(img.unmapped, vec![span(-5, 0), span(10, 20)]);
    let inst = m.image(TickSpan::instant(Tick(4)));
    assert_eq!(inst.hull, Some(span(1, 2)));
    let none = m.image(TickSpan::instant(Tick(15)));
    assert_eq!((none.hull, none.unmapped), (None, vec![TickSpan::instant(Tick(15))]));
    let tail = m.image(span(25, 40));
    assert_eq!((tail.hull, tail.unmapped), (Some(span(101, 104)), vec![span(30, 40)]));
}

#[test]
fn composition_of_exact_maps_is_exact() {
    // a 60000 Hz media time base, then its ns host clock, then wall time 10^12 ns later
    let media = ClockMap::new(A, B, vec![seg(0, None, 5_000, 50_000, 3, 0)]).expect("valid");
    let wall = ClockMap::offset(B, C, Tick(0), Tick(1_000_000_000_000));
    let m = media.then(&wall, Refit::Refuse).expect("composes");
    assert_eq!((m.from(), m.to()), (A, C));
    let s = m.segments().first().expect("one");
    assert_eq!((s.a0(), s.b0(), s.slope(), s.error()), (Tick(0), Tick(1_000_000_005_000), ratio(50_000, 3), 0));
    assert_eq!(m.convert(At::new(A, Tick(60_000)), Rounding::Floor).map(|p| p.at.tick), Ok(Tick(1_001_000_005_000)));
    assert_eq!(media.then(&media, Refit::Refuse), Err(ComposeError::ClockMismatch { to: B, from: A }));
}

#[test]
fn composition_splits_at_the_second_maps_segments_and_adds_errors() {
    let first = ClockMap::new(A, B, vec![seg(0, None, 0, 2, 1, 3)]).expect("valid");
    let second = ClockMap::new(B, C, vec![seg(0, Some(11), 0, 1, 2, 1), seg(11, None, 100, 1, 2, 0)]).expect("valid");
    let m = first.then(&second, Refit::Refuse).expect("composes");
    // a in [0, 6) lands in [0, 11), a in [6, ..) in [11, ..)
    let [s0, s1] = m.segments() else { panic!("two segments: {m:?}") };
    assert_eq!((s0.a0(), s0.a1(), s0.b0(), s0.slope()), (Tick(0), Some(Tick(6)), Tick(0), Ratio64::ONE));
    // error 1 + 3 · 1/2 = 2.5, rounded up
    assert_eq!(s0.error(), 3);
    // second segment at a = 6: b = 12, c = 100 + (12 - 11)/2 = 100.5, rounded to even 100, error 0 + 1.5 + 0.5
    assert_eq!((s1.a0(), s1.a1(), s1.b0(), s1.error()), (Tick(6), None, Tick(100), 2));
}

#[test]
fn a_slope_past_u64_is_refused_or_refitted_with_its_error() {
    let p1 = 18_446_744_073_709_551_557; // the largest prime below 2^64
    let p2 = 18_446_744_073_709_551_533;
    let first = ClockMap::new(A, B, vec![seg(0, Some(1_000_000), 0, p1, p2, 0)]).expect("valid");
    let second = ClockMap::new(B, C, vec![seg(0, None, 0, p1, p2, 0)]).expect("valid");
    assert_eq!(first.then(&second, Refit::Refuse), Err(ComposeError::SlopeOverflow { first: 0, second: 0 }));
    let m = first.then(&second, Refit::Within(1)).expect("refits");
    let s = m.segments().first().expect("one");
    assert!(s.error() <= 1, "the refit costs at most a tick over 10^6 ticks: {}", s.error());
    // a segment to the end can't be refitted: its cost has no bound
    assert_eq!(
        second.then(&ClockMap::new(C, A, vec![seg(0, None, 0, p1, p2, 0)]).expect("valid"), Refit::Within(1_000)),
        Err(ComposeError::SlopeOverflow { first: 0, second: 0 })
    );
}

#[test]
fn a_path_names_its_clocks() {
    let ab = ClockMap::offset(A, B, Tick(0), Tick(10));
    let bc = ClockMap::new(B, C, vec![seg(0, None, 0, 1000, 1, 1)]).expect("valid");
    let path = MapPath::compose(&ab, core::slice::from_ref(&bc), Refit::Refuse).expect("composes");
    assert_eq!(path.clocks(), &[A, B, C]);
    assert_eq!(
        path.map().convert(At::new(A, Tick(1)), Rounding::Floor),
        Ok(Mapped { at: At::new(C, Tick(11_000)), error: 1 })
    );
}

#[test]
fn manual_segments_replace_the_estimated_map_where_they_lie() {
    let estimated = ClockMap::new(A, B, vec![seg(0, Some(100), 1_000, 3, 2, 0), seg(100, None, 1_200, 1, 1, 2)]).expect("increasing");
    let manual = [seg(10, Some(20), 1_014, 1, 1, 0), seg(150, Some(160), 1_250, 1, 1, 0)];
    let map = estimated.with_manual(&manual).expect("increasing");
    let ranges: Vec<(i64, Option<i64>, i64, u64)> =
        map.segments().iter().map(|s| (s.a0().0, s.a1().map(|t| t.0), s.b0().0, s.error())).collect();
    assert_eq!(
        ranges,
        vec![
            (0, Some(10), 1_000, 0),
            (10, Some(20), 1_014, 0),
            // 1000 + 20 * 3/2: exact
            (20, Some(100), 1_030, 0),
            (100, Some(150), 1_200, 2),
            (150, Some(160), 1_250, 0),
            (160, None, 1_260, 2),
        ]
    );
    let odd = estimated.with_manual(&[seg(0, Some(11), 1_000, 3, 2, 0)]).expect("increasing");
    let after = odd.segment_at(Tick(11)).expect("mapped");
    assert_eq!((after.b0(), after.error()), (Tick(1_016), 1), "1016.5 rounded down, the bound one tick wider");
    assert_eq!(
        estimated.with_manual(&[seg(10, Some(20), 0, 1, 1, 0)]),
        Err(MapError::NotIncreasing { index: 1 }),
        "a manual segment that goes back"
    );
    assert_eq!(estimated.with_manual(&[]), Ok(estimated.clone()));
}

#[test]
fn a_one_way_map_maps_a_replay_and_has_no_inverse() {
    // video ticks [0, 100) show source [1000, 1100); [100, 150) replay source [1040, 1090) at half speed... and
    // [150, ..) go on from source 1100
    let segments = vec![
        seg(0, Some(100), 1_000, 1, 1, 0),
        seg(100, Some(200), 1_040, 1, 2, 0),
        seg(200, None, 1_100, 1, 1, 0),
    ];
    assert_eq!(ClockMap::new(A, B, segments.clone()), Err(MapError::NotIncreasing { index: 1 }));
    let m = ClockMap::one_way(A, B, segments).expect("ordered sources");
    assert!(m.is_one_way());
    assert_eq!(m.inverse(), Err(MapError::OneWay));
    assert_eq!(m.convert(At::new(A, Tick(50)), Rounding::Floor).map(|p| p.at.tick), Ok(Tick(1_050)));
    assert_eq!(m.convert(At::new(A, Tick(120)), Rounding::Floor).map(|p| p.at.tick), Ok(Tick(1_050)));
    assert_eq!(
        ClockMap::one_way(A, B, vec![seg(0, Some(10), 0, 1, 1, 0), seg(5, None, 0, 1, 1, 0)]),
        Err(MapError::Unordered { index: 1 }),
        "source ranges still may not overlap"
    );
    // source 1050 is shown twice: the pieces over [1045, 1055) are two, one per showing
    let pieces = m.pieces(span(1_045, 1_055));
    let got: Vec<(usize, TickSpan)> = pieces.iter().map(|p| (p.index, p.source)).collect();
    assert_eq!(got, vec![(0, span(45, 55)), (1, span(110, 130))]);
    assert!(m.pieces(span(2_000, 2_010)).iter().all(|p| p.index == 2));
    assert_eq!(m.pieces(span(0, 900)), vec![]);
}

#[test]
fn pieces_of_a_two_way_map_are_its_inverse_image() {
    let m = ClockMap::new(A, B, vec![seg(0, Some(10), 0, 1, 3, 0), seg(20, Some(30), 100, 3, 1, 0)]).expect("valid");
    let inv = m.inverse().expect("fits");
    for (lo, hi) in [(0, 2), (1, 4), (0, 200), (3, 101), (101, 105), (50, 60)] {
        let q = span(lo, hi);
        let pieces = m.pieces(q);
        let hull = pieces.iter().map(|p| p.source).reduce(|a, b| a.hull(b));
        // the inverse's image is cut to whole source segments, so the hull of the pieces sits inside it
        let image = inv.image(q).hull;
        match (hull, image) {
            (Some(h), Some(i)) => assert!(i.start() <= h.start() && h.end() <= i.end(), "{q:?}: {h:?} in {i:?}"),
            (None, None) => {}
            other => panic!("{q:?}: {other:?}"),
        }
        // every source tick landing in the query is in a piece
        for a in -5..40 {
            let Ok(p) = m.convert(At::new(A, Tick(a)), Rounding::Floor) else {
                continue;
            };
            if q.contains(p.at.tick) {
                assert!(pieces.iter().any(|x| x.source.contains(Tick(a))), "{q:?}: tick {a} lands in it");
            }
        }
    }
}

/// A clock of 1 fs ticks counts about 2 h 34 min: a longer view in nanoseconds ends past its last tick, and shows what the clock has.
#[test]
fn a_view_past_the_last_tick_of_a_fine_clock_shows_the_rest() {
    let fine = ClockMap::new(A, B, vec![seg(0, None, 1_000, 1, 1_000_000, 0)]).expect("valid");
    let day = 86_400_000_000_000;
    let source = |q: TickSpan| fine.pieces(q).first().map(|p| p.source);
    assert_eq!(source(span(0, day)), Some(span(0, i64::MAX)));
    assert_eq!(source(span(2_000, day)), Some(span(1_000_000_000, i64::MAX)));
    assert_eq!(source(span(day, 2 * day)), None, "all of it lies past the last tick");
    let inverse = fine.inverse().expect("two-way");
    for q in [span(0, day), span(2_000, day), span(day, 2 * day)] {
        assert_eq!(inverse.image(q).hull, source(q), "{q:?}");
    }
}

#[test]
fn composing_with_a_one_way_map_is_one_way() {
    let edit = ClockMap::one_way(A, B, vec![seg(0, Some(10), 100, 1, 1, 0), seg(10, Some(20), 100, 1, 1, 0)]).expect("valid");
    let wall = ClockMap::new(B, C, vec![seg(0, None, 5_000, 2, 1, 1)]).expect("valid");
    let m = edit.then(&wall, Refit::Refuse).expect("composes");
    assert!(m.is_one_way());
    assert_eq!(m.convert(At::new(A, Tick(3)), Rounding::Floor), m.convert(At::new(A, Tick(13)), Rounding::Floor));
    assert_eq!(m.convert(At::new(A, Tick(13)), Rounding::Floor).map(|p| (p.at.tick, p.error)), Ok((Tick(5_206), 1)));
    let before = ClockMap::offset(C, A, Tick(0), Tick(0));
    assert!(before.then(&edit, Refit::Refuse).expect("composes").is_one_way());
    let manual = edit.with_manual(&[seg(5, Some(15), 200, 1, 1, 0)]).expect("one-way takes any order");
    assert!(manual.is_one_way());
}

#[test]
fn order_counts_both_error_bounds() {
    let p = |tick: i64, error: u64| Mapped { at: At::new(B, Tick(tick)), error };
    assert_eq!(p(100, 2).order(&p(105, 2)), Some(TimeOrder::Before));
    assert_eq!(p(100, 3).order(&p(105, 2)), Some(TimeOrder::Within));
    assert_eq!(p(105, 0).order(&p(100, 4)), Some(TimeOrder::After));
    assert_eq!(p(100, 0).order(&Mapped::exact(At::new(B, Tick(100)))), Some(TimeOrder::Within));
    assert_eq!(p(100, 0).order(&Mapped::exact(At::new(A, Tick(200)))), None);
}
