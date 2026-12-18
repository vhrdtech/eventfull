//! A spectrogram's compact form against its f32 power (AX-26): the same sound's heat map, zoomed in, between and
//! zoomed out, differs in no cell by more than half a level step: over the same range, in no colour by more than a
//! step. Its own range differs by less than a colour step at its top and two at its floor. Against today's f32 form with space overviews it differs only
//! where an overview's cell spread a peak into the next row.

use std::path::Path;

use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_samples::ns_clock;
use eventfull_spectrogram::{Precision, Producer, Settings};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, Tick};
use eventfull_view::heatmap::{self, HeatmapBudget, HeatmapFloor, HeatmapLane, HeatmapLaneInput, LevelScale};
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
/// The spectrogram's FFT: 257 bins, a step of 256 samples.
const FFT: u32 = 512;
/// The 0.1 dB steps' worst rounding, with an f32 level's own error.
const HALF_STEP_DB: f32 = 0.05 + 1e-3;
/// How far the two forms' floors may lie apart, dB: a tile's mean level lies [eventfull_view::heatmap] 2.5 dB below its
/// mean power's level on average only, and the 5th percentile of a node's mean of 32 cells spreads 0.36 dB more as
/// levels than as powers; nodes of more cells, on a longer sound, bring both closer.
const FLOOR_OFF_DB: f64 = 0.4;

fn record(name: &str) -> RunRecordOwned {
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

/// White noise at about -50 dB of full scale, a tone at 5 kHz and a chirp from 1 to 20 kHz fading in and out.
fn sound() -> Vec<i16> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let n = SECONDS * RATE_HZ;
    let rate = f64::from(RATE_HZ);
    (0..n)
        .map(|i| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let t = f64::from(i) / rate;
            let [hi, lo, ..] = x.to_be_bytes();
            let noise = f64::from(i16::from_be_bytes([hi, lo])) / 32768.0 * 0.005;
            let tone = 0.1 * libm::sin(2.0 * std::f64::consts::PI * 5_000.0 * t);
            // a chirp's phase: 1 kHz rising 19 kHz over the sound
            let phase = 2.0 * std::f64::consts::PI * (1_000.0 * t + 19_000.0 / (2.0 * f64::from(SECONDS)) * t * t);
            let fade = libm::sin(std::f64::consts::PI * t / f64::from(SECONDS));
            let v = noise + tone + 0.3 * fade * libm::sin(phase);
            (v * 32767.0) as i16
        })
        .collect()
}

/// The spectrogram of [sound] with `settings` in a new project file at `path`: the reader of its run and its track.
fn spectrogram(path: &Path, clock: &Clock, settings: Settings) -> (RunReader, TrackId) {
    let project = ProjectFile::create(path, ProjectOptions::deterministic()).expect("project");
    let mut w = RunWriter::begin_in(&project, &record("mic"), RunOptions::deterministic()).expect("input run");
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
            period: Ratio64::new(1_000_000_000, u64::from(RATE_HZ)).expect("a rate"),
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
    s.push_samples(&sound()).expect("the sound");
    let (input, track) = (w.id(), eventfull_store::describe::track_def_id(&def));
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(path, input, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(track);
    let mut p = Producer::begin(&project, input, chain, track, settings, RunOptions::deterministic(), 2).expect("producer");
    p.catch_up(chain).expect("caught up");
    let (run, grid) = (p.run().id(), eventfull_store::describe::track_def_id(p.def()));
    p.finish().expect("closed");
    project.close().expect("project closed");
    (RunReader::open(path, run, ReadMode::Prefix).expect("the spectrogram"), grid)
}

/// The lane of grid `track` of `reader` over `axis`, `across` points thick, read whole.
fn layout(reader: &RunReader, track: TrackId, clock: &Clock, (axis, across): (&TimeAxis, f64)) -> HeatmapLane {
    let input = HeatmapLaneInput {
        axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: across,
        budget: HeatmapBudget { blocks: usize::MAX },
        floor: HeatmapFloor::default(),
    };
    let mut lane = HeatmapLane::default();
    heatmap::layout_into(reader.chain_of(track), track, &input, &mut lane).expect("a lane");
    assert!(!lane.pending, "read whole in one layout");
    lane
}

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
    let today = spectrogram(&root.path().join("today.wwt"), &clock, today);
    let power = spectrogram(&root.path().join("power.wwt"), &clock, power);
    let levels = spectrogram(&root.path().join("levels.wwt"), &clock, compact);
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
