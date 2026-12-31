//! The numbers in an events track's items as graphs (TRK-9): which there are, a graph laid out from the items, and where
//! the graphs stand among the lanes.

use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_samples::streams::{READING_NUMBERS, Reading, reading, write_readings};
use eventfull_store::LaneTrack;
use eventfull_time::{ClockKey, Tick, TickSpan};
use eventfull_view::decode::{Decoders, GRAPH_FIELDS_MAX, RunAt};
use eventfull_view::lanes::{Entry, GraphInfo, TrackInfo, build};
use eventfull_view::numbers::{GRAPHS_SHOWN_MAX, LaneNumbers};
use eventfull_view::reorder::{Beside, Home, Spot, move_lanes};
use eventfull_view::series::{
    Between, Channels, CursorSample, ItemNumbers, NumberBlocks, RangeRule, SeriesLane, SeriesLaneInput, ValueAxisState, layout_items_into,
};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayoutOwned, Orientation};

use crate::events::axis;

/// How a graph is asked for.
struct Ask<'a> {
    path: &'a str,
    between: Between,
    /// The window from tick 0, in seconds.
    span_s: f64,
    end: Option<i64>,
    cursor: Option<i64>,
    with_zero: bool,
    unknown: &'a [(i64, i64)],
}

/// The current held up to tick 120, a point a tick.
const HELD: Ask<'static> = Ask {
    path: "current",
    between: Between::Held,
    span_s: 160e-9,
    end: Some(120),
    cursor: None,
    with_zero: false,
    unknown: &[],
};

/// The graph `ask` asks for of `readings`, each layout reading on until every item was read, and how many it took.
fn graph(readings: &[Reading], ask: &Ask<'_>) -> (SeriesLane, usize) {
    let s = SampleStore::new(1).expect("a store");
    let (run, track) = write_readings(&s.store, readings).expect("the run");
    let held = s.store.read_run(run).expect("opens");
    let described = s.store.described(run).expect("described");
    let decoder = Decoders::default().for_run_track(&described.track_by_id(track).expect("the track").items, RunAt::new(run, &held));
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("events");
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let a = axis(&clock, 0.0, ask.span_s, 160.0);
    let value = ValueAxisState { with_zero: ask.with_zero, ..ValueAxisState::default() };
    let span = |&(from, to): &(i64, i64)| TickSpan::new(Tick(from), Tick(to)).expect("in order");
    let unknown: Vec<_> = ask.unknown.iter().map(span).collect();
    let numbers = ItemNumbers {
        items: (&reads).into(),
        decoders: (&decoder).into(),
        path: ask.path,
        between: ask.between,
        unknown: &unknown,
        rule: RangeRule::Widen,
    };
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: ask.end.map(Tick),
        axis: &a,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 100.0,
        channels: Channels::Overlay,
        unit: "".into(),
        names: &[],
        value: &value,
        cursor: ask.cursor.map(Tick),
        hover: None,
        wrap: None,
    };
    let (mut kept, mut out) = (NumberBlocks::default(), SeriesLane::default());
    for layouts in 1..=100 {
        layout_items_into(&numbers, &input, &mut kept, &mut out).expect("a graph");
        if !kept.pending() {
            return (out, layouts);
        }
    }
    panic!("the graph never read every item");
}

/// Each line of `lane` as its points: whole points along, and the value.
fn lines(lane: &SeriesLane) -> Vec<Vec<(i64, f64)>> {
    lane.traces
        .iter()
        .map(|t| lane.points_of(t).iter().map(|p| (p.along.round() as i64, p.value)).collect())
        .collect()
}

fn three() -> [Reading; 3] {
    [reading(Some(5.0), 0.5), reading(None, 0.25), reading(Some(4.5), -0.5)]
}

#[test]
fn every_number_of_a_struct_has_a_graph_and_the_rest_is_told() {
    let s = SampleStore::new(1).expect("a store");
    let (run, track) = write_readings(&s.store, &three()).expect("the run");
    let held = s.store.read_run(run).expect("opens");
    let described = s.store.described(run).expect("described");
    let d = Decoders::default().for_run_track(&described.track_by_id(track).expect("the track").items, RunAt::new(run, &held));
    let graphs = d.graphs();
    assert_eq!(graphs.paths, READING_NUMBERS, "an option, a struct inside and an array of two too");
    assert!(graphs.rest, "the flag is in no graph");
    assert_eq!(graphs.left_out, 0);
    assert!(!graphs.is_number());
    assert!(graphs.paths.len() < GRAPH_FIELDS_MAX);
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("events");
    let first = reads.own().iter_items(0..1).next().expect("an item").expect("reads").payload;
    let values: Vec<_> = graphs.paths.iter().map(|p| d.number(&first, 0, p)).collect();
    assert_eq!(values, [Some(5.0), Some(0.5), Some(1.0), Some(-1.0), Some(3.0), Some(4.0)]);
}

#[test]
fn a_number_holds_until_the_next_and_the_last_to_the_live_edge() {
    let (lane, _) = graph(&three(), &HELD);
    assert_eq!(lines(&lane), [vec![(0, 0.5), (40, 0.5), (40, 0.25), (80, 0.25), (80, -0.5), (120, -0.5)]]);
    let (lane, _) = graph(&three(), &Ask { end: None, ..HELD });
    assert_eq!(
        lines(&lane).last().and_then(|l| l.last()),
        Some(&(80, -0.5)),
        "no edge known, nothing past the last item"
    );
    let (lane, _) = graph(&three(), &Ask { between: Between::Line, ..HELD });
    assert_eq!(lines(&lane), [vec![(0, 0.5), (40, 0.25), (80, -0.5)]], "straight from sample to sample");
}

#[test]
fn an_empty_option_is_a_gap() {
    let (lane, _) = graph(&three(), &Ask { path: "vbus", ..HELD });
    assert_eq!(lines(&lane), [vec![(0, 5.0), (40, 5.0)], vec![(80, 4.5), (120, 4.5)]]);
    let at = |tick| graph(&three(), &Ask { path: "vbus", cursor: Some(tick), ..HELD }).0.cursor.expect("on the axis").at;
    assert_eq!(at(20), CursorSample::Between(0, 1));
    assert_eq!(at(60), CursorSample::NoData, "nothing there, not the value before");
    assert_eq!(at(80), CursorSample::Exact(2));
    assert_eq!(at(100), CursorSample::Past(2), "held to the live edge");
}

/// Where its source was lost a number is unknown: the line ends there, until the next item or for good.
#[test]
fn nothing_is_drawn_over_a_gap_with_an_end_or_without() {
    let unknown = &[(20, 40), (100, i64::MAX)];
    let lost = |cursor| graph(&three(), &Ask { cursor, unknown, ..HELD }).0;
    let held = [vec![(0, 0.5), (20, 0.5)], vec![(40, 0.25), (80, 0.25), (80, -0.5), (100, -0.5)]];
    assert_eq!(lines(&lost(None)), held);
    let straight = graph(&three(), &Ask { unknown, between: Between::Line, ..HELD }).0;
    assert_eq!(lines(&straight), [vec![(0, 0.5)], vec![(40, 0.25), (80, -0.5)]]);
    let at = |tick| lost(Some(tick)).cursor.expect("on the axis").at;
    assert_eq!(at(10), CursorSample::Between(0, 1));
    assert_eq!([at(30), at(110)], [CursorSample::NoData; 2]);
    assert_eq!(at(90), CursorSample::Past(2));
}

/// After a gap that ends without an item the number is known again and has not changed; of a line nothing is.
#[test]
fn a_number_told_again_unchanged_goes_on_after_the_gap() {
    let unknown = &[(50, 60), (90, 100)];
    let again = |cursor| graph(&three(), &Ask { cursor, unknown, ..HELD }).0;
    let held = [
        vec![(0, 0.5), (40, 0.5), (40, 0.25), (50, 0.25)],
        vec![(60, 0.25), (80, 0.25), (80, -0.5), (90, -0.5)],
        vec![(100, -0.5), (120, -0.5)],
    ];
    assert_eq!(lines(&again(None)), held);
    let at = |tick| again(Some(tick)).cursor.expect("on the axis");
    assert_eq!([at(55).at, at(95).at], [CursorSample::NoData; 2]);
    assert_eq!((at(70).at, at(110).at), (CursorSample::Between(1, 2), CursorSample::Past(2)));
    assert_eq!(at(110).held.expect("held").tick, Tick(100), "known since then");
    let straight = graph(&three(), &Ask { unknown, between: Between::Line, ..HELD }).0;
    assert_eq!(lines(&straight), [vec![(0, 0.5), (40, 0.25)], vec![(80, -0.5)]]);
}

/// Columns too: the last number ends where its source was lost.
#[test]
fn columns_end_where_the_source_was_lost() {
    const LAST: i64 = 1999 * 40;
    let ask = Ask {
        span_s: 100e-6,
        end: Some(100_000),
        unknown: &[(LAST + 5_000, i64::MAX)],
        ..HELD
    };
    let (lane, _) = graph(&vec![reading(None, 0.5); 2000], &ask);
    let last = lane.columns.last().expect("columns").along;
    assert!((last - 136.0).abs() < 1.0, "{last}: 85 of 100 us over 160 points");
}

#[test]
fn a_scale_takes_zero_in_when_asked() {
    let lo = |with_zero| {
        let (lane, _) = graph(&[reading(Some(5.0), 0.0), reading(Some(4.5), 0.0)], &Ask { path: "vbus", with_zero, ..HELD });
        lane.axis.expect("a scale").range.lo.value()
    };
    assert!(lo(false) > 0.0, "the values alone: {}", lo(false));
    assert_eq!(lo(true).abs().to_bits(), 0.0_f64.to_bits());
}

/// Zoomed out, columns fold the items; a long track is read over several layouts, and no value is lost.
#[test]
fn a_long_track_folds_into_columns_that_keep_every_extreme() {
    const ITEMS: usize = 5000;
    let mut readings = vec![reading(None, 0.5); ITEMS];
    if let Some(r) = readings.get_mut(1234) {
        r.current = 9.0;
    }
    if let Some(r) = readings.get_mut(4321) {
        r.current = -9.0;
    }
    let (lane, layouts) = graph(&readings, &Ask { span_s: 200e-6, end: None, ..HELD });
    assert!(layouts > 1, "a layout reads {} items at most", NumberBlocks::READ_ITEMS_MAX);
    assert!(lane.traces.is_empty(), "no line through {ITEMS} items");
    let (lo, hi) = lane
        .columns
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), c| (lo.min(c.min), hi.max(c.max)));
    assert_eq!((lo, hi), (-9.0, 9.0));
}

const METER: TrackId = TrackId(7);

fn t(id: u64, path: &str) -> TrackInfo {
    TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(1))
}

/// Two tracks, one of them split into `n` numbers with ids that fall from 100, its items' lane `shown`.
fn split(n: usize, shown: bool) -> Vec<TrackInfo> {
    let mut out = vec![
        t(1, "meter.state"),
        TrackInfo {
            graph: Some(GraphInfo::Items { shown }),
            ..t(METER.0, "meter.reading")
        },
    ];
    out.extend((0..n).map(|index| TrackInfo {
        graph: Some(GraphInfo::Number { of: METER, index, under: 2 }),
        ..t(100 - index as u64, &format!("meter.reading.n{index}"))
    }));
    out
}

/// The lanes from the top: a group as its label with `+` or, folded, `-`, a track by its id.
fn shown(tracks: &[TrackInfo], layout: &LayoutOwned) -> String {
    let lanes = build(tracks, layout, ClockKey(1), |_, _| true);
    let word = |e: &Entry| match e {
        Entry::Group { label, collapsed, .. } => format!("{}{label}", if *collapsed { '-' } else { '+' }),
        Entry::Track { track, .. } => track.track.0.to_string(),
        Entry::View { view, .. } => view.clone(),
    };
    let words = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries)).map(word);
    words.collect::<Vec<_>>().join(" ")
}

#[test]
fn the_graphs_stand_in_a_group_of_their_tracks_name_in_the_types_order() {
    let layout = LayoutOwned::new("x");
    assert_eq!(shown(&split(3, true), &layout), "+meter +reading 7 100 99 98 1", "the items lead");
    assert_eq!(shown(&split(3, false), &layout), "+meter +reading 100 99 98 1", "the items have no lane");
}

#[test]
fn numbers_past_the_first_ones_wait_under_a_fold_that_counts_them() {
    let mut layout = LayoutOwned::new("x");
    let tracks = split(GRAPHS_SHOWN_MAX + 3, false);
    let folded = shown(&tracks, &layout);
    assert_eq!(folded, "+meter +reading 100 99 98 97 96 95 94 93 -3 more fields 1");
    assert!(layout.set_collapsed(&GroupKeyOwned::MoreFields { track: METER }, false), "it starts folded");
    assert_eq!(
        shown(&tracks, &layout),
        "+meter +reading 100 99 98 97 96 95 94 93 +3 more fields 92 91 90 1",
        "open, none is hidden"
    );
}

#[test]
fn the_graphs_go_with_their_track_into_a_group_a_person_made() {
    let mut layout = LayoutOwned::new("x");
    layout.groups.push(GroupDefOwned { name: "mine".into(), members: vec![METER], views: vec![] });
    assert_eq!(shown(&split(2, true), &layout), "+mine +reading 7 100 99 +meter 1");
}

#[test]
fn a_graph_moves_out_of_its_group_and_back() {
    let (tracks, mut layout) = (split(3, true), LayoutOwned::new("x"));
    let lane = |id| LaneTrack::of(TrackId(id));
    let path = |segments: &[&str]| Home::Path(segments.iter().map(|s| (*s).to_owned()).collect());
    move_lanes(&mut layout, &tracks, &[lane(99)], &Spot { home: path(&["meter"]), beside: Beside::Before(lane(1)) });
    assert_eq!(shown(&tracks, &layout), "+meter +reading 7 100 98 99 1");
    move_lanes(
        &mut layout,
        &tracks,
        &[lane(99)],
        &Spot {
            home: path(&["meter", "reading"]),
            beside: Beside::After(lane(100)),
        },
    );
    assert_eq!(shown(&tracks, &layout), "+meter +reading 7 100 99 98 1");
}

/// A track hanging under the items' lane keeps that lane, though only the graphs are asked for.
#[test]
fn the_items_keep_a_lane_another_hangs_under() {
    let mut tracks = split(1, false);
    tracks.push(TrackInfo { source: Some(METER), ..t(8, "found") });
    let lanes = shown(&tracks, &LayoutOwned::new("x"));
    assert!(lanes.split(' ').any(|w| w == "7"), "{lanes}");
}

#[test]
fn a_layout_says_items_until_asked_and_a_lane_has_the_last_word() {
    let mut layout = LayoutOwned::new("x");
    let lane = LaneTrack::of(METER);
    assert_eq!(layout.numbers(lane), LaneNumbers::Items, "as a layout saved before graphs");
    layout.numbers = LaneNumbers::Graphs;
    assert_eq!(layout.numbers(lane), LaneNumbers::Graphs);
    layout.lane_mut(METER).numbers = LaneNumbers::Items;
    assert_eq!(layout.numbers(lane), LaneNumbers::Items);
}
