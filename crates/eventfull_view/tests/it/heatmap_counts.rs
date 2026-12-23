//! A histogram's grid of counts (AX-34): each column of its heat map draws one window's counts per bin, in order, on a
//! linear range from none to the most.

use eventfull_core::TrackId;
use eventfull_histogram::{EventsProducer, Producer, SettingsOwned};
use eventfull_samples::bundled::{Id, Msg};
use eventfull_samples::frames::{Frame, closed};
use eventfull_samples::ns_clock;
use eventfull_store::{ReadMode, RunOptions, RunReader};
use eventfull_time::{Clock, Tick};
use eventfull_view::Orientation;
use eventfull_view::heatmap::{self, AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelScale};
use eventfull_view::lane_card::{LaneTime, LaneValue};
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;

use crate::events::axis;

/// A window, ns: the windows lie end to end.
const WINDOW: u64 = 4_000_000;
/// The bins: the frames' standard IDs, 0x0f0 to 0x12f, four to a bin.
const BINS: usize = 16;

/// The frames' counts per window and bin, counted frame by frame, from the window holding the first frame.
fn counts(frames: &[Frame]) -> Vec<Vec<u32>> {
    let window = WINDOW.cast_signed();
    let mut rows: Vec<Vec<u32>> = Vec::new();
    let first = frames.first().expect("frames").0 / window;
    for f in frames {
        let k = usize::try_from(f.0 / window - first).expect("in order");
        rows.resize(rows.len().max(k + 1), vec![0; BINS]);
        if let Ok(Msg { id: Id::Standard(v), .. }) = Msg::from_ww_bytes_owned(&f.3) {
            *rows.get_mut(k).and_then(|r| r.get_mut(usize::from(v - 0x0f0) / 4)).expect("a bin of the window") += 1;
        }
    }
    rows
}

/// The histogram's lane over its first 80 ms, a column a millisecond and so four to a window, `across_px` thick.
fn lane(clock: &Clock, across_px: f64) -> HeatmapLane {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let (store, input) = closed(&path).expect("the input");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let s = SettingsOwned::of("id.Standard", (0x0f0, 4, 16), (exact_units::Nanos::new(WINDOW), exact_units::Nanos::new(WINDOW)));
    let chain = reader.chain_of(input.track);
    let mut p = Producer::begin(&store, (input.id, chain, input.track), &s, RunOptions::deterministic(), &no_resolve).expect("producer");
    p.catch_up(chain).expect("caught up");
    let (run, track): (_, TrackId) = (p.run().id(), p.track().expect("a grid"));
    p.finish().expect("closed");
    store.close().expect("store closed");

    let axis = axis(clock, 0.0, 0.08, 80.0);
    let input = HeatmapLaneInput {
        axis: &axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor: HeatmapFloor::default(),
    };
    let result = RunReader::open(&path, run, ReadMode::Prefix).expect("the histogram");
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(result.chain_of(track), track, &input, &mut lane).expect("a lane");
    assert!(!lane.pending, "read whole in one layout");
    lane
}

#[test]
fn each_column_draws_a_windows_counts_on_a_linear_range() {
    let lane = lane(&ns_clock().expect("a clock"), 16.0);

    let want = counts(&eventfull_samples::frames::frames().expect("frames"));
    let most = want.iter().flatten().max().copied().expect("counts");
    assert_eq!((lane.range.scale, lane.range.lo, lane.range.hi), (LevelScale::Linear, 0.0, f64::from(most)));
    assert_eq!(lane.rows, BINS, "a row a bin");
    // each column inside a window, a millisecond from its edges, draws that window's counts; a column on the edge
    // of two draws the greater count of each bin
    let mut drawn = 0;
    for column in (0..lane.columns).filter(|c| matches!(c % 4, 1 | 2)) {
        let row: Vec<f32> = (0..lane.rows).map(|r| lane.level(column, r)).collect();
        let Some(window) = want.get(column / 4) else {
            assert!(row.iter().all(|l| l.is_nan()), "column {column} past the last window: {row:?}");
            continue;
        };
        #[expect(clippy::cast_precision_loss, reason = "counts of a few frames")]
        let window: Vec<f32> = window.iter().map(|n| *n as f32).collect();
        assert_eq!(row, window, "column {column}: window {}", column / 4);
        drawn += 1;
    }
    assert_eq!(drawn, want.len() * 2, "two columns of every window");
}

/// The card over a histogram reads the items of the bin under the pointer, their share of the window's and how many
/// that has, from the window's start (TL-350).
#[test]
fn the_card_reads_a_bins_items_and_its_share_of_the_window() {
    let clock = ns_clock().expect("a clock");
    let across_px = 64.0;
    let lane = lane(&clock, across_px);
    let want = counts(&eventfull_samples::frames::frames().expect("frames"));
    let cells = want
        .iter()
        .take(20)
        .enumerate()
        .flat_map(|(k, w)| w.iter().enumerate().map(move |(bin, n)| (k, bin, *n)));
    let (window, bin, n) = cells.max_by_key(|(_, _, n)| *n).expect("counts");
    let all: u32 = want.get(window).expect("the window").iter().sum();
    #[expect(clippy::cast_precision_loss, reason = "a few windows and bins")]
    let (along, across) = (window as f64 * 4.0 + 1.5, across_px - (bin as f64 + 0.5) * across_px / BINS as f64);
    let start = i64::try_from(window).expect("a few windows") * WINDOW.cast_signed();
    let tick = Tick(start + WINDOW.cast_signed() * 3 / 8);
    let card = lane.card((along, across), (across_px, Orientation::Horizontal), (tick, &clock)).expect("a card");
    assert_eq!(card.key.as_ref().map(|k| k.value.clone()), Some(n.to_string()));
    assert_eq!(card.time, LaneTime::At(Tick(start)));
    assert!(
        card.beside.as_deref().is_some_and(|b| b.starts_with('4') && b.ends_with(" ms wide")),
        "{:?}",
        card.beside
    );
    let row = |name: &str| match card.rows.iter().find(|r| r.name == name).map(|r| &r.value) {
        Some(LaneValue::One(v)) => v.parse::<f64>().expect("a number"),
        other => panic!("{name}: {other:?}"),
    };
    assert!((row("window") - f64::from(all)).abs() < 0.5, "{:?}", card.rows);
    assert!((row("share") - 100.0 * f64::from(n) / f64::from(all)).abs() < 0.5, "{:?}", card.rows);
}
