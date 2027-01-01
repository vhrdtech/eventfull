//! Icon lanes of tracks on another clock than the view's (TL-391): each icon stands where the clock map puts its tick, none
//! in a hole of the map, and what the map puts nowhere is counted nowhere.

use eventfull_samples::series::floats_run;
use eventfull_samples::{HOST, Item, events_run};
use eventfull_time::{Clock, ClockKey, ClockMap, MapSegment, Tick};
use eventfull_view::events::{EventLaneError, EventLayers};
use eventfull_view::icons::{IconLane, IconLaneInput, IconStates, IconTrack};
use eventfull_view::series::{SeriesLaneError, SeriesTrack};
use eventfull_view::{LaneMap, Texts, TimeAxis};
use exact_units::{Magnitude, Ratio64};

use crate::events::axis;
use crate::events_through::ns;

/// A second of the sensor's clock, which ticks a million times a second.
const S: i64 = 1_000_000;
/// A second of the view's clock.
const VIEW_S: i64 = 1_000_000_000;
/// The view's window: 12 s over 600 points, 50 points a second. Icons stand 36 points apart at the least.
const SPAN_S: f64 = 12.0;
const LEN_PX: f64 = 600.0;

fn sensor() -> Clock {
    eventfull_samples::clock(ClockKey(0x1E0), Magnitude::pow10(6), "imu").expect("a clock")
}

/// The sensor's first 4 s at 1 s of the view's clock, and its ticks from 6 s on at `second`; the 2 s between are a hole.
fn placed(second: i64) -> ClockMap {
    let us = Ratio64::new(1000, 1).expect("a slope");
    let seg = |a0, a1: Option<i64>, b0| MapSegment::new(Tick(a0), a1.map(Tick), Tick(b0), us, 0).expect("a segment");
    ClockMap::new(sensor().key(), HOST, vec![seg(0, Some(4 * S), VIEW_S), seg(6 * S, None, second)]).expect("a map")
}

/// What the lane of a track on the sensor's clock is laid out from.
fn input<'a>(
    (axis, clock, track): (&'a TimeAxis, &'a Clock, &'a IconTrack),
    map: Option<LaneMap<'a>>,
    (cursor, end): (Option<i64>, Option<i64>),
) -> IconLaneInput<'a> {
    IconLaneInput {
        axis,
        clock,
        map,
        across_px: 40.0,
        cursor: cursor.map(Tick),
        end: end.map(Tick),
        smooth: false,
        track,
    }
}

/// The lane of `items`, instants each with its text, through `map`; as states where `states` says so.
fn items_lane(
    (items, states): (&[(i64, &str)], bool),
    map: Option<&ClockMap>,
    at: (Option<i64>, Option<i64>),
) -> Result<IconLane, EventLaneError> {
    let items = items.iter().map(|(t, text)| Item {
        start: Tick(*t),
        end: Tick(*t),
        flags: 0,
        payload: text.as_bytes().to_vec(),
    });
    let run = events_run(sensor(), "mode", items).expect("a run");
    let reads = run.reads().expect("reads");
    let look = |o: u64, _: u32, out: &mut Texts| {
        reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).expect("a payload");
    };
    let shown = IconStates {
        look: &look,
        category: &|_| None,
        numbers: &|_, _, _| {},
        unknown: &[],
    };
    let host = ns(HOST, "host");
    let (on, track) = (axis(&host, 0.0, SPAN_S, LEN_PX), IconTrack::states("mode"));
    let input = input((&on, run.clock(), &track), map.map(|map| LaneMap { map, axis_clock: &host }), at);
    let mut lane = IconLane::default();
    if states {
        lane.layout_states(EventLayers::One(&reads), &input, shown)?;
    } else {
        lane.layout_events(EventLayers::One(&reads), &input, shown)?;
    }
    Ok(lane)
}

/// The lane of a series whose sample `i`, every 0.1 s, holds `i`, through `map`.
fn series_lane(map: Option<&ClockMap>, cursor: Option<i64>) -> Result<IconLane, SeriesLaneError> {
    let values: Vec<f32> = (0..120_u8).map(f32::from).collect();
    let run = floats_run(sensor(), "count", 1, 10, &values).expect("a run");
    let series = SeriesTrack::open(run.chain(), run.track()).expect("a series opens");
    let host = ns(HOST, "host");
    let (on, track) = (axis(&host, 0.0, SPAN_S, LEN_PX), IconTrack::states("count"));
    let input = input((&on, run.clock(), &track), map.map(|map| LaneMap { map, axis_clock: &host }), (cursor, None));
    let mut lane = IconLane::default();
    lane.layout_series(run.chain(), &series, &input)?;
    Ok(lane)
}

/// Each icon's tick in tenths of the sensor's second and its place in points, both rounded.
fn places(lane: &IconLane) -> Vec<(i64, i64)> {
    lane.icons.iter().map(|i| (i.tick.0 * 10 / S, i.along.round() as i64)).collect()
}

/// A series' icons stand at whole seconds of the view's clock, each with the sample there; the 2 s of the hole have none.
#[test]
fn a_series_icons_stand_where_the_map_puts_their_ticks() {
    let lane = series_lane(Some(&placed(7 * VIEW_S)), Some(3 * VIEW_S + VIEW_S / 5)).expect("a lane");
    assert_eq!(lane.step, VIEW_S);
    let first = [(0, 50), (10, 100), (20, 150), (30, 200)];
    let second = [(60, 350), (70, 400), (80, 450), (90, 500), (100, 550), (110, 600)];
    let at = places(&lane);
    assert_eq!(at.get(..4), Some(&first[..]), "{at:?}");
    assert_eq!(at.get(4..10), Some(&second[..]), "{at:?}");
    let values: Vec<Option<f64>> = lane.icons.iter().map(|i| lane.value(i).and_then(|v| v.values.first().copied())).collect();
    // the icon at the cursor shows the sample at the cursor, 2.2 s of the sensor's
    let want = [0.0, 10.0, 22.0, 30.0, 60.0, 70.0, 80.0, 90.0, 100.0, 110.0].map(Some);
    assert_eq!(values.get(..10), Some(&want[..]), "{values:?}");
    assert_eq!(lane.at_cursor().map(|i| i.tick.0), Some(2 * S));
}

/// With the cursor in a hole of the map the track has no value there: no icon shows one.
#[test]
fn no_icon_is_at_a_cursor_in_a_hole() {
    for cursor in [5 * VIEW_S + VIEW_S / 2, 6 * VIEW_S + VIEW_S * 9 / 10] {
        let lane = series_lane(Some(&placed(7 * VIEW_S)), Some(cursor)).expect("a lane");
        assert_eq!(lane.at_cursor(), None, "at {cursor}");
    }
}

/// A state's icons: one that began in the hole is shown after it, and is counted by no icon before it.
#[test]
fn a_states_icons_show_the_state_at_their_ticks() {
    let states = [(0, "alpha"), (3 * S, "beta"), (5 * S, "gamma"), (8 * S, "delta")];
    let lane = items_lane((&states, true), Some(&placed(7 * VIEW_S)), (None, Some(10 * S))).expect("a lane");
    let shown: Vec<_> = lane
        .icons
        .iter()
        .take(10)
        .map(|i| (i.tick.0 / S, lane.value(i).and_then(|v| v.label), i.ordinals.clone()))
        .collect();
    let want = [
        (0, Some("alpha"), 0..1),
        (1, Some("alpha"), 0..1),
        (2, Some("alpha"), 0..1),
        (3, Some("beta"), 1..2),
        (6, Some("gamma"), 2..3),
        (7, Some("gamma"), 2..3),
        (8, Some("delta"), 3..4),
        (9, Some("delta"), 3..4),
        (10, Some("delta"), 3..4),
        (11, None, 3..4),
    ];
    assert_eq!(shown, want);
}

/// An item's icon stands at its start through the map; those of the hole have none and no icon counts them.
#[test]
fn an_items_icon_stands_at_its_start_through_the_map() {
    let items = [(S, "a"), (9 * S / 2, "b"), (5 * S, "c"), (61 * S / 10, "d"), (8 * S, "e")];
    let lane = items_lane((&items, false), Some(&placed(7 * VIEW_S)), (Some(7 * VIEW_S + VIEW_S / 5), None)).expect("a lane");
    assert_eq!(places(&lane), [(10, 100), (61, 355), (80, 450)]);
    let of: Vec<_> = lane.icons.iter().map(|i| (i.folded, i.ordinals.clone())).collect();
    assert_eq!(of, [(0, 0..1), (0, 3..4), (0, 4..5)]);
    assert_eq!(lane.at_cursor().map(|i| i.tick.0), Some(61 * S / 10));
}

/// An icon next to a hole counts the items after it that start too close, without those the hole holds between them.
#[test]
fn an_icon_folds_over_a_hole_without_its_items() {
    let items = [(39 * S / 10, "a"), (9 * S / 2, "b"), (5 * S, "c"), (61 * S / 10, "d"), (8 * S, "e")];
    // the hole takes 0.2 s of the view's: a stands at 4.9 s, d at 5.3 s, 20 points after it
    let lane = items_lane((&items, false), Some(&placed(26 * VIEW_S / 5)), (None, None)).expect("a lane");
    let of: Vec<_> = lane.icons.iter().map(|i| (i.tick.0, i.folded, i.ordinals.clone())).collect();
    assert_eq!(of, [(39 * S / 10, 1, 0..4), (8 * S, 0, 4..5)]);
    // with the hole as long as on the sensor's clock only its own items follow
    let lane = items_lane((&items, false), Some(&placed(7 * VIEW_S)), (None, None)).expect("a lane");
    let first = lane.icons.first().map(|i| (i.folded, i.ordinals.clone()));
    assert_eq!(first, Some((0, 0..1)));
}

/// Without a two-way map from the track's clock a lane says so, as the lanes of other forms do.
#[test]
fn icons_on_another_clock_need_a_two_way_map() {
    let one_way = placed(7 * VIEW_S).into_one_way();
    assert!(matches!(series_lane(None, None), Err(SeriesLaneError::OtherClock)), "no map");
    assert!(matches!(series_lane(Some(&one_way), None), Err(SeriesLaneError::OneWay)), "a one-way map");
    for states in [true, false] {
        let lane = |map| items_lane((&[(0, "a")], states), map, (None, None));
        assert!(matches!(lane(None), Err(EventLaneError::OtherClock)), "no map");
        assert!(matches!(lane(Some(&one_way)), Err(EventLaneError::OneWay)), "a one-way map");
    }
}
