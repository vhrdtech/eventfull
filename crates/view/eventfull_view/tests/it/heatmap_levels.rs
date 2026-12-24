//! A spectrogram's compact form against its f32 power (AX-26): the same sound's heat map, zoomed in, between and
//! zoomed out, differs in no cell by more than half a level step: over the same range, in no colour by more than a
//! step. Its own range differs by less than a colour step at its top and two at its floor. Against today's f32 form with space overviews it differs only
//! where an overview's cell spread a peak into the next row.

use std::path::Path;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_samples::ns_clock;
use eventfull_spectrogram::{Precision, Producer, Settings, Threads};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, Tick};
use eventfull_view::heatmap::{
    self, AxisDirection, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelScale, LevelSpan, LevelsShown,
};
use eventfull_view::{Orientation, TimeAxis};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::events::axis;

/// The sound's sample rate, Hz.
const RATE_HZ: u32 = 48_000;
/// The sound's length, seconds.
const SECONDS: u32 = 6;
/// A short sound's sample rate, Hz, and its length, seconds: its spectrogram fits one piece, without a summary level
/// while written.
const SHORT: (u32, u32) = (8_000, 20);
/// The spectrogram's FFT: 257 bins, a step of 256 samples.
const FFT: u32 = 512;
/// The 0.1 dB steps' worst rounding, with an f32 level's own error.
const HALF_STEP_DB: f32 = 0.05 + 1e-3;
/// How far the two forms' floors may lie apart, dB: a tile's mean level lies [eventfull_view::heatmap] 2.5 dB below its
/// mean power's level on average only, and the 5th percentile of a node's mean of 32 cells spreads 0.36 dB more as
/// levels than as powers; nodes of more cells, on a longer sound, bring both closer.
const FLOOR_OFF_DB: f64 = 0.4;

pub(crate) fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("test".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// White noise at about -50 dB of full scale, a tone at 5/48 of `rate_hz` and a chirp from 1/48 to 20/48 of it
/// fading in and out, `seconds` long: at 48 kHz, a tone at 5 kHz and a chirp from 1 to 20 kHz.
fn sound((rate_hz, seconds): (u32, u32)) -> Vec<i16> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let n = seconds * rate_hz;
    let rate = f64::from(rate_hz);
    (0..n)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let t = f64::from(i) / rate;
            let [hi, lo, ..] = x.to_be_bytes();
            let noise = f64::from(i16::from_be_bytes([hi, lo])) / 32768.0 * 0.005;
            let tone = 0.1 * libm::sin(2.0 * std::f64::consts::PI * rate * 5.0 / 48.0 * t);
            // a chirp's phase: 1/48 of the rate rising 19/48 of it over the sound
            let phase = 2.0 * std::f64::consts::PI * (rate / 48.0 * t + rate * 19.0 / 48.0 / (2.0 * f64::from(seconds)) * t * t);
            let fade = libm::sin(std::f64::consts::PI * t / f64::from(seconds));
            let v = noise + tone + 0.3 * fade * libm::sin(phase);
            (v * 32767.0) as i16
        })
        .collect()
}

/// A closed run `name` in `project` of sound `samples` at `rate_hz` on `clock`, its track defined the same in every
/// such run: the run and its track.
fn sound_run(project: &ProjectFile, (name, clock): (&str, &Clock), (rate_hz, samples): (u32, &[i16])) -> (RunId, TrackId) {
    let mut w = RunWriter::begin_in(project, &record(name), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(clock).expect("clock");
    let def = TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x50d),
        clock: ww_tape::ClockNum::new(c),
        dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: "mic".into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I16), unit: None },
        label: "mic".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::new(1_000_000_000, u64::from(rate_hz)).expect("a rate"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    };
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("series");
    s.push_samples(samples).expect("the sound");
    let run = (w.id(), eventfull_store::describe::track_def_id(&def));
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    run
}

/// The spectrogram of sound `samples` at `rate_hz` with `settings` in a new project file at `path`: the reader of its
/// run and its track. `live` takes them first, its steps sealed and its run still open.
fn spectrogram(
    path: &Path,
    clock: &Clock,
    settings: Settings,
    (rate_hz, samples): (u32, &[i16]),
    live: impl FnOnce(RunReader, TrackId),
) -> (RunReader, TrackId) {
    let project = ProjectFile::create(path, ProjectOptions::deterministic()).expect("project");
    let (input, track) = sound_run(&project, ("mic", clock), (rate_hz, samples));
    let reader = RunReader::open(path, input, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(track);
    let mut p = Producer::begin(
        &project,
        input,
        chain,
        track,
        settings,
        RunOptions::deterministic(),
        Threads::new(2).expect("threads"),
    )
    .expect("producer");
    p.catch_up(chain).expect("caught up");
    p.seal().expect("sealed");
    let (run, grid) = (p.run().id(), eventfull_store::describe::track_def_id(p.def()));
    live(RunReader::open(path, run, ReadMode::Prefix).expect("the live spectrogram"), grid);
    let (run, grid) = (p.run().id(), eventfull_store::describe::track_def_id(p.def()));
    p.finish().expect("closed");
    project.close().expect("project closed");
    (RunReader::open(path, run, ReadMode::Prefix).expect("the spectrogram"), grid)
}

/// The lane of grid `track` of `reader` over `axis`, `across` points thick, read whole.
fn layout(reader: &RunReader, track: TrackId, clock: &Clock, view: (&TimeAxis, f64)) -> HeatmapLane {
    layout_showing(reader, (track, LevelsShown::default()), clock, view)
}

/// [layout] showing `levels`.
fn layout_showing(reader: &RunReader, (track, levels): (TrackId, LevelsShown), clock: &Clock, view: (&TimeAxis, f64)) -> HeatmapLane {
    layout_with(reader, (track, HeatmapFloor { levels, ..HeatmapFloor::default() }), clock, view)
}

/// [layout] of the range `floor` asks.
fn layout_with(
    reader: &RunReader,
    (track, floor): (TrackId, HeatmapFloor),
    clock: &Clock,
    (axis, across): (&TimeAxis, f64),
) -> HeatmapLane {
    let input = HeatmapLaneInput {
        axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: across,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor,
    };
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(reader.chain_of(track), track, &input, &mut lane).expect("a lane");
    assert!(!lane.pending, "read whole in one layout");
    lane
}

/// The lowest level all of a grid may start at, dB below its top: far under a 16-bit sound's quietest cell, and over the
/// value of no power, read as a level.
const LOWEST_BELOW_TOP_DB: f64 = 250.0;

/// The colour steps of a colour map across a lane's range.
const COLOUR_STEPS: f64 = 255.0;

/// How far lane `b` lies from lane `a` of the same view: the most a level differs, dB, and the most the colour of a
/// cell moves along the colour map, in colour steps, over `a`'s range and each lane in its own; asserts both draw the
/// same cells, over half the lane.
fn differ(a: &HeatmapLane, b: &HeatmapLane, what: &str) -> (f32, f64, f64) {
    assert_eq!((a.columns, a.rows), (b.columns, b.rows), "{what}");
    let (mut level_off, mut shared_off, mut colour_off, mut drawn) = (0f32, 0f64, 0f64, 0);
    for column in 0..a.columns {
        for row in 0..a.rows {
            let (la, lb) = (a.level(column, row), b.level(column, row));
            assert_eq!(la.is_nan(), lb.is_nan(), "{what}: column {column} row {row}: {la} {lb}");
            if la.is_nan() {
                continue;
            }
            drawn += 1;
            level_off = level_off.max((la - lb).abs());
            let shared = (a.range.along(f64::from(la)) - a.range.along(f64::from(lb))).abs();
            shared_off = shared_off.max(shared * COLOUR_STEPS);
            let along = (a.range.along(f64::from(la)) - b.range.along(f64::from(lb))).abs();
            colour_off = colour_off.max(along * COLOUR_STEPS);
        }
    }
    assert!(drawn > a.columns * a.rows / 2, "{what}: {drawn} cells drawn");
    (level_off, shared_off, colour_off)
}

#[test]
fn the_compact_form_draws_the_heat_map_of_f32_power_to_a_colour_step() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let compact = Settings::stft(FFT, FFT / 2);
    assert_eq!(
        (compact.precision, compact.overviews, compact.tile_bins),
        (Precision::DeciDecibels, false, 2),
        "the default"
    );
    let today = Settings {
        precision: Precision::Power,
        overviews: true,
        tile_bins: 4,
        ..compact
    };
    let power = Settings { precision: Precision::Power, ..compact };
    let sound = sound((RATE_HZ, SECONDS));
    let today = spectrogram(&root.path().join("today.wwt"), &clock, today, (RATE_HZ, &sound), |_, _| ());
    let power = spectrogram(&root.path().join("power.wwt"), &clock, power, (RATE_HZ, &sound), |_, _| ());
    let levels = spectrogram(&root.path().join("levels.wwt"), &clock, compact, (RATE_HZ, &sound), |_, _| ());
    let secs = f64::from(SECONDS);
    // zoomed in: a row a bin; between: four bins a row; zoomed out: the whole sound
    let views = [
        (axis(&clock, 2.0, 0.5, 400.0), 257.0),
        (axis(&clock, 1.0, 2.0, 600.0), 64.0),
        (axis(&clock, 0.0, secs, 100.0), 128.0),
    ];
    for (k, (axis, across)) in views.iter().enumerate() {
        let [t, a, b] = [&today, &power, &levels].map(|(r, g)| layout(r, *g, &clock, (axis, *across)));
        assert_eq!((a.range.scale, b.range.scale), (LevelScale::Decibels, LevelScale::Levels), "view {k}");
        assert_eq!(a.source, b.source, "view {k}: the same tiles read alike");
        let (hi, lo) = ((a.range.hi - b.range.hi).abs(), (a.range.lo - b.range.lo).abs());
        assert!(hi <= f64::from(HALF_STEP_DB), "view {k}: tops {hi} dB apart: {:?} {:?}", a.range, b.range);
        assert!(lo <= FLOOR_OFF_DB, "view {k}: floors {lo} dB apart: {:?} {:?}", a.range, b.range);
        let (level_off, shared_off, colour_off) = differ(&a, &b, &format!("view {k}"));
        assert!(level_off <= HALF_STEP_DB, "view {k}: a level {level_off} dB off");
        assert!(shared_off <= 1.0, "view {k}: a colour {shared_off} steps off over {:?}", a.range);
        // a step of a 60 dB range is 0.24 dB: the floors move the colours near them by a step more
        assert!(colour_off <= 2.0, "view {k}: a colour {colour_off} steps off over {:?} {:?}", a.range, b.range);
        let spread = spread_of(&t, &b, &format!("view {k}"));
        if t.source == b.source {
            assert_eq!(spread, 0, "view {k}: today's cells drawn alike");
        }
    }
}

/// A 20 s clip at 8 kHz: a steady tone of 1 kHz, a sweep from 200 Hz to 3.8 kHz every 4 s, and a crackle every half
/// second, a burst of noise that dies away in a few milliseconds.
fn crackling() -> Vec<i16> {
    let (rate_hz, seconds) = SHORT;
    let rate = f64::from(rate_hz);
    let mut noise: u32 = 0x1234_5678;
    (0..rate_hz * seconds)
        .map(|k| {
            let t = f64::from(k) / rate;
            let tone = 2_000.0 * libm::sin(std::f64::consts::TAU * 1_000.0 * t);
            let sweep_t = t % 4.0;
            let sweep = 5_000.0 * libm::sin(std::f64::consts::TAU * (200.0 * sweep_t + 450.0 * sweep_t * sweep_t));
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let since = f64::from(k % (rate_hz / 2)) / rate;
            let crackle = 20_000.0 * libm::exp(-since / 0.002) * (f64::from(noise >> 16) / 32_768.0 - 1.0);
            (tone + sweep + crackle).clamp(-32_768.0, 32_767.0) as i16
        })
        .collect()
}

#[test]
fn a_short_spectrogram_takes_its_range_from_its_levels() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let levels = Settings::stft(4096, 3072);
    let power = Settings { precision: Precision::Power, ..levels };
    let (rate, secs) = SHORT;
    let clip = crackling();
    let views = [
        (axis(&clock, 0.0, f64::from(secs), 200.0), 128.0),
        (axis(&clock, 5.0, 1.0, 400.0), 512.0),
    ];
    let in_range = |reader: &RunReader, grid: TrackId, what: &str| {
        for (k, (axis, across)) in views.iter().enumerate() {
            let lane = layout(reader, grid, &clock, (axis, *across));
            let what = format!("{what} at {rate} Hz, {secs} s, view {k}: {:?}", lane.range);
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for column in 0..lane.columns {
                for row in 0..lane.rows {
                    let l = f64::from(lane.level(column, row));
                    if !l.is_nan() {
                        (lo, hi) = (lo.min(l), hi.max(l));
                    }
                }
            }
            assert!(lo < hi, "{what}: drawn");
            assert!((lane.range.hi - hi).abs() <= 1.0, "{what}: the top {hi} dB");
            // a pixel draws the loudest of its cells: the grid's lowest level lies under all drawn
            assert!(lane.range.lo <= lo, "{what}: a level left out at {lo} dB");
            assert!(lane.range.lo > hi - LOWEST_BELOW_TOP_DB, "{what}: the value of no power");
            let ninety = layout_showing(reader, (grid, LevelsShown::Span(LevelSpan::new(90))), &clock, (axis, *across)).range;
            assert!(ninety.lo >= lo - 1.0, "{what}: 90 dB at most, {ninety:?}: below the lowest level {lo} dB");
        }
    };
    for (name, settings) in [("power", power), ("levels", levels)] {
        let path = root.path().join(format!("{name}.wwt"));
        let live = |reader: RunReader, grid| in_range(&reader, grid, &format!("{name}, live"));
        let (reader, grid) = spectrogram(&path, &clock, settings, (rate, &clip), live);
        in_range(&reader, grid, &format!("{name}, closed"));
    }
}

/// The cells where today's lane `t` lies over the compact form's `b` by more than half a step; asserts it lies under
/// it in none. A row holds the highest cell touching it, and an overview cell of today's form touches the next row too.
fn spread_of(t: &HeatmapLane, b: &HeatmapLane, what: &str) -> usize {
    let mut spread = 0;
    for column in 0..t.columns {
        for row in 0..t.rows {
            let (lt, lb) = (t.level(column, row), b.level(column, row));
            assert_eq!(lt.is_nan(), lb.is_nan(), "{what}: column {column} row {row}: {lt} {lb}");
            assert!(lt.is_nan() || lt >= lb - HALF_STEP_DB, "{what}: column {column} row {row}: {lt} below {lb}");
            spread += usize::from(lt > lb + HALF_STEP_DB);
        }
    }
    spread
}

/// Two files on one track: their spectrograms' grids share a track identity, and the lane laid out from the first then
/// from the second draws the second's cells alone, as a lane laid out from it first does.
#[test]
fn a_lane_laid_out_from_another_run_of_its_track_draws_that_run_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("two.wwt");
    let clock = ns_clock().expect("a clock");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let first = sound((RATE_HZ, SECONDS));
    let second: Vec<i16> = crackling().iter().copied().cycle().take(first.len() * 3 / 2).collect();
    let grids = [("first", first), ("second", second)].map(|(name, samples)| {
        let (input, track) = sound_run(&project, (name, &clock), (RATE_HZ, &samples));
        let reader = RunReader::open(&path, input, ReadMode::Prefix).expect("input read");
        let chain = reader.chain_of(track);
        let settings = Settings::stft(FFT, FFT / 2);
        let mut p = Producer::begin(
            &project,
            input,
            chain,
            track,
            settings,
            RunOptions::deterministic(),
            Threads::new(2).expect("threads"),
        )
        .expect("producer");
        p.catch_up(chain).expect("caught up");
        let (run, grid) = (p.run().id(), eventfull_store::describe::track_def_id(p.def()));
        p.finish().expect("closed");
        (run, grid)
    });
    project.close().expect("project closed");
    let [(run_a, grid), (run_b, grid_b)] = grids;
    assert_eq!(grid, grid_b, "a spectrogram's track takes its input's identity");
    let a = RunReader::open(&path, run_a, ReadMode::Prefix).expect("the first");
    let b = RunReader::open(&path, run_b, ReadMode::Prefix).expect("the second");
    let ax = axis(&clock, -1.0, f64::from(SECONDS) * 2.0, 500.0);
    let input = HeatmapLaneInput {
        axis: &ax,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: 128.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(a.chain_of(grid), grid, &input, &mut lane).expect("the first's lane");
    heatmap::layout_into(b.chain_of(grid), grid, &input, &mut lane).expect("the second's lane");
    let fresh = layout(&b, grid, &clock, (&ax, 128.0));
    let off = (0..lane.columns)
        .flat_map(|c| (0..lane.rows).map(move |r| (c, r)))
        .filter(|&(c, r)| lane.level(c, r).to_bits() != fresh.level(c, r).to_bits())
        .count();
    assert_eq!(off, 0, "cells unlike the second's own lane, of {}", lane.columns * lane.rows);
}

/// The largest FFT's spectrogram, 2^22 + 1 bins a frame, draws as a lane of rows pooled from them: a tone at 5/48 of
/// the rate is the brightest row of every column, 5/24 up the lane.
#[test]
fn an_fft_of_the_most_points_draws_its_tone_in_the_pooled_row() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let fft = eventfull_spectrogram::FFT_MAX;
    let rate = f64::from(RATE_HZ);
    let tone: Vec<i16> = (0..fft * 5 / 2)
        .map(|i| (8000.0 * libm::sin(2.0 * std::f64::consts::PI * 5_000.0 * f64::from(i) / rate)) as i16)
        .collect();
    let settings = Settings::stft(fft, fft / 2);
    let (reader, grid) = spectrogram(&root.path().join("most.wwt"), &clock, settings, (RATE_HZ, &tone), |_, _| ());
    let seconds = f64::from(fft) * 5.0 / 2.0 / rate;
    let rows = 96.0;
    let lane = layout(&reader, grid, &clock, (&axis(&clock, 0.0, seconds, 200.0), rows));
    assert_eq!(lane.rows, 96, "a row a point across");
    let want = (5.0 / 24.0 * rows) as usize;
    let mut drawn = 0;
    for column in 0..lane.columns {
        let levels = (0..lane.rows).map(|row| (row, lane.level(column, row))).filter(|(_, l)| !l.is_nan());
        let Some((top, _)) = levels.max_by(|a, b| a.1.total_cmp(&b.1)) else {
            continue;
        };
        assert!(top.abs_diff(want) <= 1, "column {column}: the tone in row {top}, not {want}");
        drawn += 1;
    }
    assert!(drawn > lane.columns / 2, "{drawn} of {} columns drawn", lane.columns);
}

/// A sound shorter than one frame: its spectrogram's grid track holds no time step, and the producer's note says why
/// over the sound's samples, where the lane lays it out.
#[test]
fn a_sound_shorter_than_one_frame_notes_why_its_lane_is_empty() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let short = sound((RATE_HZ, 1));
    let short = short.get(..1000).expect("a second of sound");
    let settings = Settings::stft(4096, 3072);
    let (reader, grid) = spectrogram(&root.path().join("short.wwt"), &clock, settings, (RATE_HZ, short), |_, _| ());
    let note = reader.chain_of(grid).described().track_notes.get(&grid).cloned().expect("a note on the grid");
    assert_eq!(note.text, "shorter than one frame: 1000 of 4096 samples");
    let after_ns = 1000 * 1_000_000_000 / i64::from(RATE_HZ);
    assert_eq!((note.span.start(), note.span.end()), (Tick(0), Tick(after_ns)), "over the samples read");
    // 50 ms over 500 points: the sound's 20.8 ms are its first 208 points
    let lane = layout(&reader, grid, &clock, (&axis(&clock, 0.0, 0.05, 500.0), 64.0));
    assert!(lane.levels.iter().all(|l| l.is_nan()), "no time step to draw");
    let drawn = lane.note.as_ref().expect("the note laid out");
    assert_eq!(drawn.text, note.text);
    let want = after_ns as f64 / 1e9 / 0.05 * 500.0;
    assert!(
        drawn.along.0.abs() < 0.5 && (drawn.along.1 - want).abs() < 0.5,
        "{:?}, not (0, {want})",
        drawn.along
    );
}

/// A lane read a small budget of blocks a layout, each layout from a new index of the same closed grid, as a reader
/// refreshed by another run's writes gives one, reads on to the whole grid: its last unit, past the steps whole when
/// read, is not read again from the bottom at each new index while the index adds nothing to it.
#[test]
fn a_lane_read_a_budget_at_a_time_from_new_indexes_of_the_same_grid_reads_on() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("indexes.wwt");
    let clock = ns_clock().expect("a clock");
    let samples = sound((RATE_HZ, SECONDS));
    let (reader, grid) = spectrogram(&path, &clock, Settings::stft(FFT, FFT / 2), (RATE_HZ, &samples), |_, _| {});
    let ax = axis(&clock, -1.0, f64::from(SECONDS) + 2.0, 500.0);
    let whole = layout(&reader, grid, &clock, (&ax, 128.0));
    let input = HeatmapLaneInput {
        axis: &ax,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: 128.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: 4 },
        floor: HeatmapFloor::default(),
    };
    let run = reader.chain_of(grid).described().id.expect("a run's chain");
    let mut lane = HeatmapLane::default();
    let mut layouts = 0;
    while layouts < 1000 {
        let fresh = RunReader::open(&path, run, ReadMode::Prefix).expect("the spectrogram again");
        heatmap::layout_into(fresh.chain_of(grid), grid, &input, &mut lane).expect("a lane");
        layouts += 1;
        if !lane.pending {
            break;
        }
    }
    assert!(!lane.pending, "read whole within {layouts} layouts");
    let off = (0..lane.columns)
        .flat_map(|c| (0..lane.rows).map(move |r| (c, r)))
        .filter(|&(c, r)| lane.level(c, r).to_bits() != whole.level(c, r).to_bits())
        .count();
    assert_eq!(off, 0, "cells unlike the lane read whole, of {}", lane.columns * lane.rows);
}

/// Bins of [power_def]'s grid.
const BINS: u32 = 64;

/// A grid of powers on clock `clock`, [BINS] bins a step, a step every `period_ns`.
fn power_def(clock: u32, period_ns: u64) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x6e1d),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::F32), unit: None },
        label: "levels".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::int(period_ns).expect("a period"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![ww_tape::FixedAxisOwned {
                name: "frequency".into(),
                extent: UNib32(BINS),
                tile_extent: UNib32(16),
                unit: None,
                scale: Magnitude::ONE,
                coords: ww_tape::AxisCoordsOwned::Regular { origin: 0, step: 100 },
                downsample: true,
            }],
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A lane laid out from a reader of a growing grid at each step folds its levels' range on from the chunks folded
/// before: the range is that of a new lane over the same steps, and a layout reads the chunks the grid grew by.
#[test]
fn a_growing_grids_range_folds_only_the_chunks_it_grew_by() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("growing.wwt");
    let clock = ns_clock().expect("a clock");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let mut w = RunWriter::begin_in(&project, &record("grid"), RunOptions::deterministic()).expect("run");
    let c = w.add_clock(&clock).expect("clock");
    let def = power_def(c, 1_000_000);
    let grid = eventfull_store::describe::track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let ax = axis(&clock, 0.0, 2.0, 500.0);
    let input = HeatmapLaneInput {
        axis: &ax,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: 64.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        // the levels held alone: a top above them comes down slowly (TL-369)
        floor: HeatmapFloor { least: None, ..HeatmapFloor::default() },
    };
    let mut lane = HeatmapLane::default();
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    for batch in 0..24 {
        let steps: Vec<f32> = (0..64 * BINS)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 40) as f32 / 1e6
            })
            .collect();
        g.push(&steps).expect("steps");
        g.seal().expect("sealed");
        let reader = RunReader::open(&path, w.id(), ReadMode::Prefix).expect("the growing grid");
        heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut lane).expect("a lane");
        let mut fresh = HeatmapLane::default();
        heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut fresh).expect("a lane");
        assert_eq!(lane.range, fresh.range, "batch {batch}: the range a new lane takes");
        if batch > 0 {
            assert!(
                lane.range_blocks <= 16,
                "batch {batch}: {} chunks folded, of {}",
                lane.range_blocks,
                fresh.range_blocks
            );
        }
    }
    drop(g);
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("project closed");
}

/// The range of a growing grid is of its values, not of how its writer cut them into chunks (TL-371): a short loud
/// burst in noise leaves the floor at the noise, sealed at once or a few steps at a time, followed or laid out anew.
#[test]
fn a_growing_grids_range_does_not_depend_on_its_chunks() {
    const STEPS: usize = 100;
    /// 20 s: a range followed moves all the way each seal, however slowly it may (TL-369)
    const PERIOD_NS: u64 = 20_000_000_000;
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let ax = axis(&clock, 0.0, 2_000.0, 500.0);
    let mut x: u32 = 0x1357_9bdf;
    let bins = BINS as usize;
    // noise at -100 dB, 60 dB louder for 4 steps, silent for 5
    let values: Vec<f32> = (0..STEPS * bins)
        .map(|k| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let power = match k / bins {
                40..44 => 1e-4,
                70..75 => 0.0,
                _ => 1e-10,
            };
            (power * -libm::log((f64::from(x >> 8) + 1.0) / 16_777_217.0)) as f32
        })
        .collect();
    let range_of = |sealed_steps: usize, levels: LevelsShown| {
        let path = root.path().join(format!("{levels:?} by {sealed_steps}.wwt"));
        let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
        let mut w = RunWriter::begin_in(&project, &record("grid"), RunOptions::deterministic()).expect("run");
        let c = w.add_clock(&clock).expect("clock");
        let def = power_def(c, PERIOD_NS);
        let grid = eventfull_store::describe::track_def_id(&def);
        let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
        let input = HeatmapLaneInput {
            axis: &ax,
            clock: &clock,
            map: None,
            orientation: Orientation::Horizontal,
            direction: AxisDirection::Rising,
            across_px: 64.0,
            pixels_per_point: 1.0,
            budget: HeatmapBudget { blocks: usize::MAX },
            floor: HeatmapFloor { levels, ..HeatmapFloor::default() },
        };
        let mut followed = HeatmapLane::default();
        for batch in values.chunks(sealed_steps * bins) {
            g.push(batch).expect("steps");
            g.seal().expect("sealed");
            let reader = RunReader::open(&path, w.id(), ReadMode::Prefix).expect("the growing grid");
            heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut followed).expect("a lane");
            let mut fresh = HeatmapLane::default();
            heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut fresh).expect("a lane");
            assert_eq!(followed.range, fresh.range, "sealed by {sealed_steps}: the range a new lane takes");
        }
        drop(g);
        w.close(CloseAs::Closed).expect("closed");
        project.close().expect("project closed");
        followed.range
    };
    let quietest = range_of(STEPS, LevelsShown::Quietest);
    assert!((quietest.lo - -100.0).abs() < 3.0, "the floor at the noise: {quietest:?}");
    let all = range_of(STEPS, LevelsShown::All);
    for sealed_steps in [1, 7, 32] {
        assert_eq!(range_of(sealed_steps, LevelsShown::Quietest), quietest, "sealed by {sealed_steps} steps");
        assert_eq!(range_of(sealed_steps, LevelsShown::All), all, "all levels, sealed by {sealed_steps} steps");
    }
}

/// White noise at about `peak` of 32768, repeatable, silent, all zeros, wherever `silent` says so of a time in seconds.
fn noise((rate_hz, seconds): (u32, u32), peak: f64, silent: impl Fn(f64) -> bool) -> Vec<i16> {
    let mut x: u32 = 0x2545_f491;
    (0..rate_hz * seconds)
        .map(|k| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = peak * (f64::from(x >> 16) / 32_768.0 - 1.0);
            if silent(f64::from(k) / f64::from(rate_hz)) { 0 } else { v as i16 }
        })
        .collect()
}

/// Digital silence is no level (TL-367): noise cut by stretches of zeros gives the floor the noise gives alone, of a
/// grid read by its chunks and by its summary nodes, and of one whose every node holds some silence.
#[test]
fn silence_between_noise_leaves_the_floor_at_the_noise() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let ax = axis(&clock, 0.0, f64::from(SHORT.1), 200.0);
    let floor_of = |precision, name: &str, samples: &[i16]| {
        let quietest = |reader: &RunReader, grid| layout_showing(reader, (grid, LevelsShown::Quietest), &clock, (&ax, 128.0)).range.lo;
        let mut live = f64::NAN;
        let path = root.path().join(format!("{name}, {precision:?}.wwt"));
        let settings = Settings { precision, ..Settings::stft(FFT, FFT / 2) };
        let (reader, grid) = spectrogram(&path, &clock, settings, (SHORT.0, samples), |r, grid| live = quietest(&r, grid));
        [live, quietest(&reader, grid)]
    };
    /// Whether a sample at a time in seconds is silent
    type SilentAt = fn(f64) -> bool;
    let cuts: [(&str, SilentAt); 3] = [
        ("a silent start", |t| t < 8.0),
        ("a silent half of each second", |t| t % 1.0 < 0.5),
        ("silence but for a second in five", |t| t % 5.0 > 1.0),
    ];
    for precision in [Settings::stft(FFT, FFT / 2).precision, Precision::Power] {
        let alone = floor_of(precision, "alone", &noise(SHORT, 3_000.0, |_| false));
        for (what, silent) in cuts {
            let cut = floor_of(precision, what, &noise(SHORT, 3_000.0, silent));
            for ((form, a), c) in ["live", "closed"].into_iter().zip(alone).zip(cut) {
                assert!((a - c).abs() < 3.0, "{what}, {precision:?}, {form}: the floor at {c} dB, of the noise alone {a} dB");
            }
        }
    }
}

/// Noise alone, its levels a dozen decibels apart, stays dark (TL-368): its colours span 60 dB from its floor up. A
/// host's least span of its own holds; without one they span the noise.
#[test]
fn noise_alone_stays_dark() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = ns_clock().expect("a clock");
    let ax = axis(&clock, 0.0, f64::from(SHORT.1), 200.0);
    let samples = noise(SHORT, 3.0, |_| false);
    let settings = Settings::stft(FFT, FFT / 2);
    let (reader, grid) = spectrogram(&root.path().join("noise.wwt"), &clock, settings, (SHORT.0, &samples), |_, _| ());
    let wide = LevelsShown::Span(LevelSpan::new(120));
    let of = |least| {
        layout_with(
            &reader,
            (grid, HeatmapFloor { levels: wide, least, ..HeatmapFloor::default() }),
            &clock,
            (&ax, 128.0),
        )
    };
    let bright = |lane: &HeatmapLane| {
        let drawn: Vec<f64> = lane.levels.iter().filter(|l| !l.is_nan()).map(|l| lane.range.along(f64::from(*l))).collect();
        drawn.iter().sum::<f64>() / drawn.len() as f64
    };
    let default = layout_showing(&reader, (grid, wide), &clock, (&ax, 128.0));
    assert!((default.range.hi - default.range.lo - 60.0).abs() < 1e-9, "60 dB: {:?}", default.range);
    assert!(bright(&default) < 0.25, "dark: {}", bright(&default));
    let ninety = of(Some(LevelSpan::new(90)));
    assert!((ninety.range.hi - ninety.range.lo - 90.0).abs() < 1e-9, "the host's: {:?}", ninety.range);
    let bare = of(None);
    assert_eq!(bare.range.lo, default.range.lo, "the floor stays");
    assert!(bare.range.hi - bare.range.lo < 30.0 && bright(&bare) > 0.4, "the noise's own: {:?}", bare.range);
}

/// While a grid grows its colours move slowly (TL-369): its top rises at once for a louder sound, its floor by 5 % of
/// the range a second of data at most, up or down. Its writer done, the range is that of a lane new to it.
#[test]
fn a_growing_grids_colours_do_not_jump() {
    /// Steps a layout, 10 ms each.
    const STEPS: u32 = 50;
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("live.wwt");
    let clock = ns_clock().expect("a clock");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let mut w = RunWriter::begin_in(&project, &record("grid"), RunOptions::deterministic()).expect("run");
    let c = w.add_clock(&clock).expect("clock");
    let def = power_def(c, 10_000_000);
    let grid = eventfull_store::describe::track_def_id(&def);
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let ax = axis(&clock, 0.0, 60.0, 500.0);
    let floor = HeatmapFloor {
        levels: LevelsShown::Span(LevelSpan::new(120)),
        ..HeatmapFloor::default()
    };
    let input = HeatmapLaneInput {
        axis: &ax,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        direction: AxisDirection::Rising,
        across_px: 64.0,
        pixels_per_point: 1.0,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor,
    };
    let fresh = |reader: &RunReader| {
        let mut lane = HeatmapLane::default();
        heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut lane).expect("a lane");
        lane.range
    };
    let mut lane = HeatmapLane::default();
    let mut x: u32 = 0x1357_9bdf;
    let mut ranges = Vec::new();
    // noise at -100 dB, a tone at -20 dB from 20 s, the noise 40 dB lower from 30 s, 30 dB higher from 45 s
    for batch in 0..120 {
        let at_s = f64::from(batch) / 2.0;
        let noise_db = if at_s < 30.0 {
            -100.0
        } else if at_s < 45.0 {
            -140.0
        } else {
            -70.0
        };
        let steps: Vec<f32> = (0..STEPS * BINS)
            .map(|k| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = libm::pow(10.0, noise_db / 10.0) * -libm::log((f64::from(x >> 8) + 1.0) / 16_777_217.0);
                let tone = if at_s >= 20.0 && k % BINS == 20 { 0.01 } else { 0.0 };
                (noise + tone) as f32
            })
            .collect();
        g.push(&steps).expect("steps");
        g.seal().expect("sealed");
        let reader = RunReader::open(&path, w.id(), ReadMode::Prefix).expect("the growing grid");
        heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut lane).expect("a lane");
        // a new lane's, where the noise falls
        let new = (30.0..34.0).contains(&at_s).then(|| fresh(&reader));
        ranges.push((at_s, lane.range, new));
    }
    let jumped = ranges.iter().zip(ranges.iter().skip(1)).find(|((_, a, _), (_, b, _))| {
        let most = 0.05 * 0.5 * (a.hi - a.lo) + 1e-9;
        (b.lo - a.lo).abs() > most || a.hi - b.hi > most
    });
    assert_eq!(jumped, None, "the colours jumped");
    let tone = ranges.iter().find(|r| r.0 >= 20.0).expect("the tone");
    assert!((tone.1.hi - -20.0).abs() < 1.0, "the top at once: {tone:?}");
    let leap = ranges
        .iter()
        .zip(ranges.iter().skip(1))
        .filter_map(|(a, b)| Some((b.2?.lo - a.2?.lo).abs()))
        .fold(0.0, f64::max);
    assert!(leap > 20.0, "a new lane's floor leaps, {leap} dB: else this shows nothing");
    drop(g);
    w.close(CloseAs::Closed).expect("closed");
    let reader = RunReader::open(&path, w.id(), ReadMode::Prefix).expect("the grid");
    heatmap::layout_into(reader.chain_of(grid), grid, &input, &mut lane).expect("a lane");
    assert_eq!(lane.range, fresh(&reader), "settled once its writer is done");
    project.close().expect("project closed");
}
