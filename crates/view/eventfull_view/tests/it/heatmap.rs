//! The heat-map lane's layout over a spectrogram grid written to the real store: the raster's rows follow the chirp,
//! zoomed in from chunks and zoomed out from tile summaries, the levels' range from the grid's statistics, the
//! frequency ticks and the pointer's readout.

use eventfull_datagen::spectrum::{SPECTRUM_BINS, bin_hz, chirp_hz, spectrum_step};
use eventfull_samples::grid::{GridRun, SPECTROGRAM, chirp_run, spectrogram_steps};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::heatmap::{
    self, AxisDirection, FLOOR_PERCENTILE_DEFAULT, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelScale, LevelSpan,
    LevelsShown, Source, grid_nearest,
};
use eventfull_view::jump::{GridPart, grid_neighbours};
use eventfull_view::lane_card::LaneValue;
use eventfull_view::{Orientation, TimeAxis};

use crate::events::axis;
use crate::jump::{ends, step};

/// The lanes' thickness, points: four bins to a row.
const ACROSS_PX: f64 = 128.0;
/// Layouts of one view until its lane is whole, at most.
const LAYOUTS_MAX: usize = 100;
/// Layouts of a budget of 64 blocks a preview takes at most to fill the window: its blocks in whole columns.
const PREVIEW_LAYOUTS_MAX: usize = 8;

/// The chirp run's seed.
const SEED: u64 = 3;

fn run() -> GridRun {
    chirp_run(SEED).expect("the chirp run")
}

/// The lowest level the chirp run holds, dB, from the data it was written from.
fn lowest_db() -> f64 {
    let mut powers = Vec::new();
    (0..spectrogram_steps()).for_each(|step| spectrum_step(SEED, step, &mut powers));
    10.0 * f64::from(powers.into_iter().fold(f32::INFINITY, f32::min)).log10()
}

fn layout(run: &GridRun, axis: &TimeAxis) -> HeatmapLane {
    layout_by(run, axis, HeatmapBudget::default())
}

/// [layout] with `budget` a layout.
fn layout_by(run: &GridRun, axis: &TimeAxis, budget: HeatmapBudget) -> HeatmapLane {
    let mut lane = HeatmapLane::default();
    layout_again(run, axis, (budget, HeatmapFloor::default(), AxisDirection::Rising), &mut lane);
    lane
}

/// [layout] with `budget` a layout, `floor` and the fixed axis running `direction`, into `lane`.
fn layout_again(
    run: &GridRun,
    axis: &TimeAxis,
    (budget, floor, direction): (HeatmapBudget, HeatmapFloor, AxisDirection),
    lane: &mut HeatmapLane,
) {
    let input = HeatmapLaneInput {
        axis,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        direction,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget,
        floor,
    };
    let mut blocks = 0;
    for _ in 0..LAYOUTS_MAX {
        heatmap::layout_into(run.chain(), run.track(), &input, lane).expect("a lane");
        blocks += lane.blocks;
        if !lane.pending {
            lane.blocks = blocks;
            return;
        }
    }
    panic!("the lane is whole after {LAYOUTS_MAX} layouts");
}

/// The row holding the highest level of `column`.
fn peak_row(lane: &HeatmapLane, column: usize) -> Option<usize> {
    (0..lane.rows)
        .filter(|r| !lane.level(column, *r).is_nan())
        .max_by(|a, b| lane.level(column, *a).total_cmp(&lane.level(column, *b)))
}

/// The row frequency `hz` lies in.
fn row_of(lane: &HeatmapLane, hz: f64) -> f64 {
    let top = bin_hz(SPECTRUM_BINS - 1) + bin_hz(1) / 2.0;
    (hz + bin_hz(1) / 2.0) / (top + bin_hz(1) / 2.0) * lane.rows as f64
}

#[test]
fn zoomed_in_the_rows_follow_the_chirp_from_the_chunks() {
    let run = run();
    let ns = run.clock();
    let lane = layout(&run, &axis(ns, 1.0, 0.5, 800.0));
    // one column past the window's end
    assert_eq!((lane.columns, lane.rows), (801, 128));
    assert!(matches!(lane.source, Source::Cells { .. }), "{:?}", lane.source);
    assert_eq!(lane.unread, 0);
    for column in [10, 400, 790] {
        let t = 1.0 + (column as f64 + 0.5) / 1600.0;
        let want = row_of(&lane, chirp_hz(t));
        let got = peak_row(&lane, column).expect("levels") as f64;
        assert!((got - want).abs() <= 1.5, "column {column}: the chirp's row {want}, the peak at {got}");
    }
}

#[test]
fn zoomed_out_the_lane_reads_tile_summaries_and_still_shows_the_chirp() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 0.0, SPECTROGRAM.as_secs_f64(), 100.0));
    assert!(matches!(lane.source, Source::Nodes { .. }), "{:?}", lane.source);
    for column in [20, 70] {
        let t = SPECTROGRAM.as_secs_f64() * (column as f64 + 0.5) / 100.0;
        let want = row_of(&lane, chirp_hz(t));
        let got = peak_row(&lane, column).expect("levels") as f64;
        // a node spans a tile of four bins and the chirp's sweep over its steps
        assert!((got - want).abs() <= 3.0, "column {column}: the chirp's row {want}, the peak at {got}");
    }
}

#[test]
fn a_short_window_reads_only_the_blocks_meeting_it() {
    let run = run();
    // a budget past the grid's blocks: each lane whole in one layout, no preview read
    let all = HeatmapBudget { blocks: usize::MAX };
    let whole = layout_by(&run, &axis(run.clock(), 0.0, SPECTROGRAM.as_secs_f64(), 4000.0), all);
    let short = layout_by(&run, &axis(run.clock(), 2.0, 0.1, 200.0), all);
    assert_eq!((whole.source, short.source), (Source::Cells { level: 2 }, Source::Cells { level: 2 }));
    // a read takes the units of time steps a short window meets: here two units, of the grid's nine
    assert!(short.blocks * 2 < whole.blocks, "{} blocks of {}", short.blocks, whole.blocks);
}

#[test]
fn the_levels_range_from_the_grids_statistics_in_decibels() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 2.0, 0.1, 200.0));
    assert_eq!(lane.range.scale, LevelScale::Decibels);
    // the chirp's line is 1e-2 over the floor: −20 dB
    assert!((lane.range.hi - -20.0).abs() < 0.1, "the top: {}", lane.range.hi);
    let lowest = lowest_db();
    assert!((lane.range.lo - lowest).abs() < 1e-3, "the bottom {} at the lowest level {lowest}", lane.range.lo);
    let drawn = lane.levels.iter().filter(|l| !l.is_nan()).fold(f32::INFINITY, |a, l| a.min(*l));
    assert!(
        f64::from(drawn) >= lane.range.lo - 1e-3,
        "no level below the range: {drawn} under {}",
        lane.range.lo
    );
}

/// A view that moves by a part of a pixel keeps every column's levels: the columns stand at the same times, so the
/// picture slides and doesn't walk (TL-299). Zoomed in from chunks and zoomed out from tile summaries.
#[test]
fn a_view_moving_by_parts_of_a_pixel_keeps_its_columns() {
    let run = run();
    for (from_s, len_s, px) in [(1.0, 0.5, 300.0), (0.25, SPECTROGRAM.as_secs_f64() / 2.0, 100.0)] {
        let px_s = len_s / px;
        let still = layout(&run, &axis(run.clock(), from_s, len_s, px));
        for moved_px in [0.3, 0.5, 1.7, 12.4] {
            let lane = layout(&run, &axis(run.clock(), from_s + moved_px * px_s, len_s, px));
            let columns = (moved_px + lane.start_px - still.start_px) / still.column_px;
            let shift = columns.round() as usize;
            assert!((columns - shift as f64).abs() < 1e-3, "whole columns apart: {columns}");
            // the columns at an end are cut by the window
            for column in 2..lane.columns.min(still.columns) - shift - 2 {
                for row in 0..lane.rows {
                    let (a, b) = (still.level(column + shift, row), lane.level(column, row));
                    assert!(a.to_bits() == b.to_bits(), "{moved_px} px on, column {column} row {row}: {a} then {b}");
                }
            }
        }
    }
}

#[test]
fn a_floor_of_another_percentile_moves_the_ranges_bottom() {
    let run = run();
    let axis = axis(run.clock(), 2.0, 0.1, 200.0);
    let mut lane = HeatmapLane::default();
    let budget = HeatmapBudget::default();
    let [lowest, default, median, again] = [0.0, FLOOR_PERCENTILE_DEFAULT, 50.0, FLOOR_PERCENTILE_DEFAULT].map(|percentile| {
        layout_again(
            &run,
            &axis,
            (
                budget,
                HeatmapFloor {
                    percentile,
                    levels: LevelsShown::Quietest,
                    ..HeatmapFloor::default()
                },
                AxisDirection::Rising,
            ),
            &mut lane,
        );
        lane.range.lo
    });
    let bottoms = [lowest, default, median, again];
    assert!(lowest < default, "the bottom rises with the percentile: {bottoms:?}");
    assert!(default < median, "the bottom rises with the percentile: {bottoms:?}");
    assert_eq!(default, again, "the same floor again: {bottoms:?}");
    assert!((lane.range.hi - -20.0).abs() < 0.1, "the top stays: {}", lane.range.hi);
}

#[test]
fn the_frequency_ticks_sit_on_round_kilohertz() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 2.0, 0.1, 200.0));
    assert_eq!((lane.name.as_str(), lane.unit.as_str()), ("frequency", "Hz"));
    let texts: Vec<&str> = lane.ticks.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["0 kHz", "20 kHz", "40 kHz", "60 kHz", "80 kHz"]);
    assert!(lane.ticks.iter().map(|t| t.at).is_sorted(), "ticks rise across");
    let at_40k = lane.ticks.get(2).map(|t| t.at).expect("a tick");
    let want = (40_000.0 + bin_hz(1) / 2.0) / (bin_hz(SPECTRUM_BINS - 1) + bin_hz(1));
    assert!((at_40k - want).abs() < 1e-9, "40 kHz at {at_40k}, want {want}");
}

/// With time down the ticks' texts lie side by side: fewer fit across the same lane.
#[test]
fn time_down_the_ticks_leave_room_for_their_texts() {
    let run = run();
    let a = axis(run.clock(), 2.0, 0.1, 200.0);
    let input = HeatmapLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Vertical,
        direction: AxisDirection::Rising,
        across_px: 250.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget::default(),
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
    let texts: Vec<&str> = lane.ticks.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts, ["0 kHz", "20 kHz", "40 kHz", "60 kHz", "80 kHz"]);
    let gaps: Vec<f64> = lane.ticks.iter().zip(lane.ticks.iter().skip(1)).map(|(a, b)| (b.at - a.at) * 250.0).collect();
    assert!(gaps.iter().all(|g| *g >= 48.0), "{gaps:?}");
}

#[test]
fn the_pointer_reads_frequency_and_level() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 1.0, 0.5, 800.0));
    let column = 400;
    let row = peak_row(&lane, column).expect("levels");
    // a horizontal lane's low end is at its bottom: row 0 is the last point across
    let across = ACROSS_PX - (row as f64 + 0.5);
    let p = lane
        .pointed(column as f64 + 0.5, across, ACROSS_PX, Orientation::Horizontal)
        .expect("a level there");
    assert!(p.coordinate.ends_with(" kHz"), "{}", p.coordinate);
    assert!(p.level.ends_with(" dB"), "{}", p.level);
    let level: f64 = p.level.trim_end_matches(" dB").replace('\u{2212}', "-").parse().expect("a number");
    assert!((level - -20.0).abs() < 2.0, "the chirp's level: {}", p.level);
    assert_eq!(lane.pointed(-1.0, across, ACROSS_PX, Orientation::Horizontal), None);
    assert_eq!(lane.pointed(10.0, ACROSS_PX, ACROSS_PX, Orientation::Horizontal), None);
}

/// TL-157: the coordinate and the level under the pointer are as wide in every row of a column, and the legend's two
/// texts carry no spaces before them.
#[test]
fn the_pointer_moves_no_digit_from_row_to_row() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 1.0, 0.5, 800.0));
    let read = |y: u32| lane.pointed(400.5, f64::from(y) + 0.5, ACROSS_PX, Orientation::Horizontal);
    let texts: Vec<_> = (0..ACROSS_PX as u32).filter_map(read).map(|p| (p.coordinate, p.level)).collect();
    assert!(texts.len() > 100, "levels in most rows: {}", texts.len());
    let width = |t: &(String, String)| (t.0.chars().count(), t.1.chars().count());
    let first = texts.first().map(width).expect("a level");
    let moved: Vec<_> = texts.iter().filter(|t| width(t) != first).collect();
    assert!(moved.is_empty(), "{moved:?} beside {:?}", texts.first());
    let (lo, hi) = lane.range_texts();
    assert!(lo.starts_with('\u{2212}') && hi.starts_with('\u{2212}') && hi.ends_with(" dB"), "{lo:?} to {hi:?}");
}

/// A falling lane keeps its rows and reads its low end at the top (TL-270).
#[test]
fn a_falling_lane_reads_its_low_end_at_the_top() {
    let run = run();
    let a = axis(run.clock(), 1.0, 0.5, 800.0);
    let rising = layout(&run, &a);
    let mut falling = HeatmapLane::default();
    let ask = (HeatmapBudget::default(), HeatmapFloor::default(), AxisDirection::Falling);
    layout_again(&run, &a, ask, &mut falling);
    assert_eq!(falling.direction, AxisDirection::Falling);
    assert_eq!(falling.levels, rising.levels, "the same rows, row 0 still the low end");
    let column = 400;
    let row = peak_row(&falling, column).expect("levels");
    let along = column as f64 + 0.5;
    let from_top = row as f64 + 0.5;
    let read = falling.pointed(along, from_top, ACROSS_PX, Orientation::Horizontal);
    let mirror = rising.pointed(along, ACROSS_PX - from_top, ACROSS_PX, Orientation::Horizontal);
    assert!(read.is_some(), "a level there");
    assert_eq!(read, mirror, "row {row} from the top reads as it does from the bottom of a rising lane");
}

#[test]
fn a_window_past_the_recording_leaves_the_lane_empty() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 100.0, 1.0, 200.0));
    assert!(lane.levels.iter().all(|l| l.is_nan()), "no levels past the end");
    assert_eq!(lane.blocks, 0);
}

#[test]
fn the_same_view_keeps_its_layout_and_a_new_one_reads_again() {
    let run = run();
    let a = axis(run.clock(), 1.0, 0.5, 800.0);
    let input = HeatmapLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget: HeatmapBudget::default(),
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    let mut layouts = 0;
    while layouts == 0 || lane.pending {
        assert!(layouts < LAYOUTS_MAX, "the lane is whole after {LAYOUTS_MAX} layouts");
        heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
        layouts += 1;
    }
    assert!(layouts > 1, "the window's blocks are past one layout's budget");
    let first = lane.version;
    heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
    assert_eq!(lane.version, first, "the same view stands");
    let b = axis(run.clock(), 4.0, 0.5, 800.0);
    heatmap::layout_into(run.chain(), run.track(), &HeatmapLaneInput { axis: &b, ..input }, &mut lane).expect("a lane");
    assert_ne!(lane.version, first, "a panned view is laid out again");
    assert!(lane.blocks > 0, "a window not read yet reads");
}

/// A pan or a zoom draws the levels earlier layouts read (TL-231): within what they read it reads no block, and draws
/// what a fresh lane draws.
#[test]
fn a_pan_or_a_zoom_within_what_was_read_reads_nothing() {
    let run = run();
    let all = HeatmapBudget { blocks: usize::MAX };
    let a = axis(run.clock(), 0.0, SPECTROGRAM.as_secs_f64(), 2000.0);
    let input = HeatmapLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget: all,
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
    assert!(!lane.pending && lane.blocks > 0, "read whole: {} blocks", lane.blocks);
    for (from, len) in [(0.3, SPECTROGRAM.as_secs_f64()), (1.0, 2.5), (2.0, 0.2)] {
        let b = axis(run.clock(), from, len, 2000.0);
        heatmap::layout_into(run.chain(), run.track(), &HeatmapLaneInput { axis: &b, ..input }, &mut lane).expect("a lane");
        let fresh = layout_by(&run, &b, all);
        assert_eq!(lane.source, fresh.source, "{from} s for {len} s");
        assert_eq!(lane.blocks, 0, "{from} s for {len} s reads nothing");
        let same = lane.levels.iter().zip(&fresh.levels).all(|(x, y)| x.to_bits() == y.to_bits());
        assert!(same, "{from} s for {len} s: the levels of a fresh lane");
    }
}

/// A layout past its budget shows a coarser picture where it read nothing yet, and the next layouts of the same view
/// read on until the lane is the one a whole read gives (TL-231).
#[test]
fn a_layout_past_its_budget_shows_a_preview_and_reads_on() {
    let run = run();
    let a = axis(run.clock(), 0.0, SPECTROGRAM.as_secs_f64(), 2000.0);
    let input = HeatmapLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: 64 },
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    let shown = |lane: &HeatmapLane| (0..lane.columns).filter(|c| (0..lane.rows).any(|r| !lane.level(*c, r).is_nan())).count();
    let mut layouts = 0;
    while layouts < PREVIEW_LAYOUTS_MAX && shown(&lane) * 10 <= lane.columns * 9 {
        heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
        assert!(lane.pending, "layout {layouts}: a budget of 64 blocks reads part of the window");
        assert!(lane.blocks <= 64 + 64, "layout {layouts}: a band of tiles past the budget at most: {}", lane.blocks);
        layouts += 1;
    }
    assert!(
        shown(&lane) * 10 > lane.columns * 9,
        "the preview fills the columns: {} of {}",
        shown(&lane),
        lane.columns
    );
    while lane.pending {
        assert!(layouts < LAYOUTS_MAX * 10, "whole after {} layouts", LAYOUTS_MAX * 10);
        heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
        layouts += 1;
    }
    let whole = layout_by(&run, &a, HeatmapBudget { blocks: usize::MAX });
    let same = lane.levels.iter().zip(&whole.levels).all(|(x, y)| x.to_bits() == y.to_bits());
    assert!(same, "after {layouts} layouts the lane is the one a whole read gives");
}

/// A grid of many steps opened at once fills a column at a time: each layout past its budget draws a column in every
/// row or in none, not a band of low rows across the whole window (TL-231). The preview's coarse columns come first;
/// the window's own read oldest first.
#[test]
fn a_grid_opened_at_once_fills_column_by_column() {
    let run = run();
    let a = axis(run.clock(), 0.0, SPECTROGRAM.as_secs_f64(), 2000.0);
    let input = HeatmapLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: 64 },
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    for layouts in 1..LAYOUTS_MAX * 10 {
        heatmap::layout_into(run.chain(), run.track(), &input, &mut lane).expect("a lane");
        let rows_at = |c: usize| (0..lane.rows).filter(|r| !lane.level(c, *r).is_nan()).count();
        let short: Vec<(usize, usize)> = (0..lane.columns).map(|c| (c, rows_at(c))).filter(|(_, n)| (1..lane.rows).contains(n)).collect();
        assert!(short.is_empty(), "layout {layouts}: columns drawn in some of {} rows: {short:?}", lane.rows);
        if layouts == 1 {
            assert!(lane.pending, "a budget of 64 blocks reads part of the window");
        }
        if !lane.pending {
            assert!(layouts > 2, "the fill spans several layouts: {layouts}");
            return;
        }
    }
    panic!("whole after {} layouts", LAYOUTS_MAX * 10);
}

#[test]
fn jumps_and_snaps_go_to_the_grids_time_steps() {
    let run = run();
    let index = run.chain().grid_index(run.track()).expect("an index");
    let (first, last) = index.ticks().expect("steps");
    let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    let parts = [GridPart { index: std::sync::Arc::clone(&index), place: None, owns: all }];
    let period = index.tick_of(1).expect("a step") - first;
    // 10 points a column: each one
    let px = period as f64 / 10.0;
    let at = |from: i64, px: f64| ends(grid_neighbours(&parts, &step(from, px)).expect("reads"));
    assert_eq!(at(first, px), (None, index.tick_of(1)));
    assert_eq!(at(index.tick_of(5).expect("a step"), px), (index.tick_of(4), index.tick_of(6)));
    assert_eq!(at(first - 100, px), (None, Some(first)));
    assert_eq!(at(last + 100, px), (Some(last), None));
    // a column a point: past many of them at once, still onto one
    let on = at(first, period as f64).1.expect("a stop");
    let item = index.item_at(on).expect("a column");
    assert_eq!(index.tick_of(item), Some(on), "on a column's start");
    assert!(item > 40, "48 points on or more: {item}");
    let step1 = index.tick_of(1).expect("a step");
    assert_eq!(grid_nearest(&index, first - 5), Some(Tick(first)));
    assert_eq!(grid_nearest(&index, step1 - 1), Some(Tick(step1)));
    assert_eq!(grid_nearest(&index, first + 1), Some(Tick(first)));
    assert_eq!(grid_nearest(&index, last + 1_000_000), Some(Tick(last)));
}

/// Steps over two layers stop at the last column before the gap between them and the first after it, at any zoom.
#[test]
fn jumps_stop_at_both_edges_of_a_gap_between_layers() {
    let grids = eventfull_samples::grid::LayeredGrid::new(3).expect("two spectrograms on one track");
    let reads: Vec<_> = grids.runs.iter().map(|run| grids.store.read_run(*run).expect("the run reads")).collect();
    let indexes: Vec<_> = reads.iter().map(|r| r.chain_of(grids.track).grid_index(grids.track).expect("an index")).collect();
    let [one, two] = &indexes[..] else { panic!("two layers") };
    let (a, b) = (one.ticks().expect("steps"), two.ticks().expect("steps"));
    assert!(b.0 > a.1, "a gap between them");
    let owns = |from: i64, to: i64| TickSpan::new(Tick(from), Tick(to)).expect("a span");
    let parts = [
        GridPart {
            index: std::sync::Arc::clone(one),
            place: None,
            owns: owns(a.0, a.1 + 1),
        },
        GridPart {
            index: std::sync::Arc::clone(two),
            place: None,
            owns: owns(b.0, b.1 + 1),
        },
    ];
    for px in [100_000.0, 10_000_000.0] {
        let at = |from: i64| ends(grid_neighbours(&parts, &step(from, px)).expect("reads"));
        assert_eq!(at(a.1).1, Some(b.0), "on over the gap at {px}");
        assert_eq!(at(b.0).0, Some(a.1), "back over it at {px}");
        assert_eq!(at(a.1 + (b.0 - a.1) / 2), (Some(a.1), Some(b.0)), "from inside it at {px}");
    }
}

/// A lane over two layers (TL-255) draws each layer's grid over the ticks it owns, and nothing where none does: the
/// first spectrogram over its 6 s, a gap, the second from 8 s.
#[test]
fn a_lane_over_layers_draws_each_over_its_own_ticks() {
    let grids = eventfull_samples::grid::LayeredGrid::new(3).expect("two spectrograms on one track");
    let reads: Vec<_> = grids.runs.iter().map(|run| grids.store.read_run(*run).expect("the run reads")).collect();
    let clock = eventfull_samples::ns_clock().expect("clock");
    let second = eventfull_samples::grid::SECOND_FROM;
    let owns = [
        [TickSpan::new(Tick(0), Tick(6_000_000_000)).expect("ordered")],
        [TickSpan::new(second, Tick(second.0 + 6_000_000_000)).expect("ordered")],
    ];
    let layers: Vec<_> = reads
        .iter()
        .zip(&owns)
        .map(|(held, owns)| heatmap::HeatmapLayer { chain: held.chain_of(grids.track), owns, clock: None })
        .collect();
    // 14 s over 700 points: 50 a second
    let axis = axis(&clock, 0.0, 14.0, 700.0);
    let input = HeatmapLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: ACROSS_PX,
        pixels_per_point: 1.0,
        budget: HeatmapBudget::default(),
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    for _ in 0..LAYOUTS_MAX {
        heatmap::layout_layers_into(&layers, grids.track, &input, &mut lane).expect("a lane");
        if !lane.pending {
            break;
        }
    }
    assert!(!lane.pending, "whole after {LAYOUTS_MAX} layouts");
    // one column past the window's end
    assert_eq!((lane.columns, lane.rows), (701, 128));
    let drawn = |column: usize| (0..lane.rows).any(|r| !lane.level(column, r).is_nan());
    // 50 columns a second
    for (column, what) in [
        (5, "the first at 0.1 s"),
        (295, "the first at 5.9 s"),
        (405, "the second at 8.1 s"),
        (695, "the second at 13.9 s"),
    ] {
        assert!(drawn(column), "{what}");
    }
    for (column, what) in [(305, "6.1 s"), (350, "7 s"), (395, "7.9 s")] {
        assert!(!drawn(column), "nothing at {what}, between them");
    }
    let version = lane.version;
    heatmap::layout_layers_into(&layers, grids.track, &input, &mut lane).expect("a lane");
    assert_eq!(lane.version, version, "the same view keeps the picture");
}

/// What a lane shows sets where its range starts (TL-294): all, at the lowest level; the quietest area's average, near
/// −89 dB; a span, that far below its top, or at that average where it is higher.
#[test]
fn the_levels_shown_set_where_the_range_starts() {
    let run = run();
    let axis = axis(run.clock(), 2.0, 0.1, 200.0);
    let mut lane = HeatmapLane::default();
    let shown = [
        LevelsShown::All,
        LevelsShown::Quietest,
        LevelsShown::Span(LevelSpan::new(60)),
        LevelsShown::Span(LevelSpan::new(120)),
    ];
    let [all, quietest, narrow, wide] = shown.map(|levels| {
        let floor = HeatmapFloor { levels, ..HeatmapFloor::default() };
        layout_again(&run, &axis, (HeatmapBudget::default(), floor, AxisDirection::Rising), &mut lane);
        (lane.range.lo, lane.range.hi)
    });
    assert!((all.0 - lowest_db()).abs() < 1e-3, "the lowest level: {all:?}");
    // the 5th percentile of the tiles' means: over 1e-9.5, −95 dB, by its spread of ±5 dB and its knee
    assert!(quietest.0 > -92.0 && quietest.0 < -86.0, "the quietest area's average: {quietest:?}");
    assert!((narrow.0 - (narrow.1 - 60.0)).abs() < 1e-9, "sixty below the top: {narrow:?}");
    assert_eq!(wide, quietest, "the average inside the span");
}

/// The card gives the level beside the title, the frequencies under the point and how many cells it stands for
/// (TL-350).
#[test]
fn the_card_reads_the_level_and_how_many_cells_share_the_point() {
    let run = run();
    let lane = layout(&run, &axis(run.clock(), 1.0, 0.5, 800.0));
    let row = peak_row(&lane, 400).expect("levels");
    let across = ACROSS_PX - (row as f64 + 0.5);
    let tick = Tick(1_000_000_000 + 400_i64 * 625_000 + 312_500);
    let at = |along| lane.card((along, across), (ACROSS_PX, Orientation::Horizontal), (tick, run.clock()));
    let card = at(400.5).expect("a level there");
    let key = card.key.as_ref().expect("the level");
    let level: f64 = key.value.replace('\u{2212}', "-").parse().expect("a number");
    assert!((level - -20.0).abs() < 2.0 && key.unit == "dB", "the chirp's level: {key:?}");
    assert_eq!(card.rows.first().map(|r| r.name.as_str()), Some("frequency"));
    let shows = card.rows.iter().find(|r| r.name == "shows").map(|r| &r.value);
    assert!(
        matches!(shows, Some(LaneValue::One(v)) if v.starts_with("most of ") && v.ends_with(" cells")),
        "four bins to a row: {:?}",
        card.rows
    );
    assert_eq!(at(-1.0), None, "off the lane");
}
