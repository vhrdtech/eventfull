//! Exact places between the ticks of a view's clock (TL-396): what a caller in whole ticks sees of them, and what a linked
//! view, a play, a step and a free pointer do with them.

use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_samples::hosts::write_edges;
use eventfull_samples::store::SampleStore;
use eventfull_samples::{HOST, clock, ns_clock};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, FloatSecs, MapSegment, Moment, Ratio64, Rounding, Tick, TickSpan};

use eventfull_view::events::EventLayers;
use eventfull_view::filter::{
    FilteredItems, ItemMatchesBuilder, ItemPart, LaneFilter, LaneParts, LateVerdicts, Numbering, item_match_moments,
};
use eventfull_view::jump::{Step, StepClock, StepMoment, event_neighbour_moments, event_neighbours};
use eventfull_view::ruler::{self, DateStyle, LabelFit, OffsetReference, RulerInput, RulerMoments, RulerStyle};
use eventfull_view::snap::{FineClock, event_nearest, event_nearest_moment, free_moment};
use eventfull_view::{
    Direction, Exact, HeldExtent, ManualPlayClock, MomentSpan, NO_SPANS, Orientation, PlayClock, Selection, ViewContext, ViewState, Window,
};
use exact_units::Magnitude;
use proptest::prelude::*;

/// A clock of 1 ps.
const FINE: ClockKey = ClockKey(0x0F1E);

fn at(t: i64, num: u128, den: u128) -> Moment {
    Moment::new(Tick(t), num, den).expect("a fraction")
}

fn ns() -> Clock {
    ns_clock().expect("a clock")
}

fn ps() -> Clock {
    clock(FINE, Magnitude::pow10(12), "scope").expect("a clock")
}

/// The map of 1000 picoseconds to a nanosecond, over the first `len` of them.
fn map(len: Option<i64>) -> ClockMap {
    let rate = Ratio64::new(1, 1_000).expect("a rate");
    let segment = MapSegment::new(Tick(0), len.map(Tick), Tick(0), rate, 0).expect("a segment");
    ClockMap::new(FINE, HOST, vec![segment]).expect("a map")
}

fn view_on(clock: Clock) -> ViewState {
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1e-6)).expect("window");
    ViewState::new(clock, window).expect("view")
}

#[test]
fn a_host_that_writes_the_shared_tick_moves_the_cursor() {
    let ctx = ViewContext::new(HOST);
    let mut v = view_on(ns());
    v.link(&ctx).expect("the same clock");
    let between = at(7, 1, 4);
    v.set_cursor_moment(Some(between));
    assert_eq!((ctx.get().1.cursor, ctx.get().1.cursor_moment()), (Some(Tick(7)), Some(between)));

    // the same tick: a host that writes back what it read moves nothing
    ctx.update(|s| s.cursor = Some(Tick(7))).expect("taken");
    v.sync();
    assert_eq!(v.cursor_moment(), Some(between));
    v.set_cursor(v.cursor());
    assert_eq!(v.cursor_moment(), Some(between), "nor through the view");

    // another one: the cursor is there, and the exact place does not come back with the old tick
    ctx.update(|s| s.cursor = Some(Tick(9))).expect("taken");
    v.sync();
    assert_eq!(v.cursor_moment(), Some(Moment::at(Tick(9))));
    assert_eq!(ctx.get().1.cursor_exact, None);
    ctx.update(|s| s.cursor = Some(Tick(7))).expect("taken");
    v.sync();
    assert_eq!(v.cursor_moment(), Some(Moment::at(Tick(7))));

    v.set_cursor_moment(Some(between));
    ctx.update(|s| s.cursor = None).expect("taken");
    v.sync();
    assert_eq!((v.cursor_moment(), ctx.get().1.cursor_moment()), (None, None));
}

#[test]
fn a_linked_view_on_a_finer_clock_shares_exact_places() {
    let ctx = ViewContext::new(HOST);
    let (mut host, mut scope) = (view_on(ns()), view_on(ps()));
    host.link(&ctx).expect("the same clock");
    scope.link_through(&ctx, &ns(), map(Some(100_000))).expect("a map to the context's clock");

    scope.set_cursor(Some(Tick(1_200)));
    host.sync();
    assert_eq!(host.cursor_moment(), Some(at(1, 1, 5)));
    host.set_cursor_moment(Some(at(2, 7, 1_000)));
    host.select(Selection::range_only_moments(MomentSpan::between(at(2, 1, 4), at(2, 3, 4))));
    host.set_skim_moment(Some(at(3, 1, 2)));
    scope.sync();
    assert_eq!(scope.cursor_moment(), Some(Moment::at(Tick(2_007))));
    assert_eq!(scope.skim_moment(), Some(Moment::at(Tick(3_500))));
    assert_eq!(scope.selection().range(), TickSpan::new(Tick(2_250), Tick(2_750)));

    // past the map: no place, and it says so
    host.set_cursor_moment(Some(at(100, 1, 2)));
    scope.sync();
    assert_eq!(scope.cursor_moment(), None);
    assert!(scope.off_map().cursor, "off the view, not moved to the map's end");
}

#[test]
fn a_player_sent_to_a_tick_leaves_the_exact_cursor() {
    let mut v = view_on(ns());
    v.set_cursor_moment(Some(at(7, 1, 4)));
    v.drive(Tick(7)).expect("in reach");
    assert_eq!(v.cursor_moment(), Some(at(7, 1, 4)));
    v.drive(Tick(8)).expect("in reach");
    assert_eq!(v.cursor_moment(), Some(Moment::at(Tick(8))));
}

/// The three edges of [SampleStore]'s fine run, and what `read` makes of them.
fn with_edges(ticks: &[i64], read: impl FnOnce(RunId, EventLayers<'_, '_>)) {
    let sample = SampleStore::new(5).expect("sample store");
    let (run, track) = write_edges(&sample.store, 1_000, ticks).expect("edges");
    let reader = sample.store.read_run(run).expect("the run reads");
    read(run, EventLayers::One(&eventfull_store::JoinedReads::alone(&reader, track).expect("event reads")));
}

fn through(per_px: f64) -> Step<'static> {
    Step {
        from: Tick(0),
        view_ticks_per_px: per_px,
        lane_ticks_per_px: per_px * 1_000.0,
        clock: StepClock::Mapped(eventfull_store::LayerPlace::new(Arc::new(map(None)))),
    }
}

#[test]
fn steps_and_snaps_through_a_map_go_by_exact_places() {
    with_edges(&[5_200, 5_500, 5_800, 9_000], |_, edges| {
        let step = |from: Moment, per_px: f64| {
            let n = event_neighbour_moments(edges, false, &StepMoment::new(through(per_px), from)).expect("reads");
            (n.before, n.after)
        };
        let (a, b, c, d) = (at(5, 1, 5), at(5, 1, 2), at(5, 4, 5), at(9, 0, 1));
        assert_eq!(step(at(5, 0, 1), 0.01), (None, Some(a)));
        assert_eq!(step(a, 0.01), (None, Some(b)));
        assert_eq!(step(b, 0.01), (Some(a), Some(c)));
        assert_eq!(step(at(5, 3, 5), 0.01), (Some(b), Some(c)), "from between two");
        assert_eq!(step(c, 0.01), (Some(b), Some(d)));
        // a point covers a nanosecond: the three draw as one, and a step passes them
        assert_eq!(step(a, 1.0).1, Some(d));

        let clock = through(1.0).clock;
        for (from, to) in [
            (at(5, 0, 1), a),
            (at(5, 2, 5), b),
            (at(5, 7, 10), c),
            (at(7, 2, 5), c),
            (at(7, 9, 20), d),
        ] {
            assert_eq!(event_nearest_moment(edges, &clock, from).expect("reads"), Some(to), "near {from:?}");
        }
    });
}

/// Most imported files lie before the view's zero.
#[test]
fn places_before_zero_come_back_to_their_tick() {
    let rate = Ratio64::new(1, 1_000).expect("a rate");
    let segment = MapSegment::new(Tick(-4_000), None, Tick(-4), rate, 0).expect("a segment");
    let map = ClockMap::new(FINE, HOST, vec![segment]).expect("a map");
    let clock = StepClock::Mapped(eventfull_store::LayerPlace::new(Arc::new(map)));
    for t in -3_005..=3_005 {
        let m = clock.moment_on_view(t).expect("in the map");
        assert_eq!((clock.lane_from(m), clock.lane_to(m)), (Some(t), Some(t)), "tick {t}");
    }
}

#[test]
fn the_pointer_lands_on_the_finest_tick_told_apart() {
    let fine = [FineClock::new(&ps(), Arc::new(map(Some(1_000_000)))).expect("a clock of time")];
    let anchor = AxisAnchor::new(HOST, Tick(0));
    let place = |offset: f64, per_px: f64| free_moment(&ns(), anchor, (FloatSecs::of(offset), FloatSecs::of(per_px)), &fine);
    assert_eq!(place(5.234_4e-9, 1e-13), Some(at(5, 234, 1_000)));
    assert_eq!(place(5.234_4e-9, 1e-11), Some(Moment::at(Tick(5))), "ten picoseconds a point");
    assert_eq!(place(2e-3 + 0.4e-9, 1e-13), Some(Moment::at(Tick(2_000_000))), "past the map, the view's own tick");
    assert_eq!(place(1e30, 1e-13), None);
}

#[test]
fn play_starts_loops_and_stops_at_exact_places() {
    let (time, mut v) = (ManualPlayClock::new(), view_on(ns()));
    let clock: Arc<dyn PlayClock> = Arc::new(time.clone());
    let span = MomentSpan::between(at(10, 1, 4), at(14, 1, 4));
    v.select(Selection::range_only_moments(span));
    assert!(v.play_loop());
    assert_eq!(v.loop_moments(), Some(span));
    assert_eq!(v.loop_span(), TickSpan::new(Tick(10), Tick(15)), "the whole ticks around it");
    let mut stands = |gone_ns: f64| {
        time.step(FloatSecs::of(gone_ns * 1e-9));
        v.advance(&clock, None).expect("advance");
        v.cursor_moment().expect("a playhead")
    };
    assert_eq!(stands(0.0), span.start());
    let after = stands(2.0);
    assert!(span.start() < after && after < span.end(), "{after:?}");
    for _ in 0..200 {
        let m = stands(0.7);
        assert!(span.start() <= m && m < span.end(), "out of the loop at {m:?}");
    }
    assert_eq!(v.stop_to_moment(), Some(span.start()));
    assert!(v.stop().expect("in reach"));
    assert_eq!(v.cursor_moment(), Some(span.start()), "back where it began");
}

#[test]
fn a_window_goes_to_exact_places() {
    let mut v = view_on(ns());
    let far = at(5_000_000, 1, 3);
    v.go_to_moment(far).expect("in reach");
    assert_eq!(v.cursor_moment(), Some(far));
    let shown = v.window().visible(v.clock()).expect("ticks");
    assert!(shown.contains(far.floor()), "{shown:?}");
    v.go_to(Tick(5_000_000)).expect("in reach");
    assert_eq!(v.cursor_moment(), Some(Moment::at(Tick(5_000_000))), "a whole tick asked for is that tick");
}

/// The ruler's marks lie at the exact places, and where they always did for whole ticks.
#[test]
fn the_ruler_marks_exact_places() {
    let (clock, width) = (ns(), |t: &str, _| t.len() as f64 * 6.0);
    let axis = crate::events::axis(&clock, 0.0, 1e-8, 1_000.0);
    let fit = LabelFit::new(Orientation::Horizontal, &width);
    let input = RulerInput {
        style: RulerStyle::Instrument,
        clock: &clock,
        cursor: Some(Tick(2)),
        selection: TickSpan::new(Tick(4), Tick(5)),
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::CursorElseStart,
        played_from: None,
        looping: false,
        date: DateStyle::Iso,
        wall_zero: None,
        extent: HeldExtent::default(),
    };
    let places = |cursor, selection| {
        let moments = RulerMoments {
            cursor: Some(cursor),
            selection: Some(selection),
            played_from: None,
        };
        ruler::layout_at(&axis, (&input, &moments), &fit)
    };
    let whole = places(Moment::at(Tick(2)), TickSpan::new(Tick(4), Tick(5)).expect("in order").into());
    assert_eq!(whole, ruler::layout(&axis, &input, &fit));
    let exact = places(at(2, 1, 2), MomentSpan::between(at(4, 1, 4), at(4, 3, 4)));
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} for {b}");
    near(exact.cursor.expect("a cursor").along, 250.0);
    let mark = exact.selection.expect("a selection");
    near(mark.along0, 425.0);
    near(mark.along1, 475.0);
}

#[test]
fn a_filter_s_matches_are_stops_at_exact_places() {
    with_edges(&[5_200, 5_500, 5_800, 9_000], |run, layers| {
        let part = ItemPart {
            run,
            own: 0..4,
            late: None,
            lane: 0,
            numbering: Numbering::Kept,
            is_live: false,
        };
        let parts = LaneParts::Items(vec![part]);
        let mut judged = ItemMatchesBuilder::new();
        judged.judge(0..4, [0, 2]).expect("a piece");
        let filter = LaneFilter::new([(run, judged.snapshot().into())]).expect("a run");
        let by = FilteredItems {
            layers,
            parts: &parts,
            filter: &filter,
            late: &LateVerdicts::default(),
        };
        let ends = item_match_moments(by, &StepMoment::new(through(0.01), at(5, 1, 2))).expect("reads");
        let place = |dir| ends.found_moment(dir).expect("a match").1;
        assert_eq!(place(Direction::Backward), at(5, 1, 5));
        assert_eq!(place(Direction::Forward), at(5, 4, 5));
    });
}

proptest! {
    /// With only the view's clock shown the pointer lands on the tick it always did.
    #[test]
    fn a_free_place_without_a_finer_clock_is_todays_tick(offset in -1e3..1e3_f64, per_px in 1e-13..1.0_f64, from in -1_000_000_000_i64..1_000_000_000) {
        let anchor = AxisAnchor::new(HOST, Tick(from));
        let now = free_moment(&ns(), anchor, (FloatSecs::of(offset), FloatSecs::of(per_px)), &[]);
        prop_assert_eq!(now, anchor.tick_at(&ns(), FloatSecs::of(offset), Rounding::NearestEven).map(Moment::at));
    }

    /// Whole ticks put in come out of every call, and no exact place shows beside them.
    #[test]
    fn whole_ticks_stay_whole(cursor in any::<i64>(), a in any::<i64>(), b in any::<i64>(), skim in any::<i64>()) {
        let ctx = ViewContext::new(HOST);
        let (mut v, mut w) = (view_on(ns()), view_on(ns()));
        v.link(&ctx).expect("the same clock");
        w.link(&ctx).expect("the same clock");
        let range = TickSpan::new(Tick(a.min(b)), Tick(a.max(b))).expect("in order");
        v.set_cursor(Some(Tick(cursor)));
        v.select(Selection::range_only(range));
        v.set_skim(Some(Tick(skim)));
        w.sync();
        for v in [&v, &w] {
            prop_assert_eq!(v.cursor(), Some(Tick(cursor)));
            prop_assert_eq!(v.cursor_moment(), Some(Moment::at(Tick(cursor))));
            prop_assert_eq!(v.skim(), Some(Tick(skim)));
            prop_assert_eq!(v.selection().range(), Some(range));
            prop_assert_eq!(v.selection(), &Selection::range_only_moments(range.into()), "the two ways to say it are one");
        }
        prop_assert_eq!(ctx.get().1.cursor_exact, None::<Exact>);
        prop_assert_eq!(ctx.get().1.skim_exact, None::<Exact>);
    }

    /// A caller in whole ticks reads the tick below an exact point and the ticks around an exact range.
    #[test]
    fn whole_ticks_of_exact_places(t in -1_000_i64..1_000, num in 0_u128..997, len in 0_i64..5, end in 0_u128..997) {
        let (from, to) = (at(t, num, 997), at(t + len, end, 997));
        let mut v = view_on(ns());
        v.set_cursor_moment(Some(from));
        prop_assert_eq!(v.cursor(), Some(Tick(t)));
        let span = MomentSpan::between(from, to);
        v.select(Selection::range_only_moments(span));
        let ticks = v.selection().range().expect("a range");
        prop_assert!(Moment::at(ticks.start()) <= span.start() && span.end() <= Moment::at(ticks.end()));
        prop_assert!(span.start().lossy_since(Moment::at(ticks.start())) < 1.0);
        prop_assert!(Moment::at(ticks.end()).lossy_since(span.end()) < 1.0);
    }
}

/// On a lane of the view's own clock a step and a snap from a whole tick go where the calls in whole ticks go.
#[test]
fn steps_on_the_views_clock_go_as_before() {
    with_edges(&[10, 12, 13, 400, 401, 9_000], |_, reads| {
        for from in (0..420).chain([8_999, 9_000, 9_001, i64::MIN, i64::MAX]) {
            for per_px in [0.01, 0.5, 1.0, 40.0, 1e6] {
                let step = Step {
                    from: Tick(from),
                    view_ticks_per_px: per_px,
                    lane_ticks_per_px: per_px,
                    clock: StepClock::Same,
                };
                let whole = event_neighbours(reads, false, &step).expect("reads");
                let exact = event_neighbour_moments(reads, false, &StepMoment::new(step, Moment::at(Tick(from)))).expect("reads");
                assert_eq!(exact, whole.into(), "from {from} at {per_px} a point");
            }
            let whole = event_nearest(reads, from).expect("reads").map(Moment::at);
            let exact = event_nearest_moment(reads, &StepClock::Same, Moment::at(Tick(from))).expect("reads");
            assert_eq!(exact, whole, "near {from}");
        }
    });
}
