//! Lanes laid out: levels, zoom, pans, signals still written, gaps, buses.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_signal::{GapCause, LevelsBuf, MemorySignal, SignalRead};
use eventfull_signal_testkit::Random;
use eventfull_signal_view::{LogicLane, LogicRow, LogicScratch, Look, MARK_MIN_PX, MarkKind, Told, ValueStyle, at_tick, look_of};
use eventfull_time::Tick;

use crate::model::{Counted, axis, clock, info, lay_out, levels, row, signal, view};

fn looks(lane: &LogicLane) -> Vec<(f64, f64, Look)> {
    lane.pieces().iter().map(|p| (p.along0.round(), p.along1.round(), p.look)).collect()
}

#[test]
fn every_level_has_its_look_where_it_lies() {
    let told = [
        (10, "1"),
        (20, "Z"),
        (30, "X"),
        (40, "L"),
        (50, "H"),
        (60, "W"),
        (70, "U"),
        (80, "-"),
        (90, "0"),
    ];
    let looks_of = |ticks: i64| {
        let lane = lay_out(&mut [row(signal("0", &told, 1_000))], &axis(0, ticks, 1_000.0));
        looks(&lane)
    };
    let all = [
        Look::Low,
        Look::High,
        Look::Open,
        Look::Unknown,
        Look::WeakLow,
        Look::WeakHigh,
        Look::WeakUnknown,
        Look::Unknown,
        Look::Unknown,
        Look::Low,
    ];
    let expected: Vec<_> = all.iter().enumerate().map(|(i, l)| (i as f64 * 100.0, (i + 1) as f64 * 100.0, *l)).collect();
    assert_eq!(looks_of(100), expected);
}

#[test]
fn edges_far_apart_are_edges_at_any_zoom() {
    let told = [(200_000, "1"), (400_000, "0"), (600_000, "X"), (700_000, "1")];
    for ticks in [1_000_000, 900_000, 2_000_000] {
        let lane = lay_out(&mut [row(signal("0", &told, 1_000_000))], &axis(0, ticks, 1_000.0));
        let looks: Vec<Look> = lane.pieces().iter().map(|p| p.look).collect();
        assert_eq!(looks, [Look::Low, Look::High, Look::Low, Look::Unknown, Look::High], "{ticks} ticks");
        let at = 200_000.0 * 1_000.0 / ticks as f64;
        assert!((lane.pieces()[1].along0 - at).abs() <= 1.0, "the edge is within a point of its tick");
        assert!(lane.marks().is_empty(), "no mark where the level has room");
    }
}

/// A clock of a million changes, every 10 ticks, at `lone` for one of them.
fn busy(lone: &str) -> MemorySignal {
    let told: Vec<(i64, &str)> = (1..=1_000_000)
        .map(|i| (i * 10, if i == 654_321 { lone } else { ["0", "1"][i as usize % 2] }))
        .collect();
    signal("0", &told, 10_000_010)
}

#[test]
fn a_lone_x_or_z_in_a_million_changes_is_seen_zoomed_out() {
    for (lone, kind) in [
        ("X", MarkKind::Unknown),
        ("Z", MarkKind::Open),
        ("U", MarkKind::Unknown),
        ("W", MarkKind::Unknown),
    ] {
        let mut rows = [row(busy(lone))];
        for (ticks, len_px) in [(10_000_000, 1_000.0), (30_000_000, 700.0), (8_000_000, 1_900.0)] {
            let lane = lay_out(&mut rows, &axis(0, ticks, len_px));
            let [mark] = lane.marks() else {
                panic!("one mark, not {:?}", lane.marks())
            };
            let at = 6_543_210.0 * len_px / ticks as f64;
            assert_eq!(mark.kind, kind);
            assert!(mark.along0 <= at + 1.0, "it starts at the level");
            assert!(mark.along1 >= at, "it covers the level");
            assert!((MARK_MIN_PX..=6.0).contains(&(mark.along1 - mark.along0)), "a narrow mark");
            assert!(lane.pieces().len() < 10, "changes too close are one piece, not {}", lane.pieces().len());
        }
    }
}

#[test]
fn a_change_taken_back_within_its_tick_is_a_mark() {
    let lane = lay_out(&mut [row(signal("0", &[(50, "1"), (50, "0"), (70, "X"), (70, "0")], 100))], &axis(0, 100, 1_000.0));
    let marks: Vec<_> = lane.marks().iter().map(|m| (m.kind, m.along0, m.along1)).collect();
    assert_eq!(marks, [(MarkKind::Pulse, 498.5, 501.5), (MarkKind::Unknown, 698.5, 701.5)]);
    assert!(lane.pieces().iter().all(|p| p.look == Look::Low), "it settles at 0");
}

#[test]
fn what_is_not_known_is_a_gap_and_before_the_start_nothing() {
    let mut lost = MemorySignal::new(info(1)).expect("a signal");
    levels("1", |l| lost.start(Tick(2_000), l)).expect("a start");
    lost.lose(Tick(4_000), GapCause::Damaged).expect("a gap");
    levels("0", |l| lost.start(Tick(6_000), l)).expect("a start");
    lost.hold_to(Tick(8_000)).expect("in order");
    let mut rows = [row(lost)];
    for (ticks, len_px) in [(10_000, 1_000.0), (10_000, 20_000.0)] {
        let lane = lay_out(&mut rows, &axis(0, ticks, len_px));
        let scale = len_px / 10.0;
        let expected = [
            (2.0, 4.0, Look::High),
            (4.0, 6.0, Look::Gap(Some(GapCause::Damaged))),
            (6.0, 8.0, Look::Low),
        ];
        let found: Vec<_> = lane.pieces().iter().filter(|p| p.along1 - p.along0 > 2.0).collect();
        assert_eq!(found.len(), expected.len(), "{:?}", lane.pieces());
        for (piece, (from, to, look)) in found.iter().zip(expected) {
            assert_eq!(piece.look, look);
            assert!((piece.along0 - from * scale).abs() <= 2.0, "{piece:?} starts at {from}");
            assert!((piece.along1 - to * scale).abs() <= 2.0, "{piece:?} ends at {to}");
        }
    }
}

/// A random signal of `width` wires told up to about `len` changes, with gaps.
pub fn random(random: &mut Random, width: usize, len: usize) -> MemorySignal {
    let letters = ["0", "1", "0", "1", "Z", "X", "L", "H", "W", "U", "-"];
    let value = |random: &mut Random| -> String { (0..width).map(|_| letters[random.below(letters.len())]).collect() };
    let mut signal = MemorySignal::new(info(width as u32)).expect("a signal");
    let mut tick = random.below(3_000) as i64;
    levels(&value(random), |l| signal.start(Tick(tick), l)).expect("a start");
    for _ in 0..len {
        tick += [1, 7, 300, 5_000][random.below(4)] + random.below(40) as i64;
        if random.one_in(30) {
            signal.lose(Tick(tick), GapCause::Lost).expect("in order");
            tick += 1 + random.below(4_000) as i64;
            levels(&value(random), |l| signal.start(Tick(tick), l)).expect("a start");
        } else {
            levels(&value(random), |l| signal.change(Tick(tick), l)).expect("a change");
        }
    }
    signal.hold_to(Tick(tick + 500)).expect("in order");
    signal
}

/// Every level a lane shows is the signal's there, and every X and Z of the signal is shown.
fn check(signal: &MemorySignal, row: &mut LogicRow, (from, ticks, len_px): (i64, i64, f64)) {
    let lane = lay_out(std::slice::from_mut(row), &axis(from, ticks, len_px));
    let px_of = |t: i64| (t - from) as f64 * len_px / ticks as f64;
    let (width, mut buf) = (signal.info().width.get(), LevelsBuf::default());
    for piece in lane.pieces().iter().filter(|p| p.look.is_level() && p.along1 - p.along0 > 3.0) {
        for along in [piece.along0 + 1.2, f64::midpoint(piece.along0, piece.along1), piece.along1 - 1.2] {
            let tick = from + (along * ticks as f64 / len_px) as i64;
            let told = at_tick(signal, Tick(tick), &mut buf).expect("it reads");
            assert!(matches!(told, Told::Level { .. }), "{told:?} at {tick} under {piece:?}");
            assert_eq!(piece.look, look_of(buf.levels(), width), "at {tick} under {piece:?}");
        }
    }
    let of_marks = lane.marks().iter().map(|m| (m.along0, m.along1, m.kind == MarkKind::Unknown));
    let of_pieces = lane
        .pieces()
        .iter()
        .map(|p| (p.along0, p.along1, matches!(p.look, Look::Unknown | Look::WeakUnknown)));
    let unknown: Vec<(f64, f64)> = of_marks.chain(of_pieces).filter(|(.., is)| *is).map(|(a, b, _)| (a, b)).collect();
    let mut tick = Tick(from);
    while let eventfull_signal::Edge::Change(next) = signal.next_change(tick).expect("it reads") {
        if next.0 >= from + ticks {
            break;
        }
        let told = at_tick(signal, next, &mut buf).expect("it reads");
        if matches!(told, Told::Level { .. }) && matches!(look_of(buf.levels(), width), Look::Unknown | Look::WeakUnknown) {
            let at = px_of(next.0);
            assert!(unknown.iter().any(|(a, b)| *a <= at + 1.0 && *b >= at), "the unknown level at {next:?} is shown");
        }
        tick = next;
    }
}

#[test]
fn a_lane_shows_what_the_signal_is() {
    let mut r = Random::new(394);
    for width in [1, 1, 4, 9] {
        let signal = random(&mut r, width, 400);
        let end = signal.known_to().0;
        let mut kept = row(signal.clone());
        for _ in 0..25 {
            let ticks = [40, 900, 30_000, end, 3 * end][r.below(5)];
            let from = r.below(end as usize) as i64 - ticks / 3;
            check(&signal, &mut kept, (from, ticks, 300.0 + r.below(900) as f64));
        }
    }
}

#[test]
fn a_pan_reads_what_comes_into_view_and_shows_what_a_fresh_lane_does() {
    let count = Arc::new(AtomicUsize::new(0));
    let signal = random(&mut Random::new(7), 1, 3_000);
    let end = signal.known_to().0;
    let mut kept = row(Counted { signal: signal.clone(), columns: Arc::clone(&count) });
    let span = end / 4;
    lay_out(std::slice::from_mut(&mut kept), &axis(0, span, 1_000.0));
    let whole = count.swap(0, Ordering::Relaxed);
    for step in 1..=100 {
        let axis = axis(step * span / 1_000, span, 1_000.0);
        let (panned, fresh) = (lay_out(std::slice::from_mut(&mut kept), &axis), lay_out(&mut [row(signal.clone())], &axis));
        assert_eq!(panned.pieces(), fresh.pieces(), "after {step} points");
        assert_eq!(panned.marks(), fresh.marks(), "after {step} points");
    }
    let read = count.load(Ordering::Relaxed);
    assert!(read <= 2 * 260, "a pan of 100 points reads two tiles at most, not {read} of {whole} columns");
}

#[test]
fn a_signal_still_written_grows_and_keeps_what_was_read() {
    let count = Arc::new(AtomicUsize::new(0));
    let mut signal = signal("0", &[], 1);
    let first = Counted { signal: signal.clone(), columns: Arc::clone(&count) };
    let mut kept = row(first);
    let axis = axis(0, 4_000_000, 1_000.0);
    for i in 1..400_i64 {
        levels(["0", "1", "X"][i as usize % 3], |l| signal.change(Tick(i * 9_000), l)).expect("a change");
        signal.hold_to(Tick(i * 9_000 + 4_000)).expect("in order");
        kept.follow(Arc::new(Counted { signal: signal.clone(), columns: Arc::clone(&count) }));
        let before = count.load(Ordering::Relaxed);
        let (grown, fresh) = (lay_out(std::slice::from_mut(&mut kept), &axis), lay_out(&mut [row(signal.clone())], &axis));
        assert_eq!(grown.pieces(), fresh.pieces(), "after change {i}");
        assert_eq!(grown.marks(), fresh.marks(), "after change {i}");
        let read = count.load(Ordering::Relaxed) - before;
        assert!(read <= 2 * 260, "only the tiles at its end are read again, not {read} columns");
    }
}

#[test]
fn a_bus_shows_its_value_where_it_fits() {
    let told = [
        (100, "00001111"),
        (200, "0000111X"),
        (300, "ZZZZZZZZ"),
        (400, "LLLLHHHH"),
        (500, "11110000"),
        (505, "00000000"),
    ];
    let mut rows = [row(signal("10100101", &told, 600))];
    let lane = lay_out(&mut rows, &axis(0, 600, 600.0));
    let found: Vec<(Look, &str)> = lane.pieces().iter().map(|p| (p.look, lane.texts().get(p.value))).collect();
    let expected = [
        (Look::Band, "A5"),
        (Look::Band, "0F"),
        (Look::Unknown, "0X"),
        (Look::Open, "ZZ"),
        (Look::WeakBand, "0F"),
        (Look::Band, ""),
        (Look::Band, "00"),
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_value_goes_over_tiles_and_is_cut_where_it_is_long() {
    let long = "1".repeat(64);
    let mut rows = [row(signal(&long, &[(100_000, &"0".repeat(64))], 100_050))];
    // one piece over several tiles, its value once
    let lane = lay_out(&mut rows, &axis(1_000, 90_000, 2_000.0));
    let [piece] = lane.pieces() else {
        panic!("one piece, not {:?}", lane.pieces())
    };
    assert_eq!(lane.texts().get(piece.value), "F".repeat(16));
    let lane = lay_out(&mut rows, &axis(99_950, 100, 120.0));
    let values: Vec<&str> = lane.pieces().iter().map(|p| lane.texts().get(p.value)).collect();
    assert_eq!(values, ["FFFFFF…", "000000…"]);
}

#[test]
fn rows_lie_one_under_the_other_and_a_point_finds_its_row() {
    let mut rows = [row(signal("0", &[], 10)), row(signal("00", &[], 10)), row(signal("1", &[], 10))];
    let (axis, clock) = (axis(0, 10, 100.0), clock());
    let mut lane = LogicLane::default();
    let mut tall = view(&axis, &clock);
    tall.across_px = 100.0;
    lane.lay_out(&tall, &mut rows, &mut LogicScratch::default());
    let across: Vec<_> = lane.rows().iter().map(|r| (r.across0, r.across1, r.is_bus)).collect();
    assert_eq!(across, [(0.0, 14.0, false), (16.0, 34.0, true), (36.0, 50.0, false)]);
    assert_eq!([3.0, 15.5, 30.0, 99.0].map(|a| lane.row_at(a)), [Some(0), Some(1), Some(1), Some(2)]);
}

#[test]
fn another_style_writes_the_values_anew() {
    let mut rows = [row(signal("1010", &[], 100))];
    let axis = axis(0, 100, 200.0);
    assert_eq!(value(&lay_out(&mut rows, &axis)), "A");
    rows[0].set_style(ValueStyle::of(eventfull_signal_view::Radix::Signed));
    assert_eq!(value(&lay_out(&mut rows, &axis)), "-6");
}

fn value(lane: &LogicLane) -> String {
    lane.pieces().first().map(|p| lane.texts().get(p.value).to_owned()).unwrap_or_default()
}
