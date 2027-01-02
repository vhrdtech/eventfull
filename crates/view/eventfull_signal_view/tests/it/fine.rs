//! Signals on a clock of 1 ps or 1 fs under a view that counts 1 ns (TL-394, TL-396): their edges at their exact places,
//! their state between two of them, each of them a stop; the holes and jumps of a map; where the clock ends.

use std::sync::Arc;

use eventfull_signal::{GapCause, MemorySignal};
use eventfull_signal_view::{
    LogicLane, LogicRow, LogicScratch, Look, ScopeStrip, SignalRoute, StripSignal, StripView, neighbour_moments, span_on_view,
};
use eventfull_testalloc::count;
use eventfull_time::{
    AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, ExactTicks, FloatSecs, MapSegment, Moment, Rate, Ratio64, Tick, TickSpan, Ticks,
};
use eventfull_view::{IdleMode, MomentSpan, Spans, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

use crate::model::{CLOCK, clock, info, lay_out, levels, row, signal, view};

const FINE: ClockKey = ClockKey(2);
const LEN_PX: f64 = 3_000.0;
/// The edges' places inside one tick of the view's clock, in thousandths of it.
const INSIDE: [i64; 3] = [200, 500, 800];

/// A bank's clock: its ticks in one of the view's, and the view's tick that holds the edges.
#[derive(Debug, Clone, Copy)]
struct Fine {
    parts: i64,
    at: i64,
}

/// 1 ps, and 1 fs both near the run's start and after 2 h 30 min.
const ALL: [Fine; 3] = [
    Fine { parts: 1_000, at: 4_321 },
    Fine { parts: 1_000_000, at: 4_321 },
    Fine { parts: 1_000_000, at: 9_000_000_000_000 },
];

fn segment(a0: i64, a1: Option<i64>, b0: i64, parts: i64) -> MapSegment {
    let slope = Ratio64::new(1, parts.unsigned_abs()).expect("a rate");
    MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), slope, 0).expect("a segment")
}

fn route(parts: i64, segments: Vec<MapSegment>) -> Arc<SignalRoute> {
    let per_second = Rate::new(Magnitude::ratio(1_000_000_000 * parts.unsigned_abs(), 1));
    let clock = Clock::with_tick_resolution(FINE, ClockOrigin::Boot, per_second, "fine".into()).expect("a clock");
    let map = ClockMap::new(FINE, CLOCK, segments).expect("a map");
    Arc::new(SignalRoute::new(clock, Arc::new(map)))
}

fn fine_signal(first: &str, (from, to): (i64, i64), changes: &[(i64, &str)]) -> MemorySignal {
    let mut signal = MemorySignal::new(eventfull_signal::SignalInfo { clock: FINE, ..info(1) }).expect("a signal");
    levels(first, |l| signal.start(Tick(from), l)).expect("a start");
    for (tick, to) in changes {
        levels(to, |l| signal.change(Tick(*tick), l)).expect("a change");
    }
    signal.hold_to(Tick(to)).expect("in order");
    signal
}

fn routed(signal: MemorySignal, route: &Arc<SignalRoute>) -> LogicRow {
    let mut row = row(signal);
    row.set_route(Some(Arc::clone(route)));
    row
}

/// An axis from `from_ns` after tick `anchor` over `span_ns`.
fn near(anchor: i64, from_ns: f64, span_ns: f64) -> TimeAxis {
    let window = Window::new(AxisAnchor::new(CLOCK, Tick(anchor)), FloatSecs::of(from_ns * 1e-9), FloatSecs::of(span_ns * 1e-9));
    let port = Viewport::new(LEN_PX).expect("positive");
    TimeAxis::new(&clock(), window.expect("a window"), port, &Spans::default(), IdleMode::TrueTime).expect("an axis")
}

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// The row's pieces: how each looks, from where to where.
fn pieces(lane: &LogicLane) -> Vec<(Look, f64, f64)> {
    lane.pieces().iter().map(|p| (p.look, p.along0, p.along1)).collect()
}

/// The pieces are `expected`, each end to the column that holds it: less than a point before, and at most at it.
fn assert_pieces(lane: &LogicLane, expected: &[(Look, f64, f64)]) {
    let got = pieces(lane);
    let is_near = |got: f64, exact: f64| got <= exact + 1e-3 && got > exact - 1.0;
    let same = |(g, e): (&(Look, f64, f64), &(Look, f64, f64))| g.0 == e.0 && is_near(g.1, e.1) && is_near(g.2, e.2);
    assert!(got.len() == expected.len() && got.iter().zip(expected).all(same), "{got:?}, not {expected:?}");
}

impl Fine {
    fn route(self) -> Arc<SignalRoute> {
        route(self.parts, vec![segment(0, None, 0, self.parts)])
    }

    fn tick(self, thousandths: i64) -> i64 {
        self.at * self.parts + thousandths * self.parts / 1_000
    }

    fn place(self, thousandths: i64) -> Moment {
        Moment::new(Tick(self.at), thousandths.unsigned_abs().into(), 1_000).expect("a fraction")
    }

    /// 0, then 1, 0 and 1 from each of [INSIDE] on.
    fn signal(self) -> MemorySignal {
        let edges: Vec<_> = INSIDE.iter().zip(["1", "0", "1"]).map(|(k, to)| (self.tick(*k), to)).collect();
        fine_signal("0", (0, self.tick(3_000)), &edges)
    }
}

#[test]
fn edges_stand_at_their_exact_places() {
    for f in ALL {
        // 1000 points a nanosecond, one before the edges' and one behind
        let lane = lay_out(&mut [routed(f.signal(), &f.route())], &near(f.at, -1.0, 3.0));
        let at = [0.0, 1_200.0, 1_500.0, 1_800.0, LEN_PX];
        let looks = [Look::Low, Look::High, Look::Low, Look::High];
        let expected: Vec<_> = looks.into_iter().zip(at).zip(&at[1..]).map(|((l, a), b)| (l, a, *b)).collect();
        assert_pieces(&lane, &expected);
        assert!(lane.marks().is_empty(), "nothing unknown under {f:?}");
    }
}

/// As soon as a tick of the bank is as long as a point, an edge stands on its own tick, at any time of the run.
#[test]
fn zoomed_in_an_edge_stands_on_its_tick() {
    for f in ALL {
        let (route, span_ns) = (f.route(), 300.0 / f.parts as f64);
        for (k, [before, after]) in INSIDE.into_iter().zip([[Look::Low, Look::High], [Look::High, Look::Low], [Look::Low, Look::High]]) {
            let from_ns = k as f64 / 1_000.0 - span_ns / 3.0;
            let lane = lay_out(&mut [routed(f.signal(), &route)], &near(f.at, from_ns, span_ns));
            let pieces = pieces(&lane);
            let [(a, _, end), (b, begin, _)] = pieces[..] else {
                panic!("two levels: {pieces:?} of {f:?}")
            };
            assert_eq!([a, b], [before, after], "around edge {k} of {f:?}");
            assert!(is_near(end, 1_000.0) && is_near(begin, 1_000.0), "{end} and {begin}, not 1000, of {f:?}");
        }
    }
}

#[test]
fn closer_than_a_point_they_are_one_mixed_column() {
    for f in ALL {
        let lane = lay_out(&mut [routed(f.signal(), &f.route())], &near(f.at, -1_500.0, 3_000.0));
        let pieces = pieces(&lane);
        let [(Look::Low, from, a), (Look::Mixed, b, c), (Look::High, d, _)] = pieces[..] else {
            panic!("low, mixed, high: {pieces:?} of {f:?}")
        };
        assert!(is_near(from, 0.0) && is_near(a, b) && is_near(c, d), "{pieces:?}");
        assert!(b <= 1_500.5 && c >= 1_500.5 && c - b <= 2.0, "one column: {pieces:?}");
    }
}

#[test]
fn the_state_at_the_cursor_is_told_between_two_edges() {
    for f in ALL {
        let mut rows = [routed(f.signal(), &f.route())];
        let mut lane = lay_out(&mut rows, &near(f.at, -1.0, 3.0));
        for (k, is) in [
            (0, "0"),
            (199, "0"),
            (200, "1"),
            (350, "1"),
            (499, "1"),
            (500, "0"),
            (650, "0"),
            (800, "1"),
            (900, "1"),
        ] {
            lane.tell_cursor_moment(f.place(k), 0.0, &mut rows);
            assert_eq!(lane.at_cursor(0), is, "{k} thousandths into the tick of {f:?}");
        }
    }
}

#[test]
fn each_edge_inside_a_tick_is_a_stop() {
    let gap = ExactTicks::new(Ticks(0), 1, 100).expect("a fraction");
    for f in ALL {
        let (signal, route) = (f.signal(), f.route());
        let step = |from| neighbour_moments(&signal, Some(&route), from, gap).expect("it reads");
        let mut at = f.place(0);
        for k in INSIDE {
            at = step(at).after.expect("a stop ahead");
            assert_eq!(at, f.place(k), "of {f:?}");
        }
        assert_eq!(step(at).after, None, "nothing behind the last edge");
        for k in [500, 200] {
            at = step(at).before.expect("a stop behind");
            assert_eq!(at, f.place(k), "of {f:?}");
        }
        let far = ExactTicks::new(Ticks(0), 1, 2).expect("a fraction");
        let over = neighbour_moments(&signal, Some(&route), f.place(200), far).expect("it reads");
        assert_eq!(over.after, Some(f.place(800)), "a stop nearer than the gap is passed");
    }
}

#[test]
fn a_level_has_its_exact_span() {
    for f in ALL {
        let span = TickSpan::new(Tick(f.tick(200)), Tick(f.tick(500))).expect("in order");
        let exact = span_on_view(&f.signal(), &f.route(), (span, f.place(300))).expect("it reads");
        assert_eq!(exact, MomentSpan::new(f.place(200), f.place(500)));
    }
}

/// A clock of 1 fs counts up to 2 h 33 min 43 s: its lane is drawn up to there, and stays empty after.
#[test]
fn past_the_clocks_last_tick_a_lane_is_empty() {
    let last = Fine { parts: 1_000_000, at: i64::MAX / 1_000_000 };
    let signal = || fine_signal("1", (0, i64::MAX), &[]);
    let end = 1_000.0 * (1.0 + (i64::MAX % 1_000_000) as f64 * 1e-6);
    let mut rows = [routed(signal(), &last.route())];
    let mut lane = lay_out(&mut rows, &near(last.at, -1.0, 3.0));
    assert_pieces(&lane, &[(Look::High, 0.0, end)]);
    assert!(!lane.is_failed(), "no refusal");
    lane.tell_cursor_moment(Moment::at(Tick(last.at)), 0.0, &mut rows);
    assert_eq!(lane.at_cursor(0), "1", "still told");
    let behind = lay_out(&mut rows, &near(last.at + 10, 0.0, 3.0));
    assert!(behind.pieces().is_empty() && !behind.is_failed(), "{:?}", behind.pieces());
    lane.tell_cursor_moment(Moment::at(Tick(last.at + 10)), 0.0, &mut rows);
    assert_eq!(lane.at_cursor(0), "", "nothing to tell there");
}

/// Two segments of a map, 10 ns of the signal's clock left out between them: each draws what it holds, the hole says so.
#[test]
fn a_hole_of_the_map_is_a_gap_and_its_ends_are_stops() {
    let route = route(1_000, vec![segment(0, Some(5_000), 100, 1_000), segment(15_000, None, 115, 1_000)]);
    let signal = fine_signal("0", (0, 40_000), &[(2_500, "1"), (9_000, "0"), (17_250, "1")]);
    let mut rows = [routed(signal.clone(), &route)];
    let mut lane = lay_out(&mut rows, &near(100, 0.0, 30.0));
    let hole = Look::Gap(Some(GapCause::NotMapped));
    assert_pieces(
        &lane,
        &[
            (Look::Low, 0.0, 250.0),
            (Look::High, 250.0, 500.0),
            (hole, 500.0, 1_500.0),
            (Look::Low, 1_500.0, 1_725.0),
            (Look::High, 1_725.0, LEN_PX),
        ],
    );
    lane.tell_cursor_moment(Moment::at(Tick(110)), 0.0, &mut rows);
    assert_eq!(lane.at_cursor(0), "", "no tick of its clock is there");
    let half = |t, num| Moment::new(Tick(t), num, 4).expect("a fraction");
    let stops = [half(102, 2), half(105, 0), half(115, 0), half(117, 1)];
    let gap = ExactTicks::new(Ticks(0), 1, 10).expect("a fraction");
    let step = |from| neighbour_moments(&signal, Some(&route), from, gap).expect("it reads");
    let mut at = half(100, 0);
    for stop in stops {
        at = step(at).after.expect("a stop ahead");
        assert_eq!(at, stop, "going on");
    }
    for stop in stops.into_iter().rev().skip(1) {
        at = step(at).before.expect("a stop behind");
        assert_eq!(at, stop, "going back");
    }
}

/// A clock set forward on the view loses no tick: the level goes on over the jump, and no gap is claimed.
#[test]
fn over_a_jump_that_loses_no_tick_the_level_goes_on() {
    let route = route(1_000, vec![segment(0, Some(5_000), 100, 1_000), segment(5_000, None, 110, 1_000)]);
    let signal = fine_signal("0", (0, 40_000), &[(2_000, "1"), (6_000, "0")]);
    let lane = lay_out(&mut [routed(signal, &route)], &near(100, 0.0, 30.0));
    assert_pieces(&lane, &[(Look::Low, 0.0, 200.0), (Look::High, 200.0, 1_100.0), (Look::Low, 1_100.0, LEN_PX)]);
}

/// The stretches of a strip where something changes, by where they begin.
fn changed(strip: &ScopeStrip) -> Vec<f64> {
    strip.runs().iter().filter(|r| r.is_changed).map(|r| r.along0).collect()
}

fn lay_strip(strip: &mut ScopeStrip, signals: &[StripSignal], axis: &TimeAxis) {
    let clock = clock();
    let view = StripView { view: view(axis, &clock), signals: signals.len(), reads_max: 100 };
    strip.lay_out(&view, 0, |i| signals.get(i).cloned());
}

fn of(signal: MemorySignal, route: Option<Arc<SignalRoute>>) -> StripSignal {
    StripSignal { signal: Arc::new(signal), route }
}

#[test]
fn a_folded_scope_has_the_edges_at_their_places() {
    for f in ALL {
        let signals = [of(f.signal(), Some(f.route()))];
        let mut strip = ScopeStrip::default();
        lay_strip(&mut strip, &signals, &near(f.at, -1.0, 3.0));
        let at = changed(&strip);
        assert_eq!(at.len(), 3, "{at:?} of {f:?}");
        for (at, k) in at.iter().zip(INSIDE) {
            let exact = 1_000.0 + k as f64;
            assert!((-1.0..=1e-3).contains(&(at - exact)), "the column at {at} holds {exact} of {f:?}");
        }
    }
}

#[test]
fn a_folded_scope_joins_signals_of_several_clocks() {
    let [ps, fs, _] = ALL;
    let (ps_route, fs_route) = (ps.route(), fs.route());
    let coarse = signal("0", &[(ps.at + 1, "1")], ps.at + 3);
    let fs_signal = fine_signal("0", (0, fs.tick(3_000)), &[(fs.tick(-400), "1")]);
    let mut signals = vec![
        of(coarse, None),
        of(ps.signal(), Some(Arc::clone(&ps_route))),
        of(fs_signal, Some(Arc::clone(&fs_route))),
    ];
    let mut strip = ScopeStrip::default();
    for _ in 0..2 {
        lay_strip(&mut strip, &signals, &near(ps.at, -1.0, 3.0));
        let at = changed(&strip);
        let inside = [600.0, 1_200.0, 1_500.0, 1_800.0, 2_000.0];
        assert!(at.len() == 5 && at.iter().zip(inside).all(|(a, b)| (a - b).abs() <= 1.0), "{at:?}");
        let ordered = strip.runs().iter().zip(strip.runs().iter().skip(1)).all(|(a, b)| a.along1 <= b.along0);
        assert!(ordered, "one list in order: {:?}", strip.runs());
        assert_eq!(strip.routes().count(), 2, "the clocks that are not the view's");
        // another order of clocks gives the same picture
        signals.reverse();
        strip = ScopeStrip::default();
    }
}

#[test]
fn a_folded_scope_shows_a_hole_of_the_map_and_comes_back_to_the_clock() {
    let route = route(1_000, vec![segment(0, Some(5_000), 100, 1_000), segment(15_000, Some(25_000), 115, 1_000)]);
    let signals = [of(fine_signal("0", (0, 40_000), &[(2_500, "1")]), Some(route))];
    let mut strip = ScopeStrip::default();
    // none of its clock is in view
    lay_strip(&mut strip, &signals, &near(1_000, 0.0, 30.0));
    assert!(strip.runs().is_empty() && strip.is_whole(1), "{:?}", strip.runs());
    lay_strip(&mut strip, &signals, &near(100, 0.0, 30.0));
    let gaps: Vec<_> = strip.runs().iter().filter(|r| r.has_gap).collect();
    let [gap] = gaps[..] else { panic!("one gap: {gaps:?}") };
    assert!(is_near(gap.along0, 500.0) && is_near(gap.along1, 1_500.0), "{gap:?}");
    assert_eq!(changed(&strip).len(), 1);
    let end = strip.runs().last().expect("a stretch").along1;
    assert!(is_near(end, 2_500.0), "nothing behind the map's end, not up to {end}");
}

#[test]
fn a_warm_frame_on_another_clock_allocates_nothing() {
    for f in ALL {
        let edges: Vec<_> = (0..4_000).map(|i| (f.at * f.parts + i * f.parts / 50, ["1", "0"][i as usize % 2])).collect();
        let (route, end) = (f.route(), (f.at + 90) * f.parts);
        let signal = || fine_signal("0", (0, end), &edges);
        let (clock, mut lane, mut scratch) = (clock(), LogicLane::default(), LogicScratch::default());
        let (mut rows, strips) = ([routed(signal(), &route)], [of(signal(), Some(Arc::clone(&route)))]);
        let mut strip = ScopeStrip::default();
        let axes: Vec<_> = (0..40).map(|i| near(f.at, 10.0 + 0.02 * f64::from(i), 10.0)).collect();
        let mut frames = || {
            for axis in &axes {
                lane.lay_out(&view(axis, &clock), &mut rows, &mut scratch);
                lay_strip(&mut strip, &strips, axis);
            }
        };
        frames();
        let before = count();
        frames();
        // each axis' strip view makes a clock, whose label is its own
        let clocks = count() - before;
        let before = count();
        for _ in &axes {
            drop(crate::model::clock());
        }
        assert_eq!(clocks, count() - before, "allocations of 40 warm frames of {f:?}");
    }
}
