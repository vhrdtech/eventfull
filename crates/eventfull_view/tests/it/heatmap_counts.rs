//! A histogram's grid of counts (AX-34): each column of its heat map draws one window's counts per bin, in order, on a
//! linear range from none to the most.

use eventfull_core::TrackId;
use eventfull_histogram::{EventsProducer, Producer, SettingsOwned};
use eventfull_samples::bundled::{Id, Msg};
use eventfull_samples::frames::{Frame, closed};
use eventfull_samples::ns_clock;
use eventfull_store::{ReadMode, RunOptions, RunReader};
use eventfull_view::Orientation;
use eventfull_view::heatmap::{self, AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelScale};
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

#[test]
fn each_column_draws_a_windows_counts_on_a_linear_range() {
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

    let clock = ns_clock().expect("a clock");
    // a column a millisecond: four to a window
    let axis = axis(&clock, 0.0, 0.08, 80.0);
    let input = HeatmapLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: 16.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor: HeatmapFloor::default(),
    };
    let result = RunReader::open(&path, run, ReadMode::Prefix).expect("the histogram");
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(result.chain_of(track), track, &input, &mut lane).expect("a lane");
    assert!(!lane.pending, "read whole in one layout");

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
