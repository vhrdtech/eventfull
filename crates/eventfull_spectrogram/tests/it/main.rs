//! The spectrogram of a complex i16 series with a gap, written by the producer and read back from the project file:
//! every cell, every summary level over time and every overview over frequency against a naive DFT in f64.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod engine;
mod identity;
mod levels;
mod span;

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_spectrogram::{AXIS, EngineKind, Precision, Producer, Settings, Threads};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{
    AxisCoordsOwned, ColumnKind, Element, ElementDesc, GridDef, SampleShape, TapeReader, TileLayout, TrackDefOwned, TrackKindOwned,
};
use ww_tape_summary::Value;
use ww_version::{FullVersionOwned, VersionOwned};

/// A complex sample a microsecond on a 1 ns clock: 1 MS/s.
const PERIOD: u64 = 1_000;
const START: i64 = 3_000;
const FIRST: usize = 20_000;
const SECOND: usize = 13_000;
/// The second stretch starts here, past a gap.
const RESTART: i64 = 1_000_000_000;

/// A pool of `n` threads of the engine's own.
fn threads(n: usize) -> Threads {
    Threads::new(n).expect("the engine's threads")
}

fn clock() -> Clock {
    Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock")
}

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

fn iq_def(clock: u32) -> TrackDefOwned {
    let element = ElementDesc::of(Element::ComplexI16);
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x1a),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: "rx".into() }],
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        label: "iq".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::int(PERIOD).expect("positive"),
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// `n` complex i16 samples from sample `at` on: a tone at +100 kHz, a chirp across the band and a little noise.
fn signal(at: usize, n: usize) -> Vec<i16> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ at as u64;
    (at..at + n)
        .flat_map(|i| {
            let t = i as f64 * 1e-6;
            let tone = 2.0 * core::f64::consts::PI * 100e3 * t;
            // -400 kHz to +400 kHz over 40 ms
            let chirp = 2.0 * core::f64::consts::PI * (-400e3 * t + 0.5 * 20e6 * t * t);
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let noise = ((x % 401) as f64 - 200.0, ((x >> 20) % 401) as f64 - 200.0);
            let re = 16_000.0 * libm::cos(tone) + 8_000.0 * libm::cos(chirp) + noise.0;
            let im = 16_000.0 * libm::sin(tone) + 8_000.0 * libm::sin(chirp) + noise.1;
            [re as i16, im as i16]
        })
        .collect()
}

/// The input run: the two stretches, sealed after `part` of the first when `live` holds the writer open.
struct Input {
    id: RunId,
    track: TrackId,
    values: [Vec<i16>; 2],
}

fn write_input(project: &ProjectFile) -> (RunWriter, eventfull_store::SeriesWriter, Input) {
    let mut w = RunWriter::begin_in(project, &record("rx"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = iq_def(c);
    let s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = Input {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        values: [signal(0, FIRST), signal(FIRST, SECOND)],
    };
    (w, s, input)
}

/// The naive spectrum of one step: frames `starts` of `n` complex samples of `x` (I, Q interleaved), Hann windowed,
/// their powers averaged, bin j at j - n/2 cycles; f64 throughout, a DFT by its definition.
fn naive_step(x: &[i16], starts: impl Iterator<Item = usize>, n: usize) -> Vec<f64> {
    let w: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * libm::cos(2.0 * core::f64::consts::PI * i as f64 / n as f64)).collect();
    let norm = 1.0 / (n as f64 * w.iter().map(|w| w * w).sum::<f64>());
    let mut acc = vec![0.0; n];
    let mut frames = 0.0;
    for s in starts {
        frames += 1.0;
        for (j, a) in acc.iter_mut().enumerate() {
            let k = j as f64 - (n / 2) as f64;
            let (mut re, mut im) = (0.0, 0.0);
            for (i, wi) in w.iter().enumerate() {
                let (xr, xi) = (f64::from(x[2 * (s + i)]) / 32_768.0, f64::from(x[2 * (s + i) + 1]) / 32_768.0);
                let a = -2.0 * core::f64::consts::PI * k * i as f64 / n as f64;
                let (c, sn) = (libm::cos(a), libm::sin(a));
                re += wi * (xr * c - xi * sn);
                im += wi * (xr * sn + xi * c);
            }
            *a += (re * re + im * im) * norm;
        }
    }
    acc.iter().map(|a| a / frames).collect()
}

/// Every time step's naive spectrum, the first stretch's steps then the second's.
fn naive(input: &Input, s: &Settings) -> Vec<Vec<f64>> {
    let mut out = Vec::new();
    for x in &input.values {
        let len = (x.len() / 2) as u64;
        let steps = if len < s.span() {
            0
        } else {
            (len - s.span()) / u64::from(s.step) + 1
        };
        for t in 0..steps as usize {
            let first = t * s.step as usize;
            let starts = (0..s.frames() as usize).map(|f| first + f * s.hop() as usize);
            out.push(naive_step(x, starts, s.fft as usize));
        }
    }
    out
}

/// The output track's layout and id.
fn layout(def: &TrackDefOwned) -> (TileLayout, ww_tape::TrackId) {
    let TrackKindOwned::Series(series) = &def.kind else {
        unreachable!("a grid")
    };
    let bytes = series.to_ww_bytes_owned().expect("encodes");
    let layout = GridDef::from_ww_bytes(&bytes).expect("decodes").tile_layout().expect("a layout");
    (layout, ww_tape::TrackId::new(eventfull_store::describe::track_def_id(def).0))
}

fn close_enough(got: f64, want: f64, peak: f64, what: &str) {
    assert!((got - want).abs() <= 1e-5 * peak + 1e-4 * want.abs(), "{what}: {got} against {want}, peak {peak}");
}

/// Cells of the base level of an f32 grid, by step and bin, with the first tick of each chunk's first step.
fn read_cells(path: &Path, def: &TrackDefOwned, bins: u32) -> (BTreeMap<(u64, u32), f32>, BTreeMap<u64, i64>) {
    read_cells_of(path, def, bins, Element::F32)
}

/// Cells of the base level of a grid of `element` values `T`, by step and bin, with the first tick of each chunk's
/// first step.
fn read_cells_of<T: ww_tape::Sample + Clone>(
    path: &Path,
    def: &TrackDefOwned,
    bins: u32,
    element: Element,
) -> (BTreeMap<(u64, u32), T>, BTreeMap<u64, i64>) {
    let (layout, id) = layout(def);
    let file = ww_tape_fs::FileSource::open(path).expect("the project file");
    let r = TapeReader::open(&file).expect("a tape");
    let whole = layout.tile_box(std::slice::from_ref(&(0..bins))).expect("the grid");
    let shape = SampleShape::scalar(ElementDesc::of(element));
    let (mut cells, mut ticks, mut buf) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
    for i in 0..r.pieces().len() {
        for t in r.grid_tiles(i, id, i64::MIN..i64::MAX, &whole).expect("tiles") {
            let b = r.read_block(i, &t.entry, &mut buf).expect("block");
            let c = b.chunk().expect("chunk");
            let head = c.head();
            ticks.insert(head.first_item.get(), head.first_tick);
            let range = layout.cell_range(0, t.tile.as_slice()[0]).expect("a tile");
            let n = range.len() * head.count as usize;
            let mut out = vec![T::default(); n];
            let col = c.find(ColumnKind::Samples, 0).expect("samples");
            ww_tape::samples::Samples::of(&col, shape, n).expect("column").decode(0, &mut out).expect("decode");
            for (k, step) in out.chunks(range.len()).enumerate() {
                for (bin, v) in range.clone().zip(step) {
                    cells.insert((head.first_item.get() + k as u64, bin), *v);
                }
            }
        }
    }
    (cells, ticks)
}

/// The time summaries of every level over the bins `band` against the naive steps: mean and max-hold.
fn check_summaries(path: &Path, def: &TrackDefOwned, naive: &[Vec<f64>], band: Range<u32>) -> usize {
    let (layout, id) = layout(def);
    let file = ww_tape_fs::FileSource::open(path).expect("the project file");
    let r = TapeReader::open(&file).expect("a tape");
    let tiles = layout.tile_box(std::slice::from_ref(&band)).expect("a band");
    let peak = naive.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
    let mut checked = 0;
    for level in 0..8 {
        let mut nodes = Vec::new();
        for i in 0..r.pieces().len() {
            nodes.extend(ww_tape_summary::region_timeline(&r, i, id, i64::MIN..i64::MAX, &tiles, level).expect("region"));
        }
        for node in &nodes {
            let steps = node.first_item.get() as usize..(node.first_item.get() + node.items) as usize;
            let cells: Vec<f64> = naive[steps.clone()]
                .iter()
                .flat_map(|s| s[band.start as usize..band.end as usize].iter().copied())
                .collect();
            assert_eq!(node.samples, cells.len() as u64, "level {level} steps {steps:?}: cells in the node");
            let stats = &node.stats.channels[0];
            let mean = stats.sum[0] / node.samples as f64;
            let want = cells.iter().sum::<f64>() / cells.len() as f64;
            close_enough(mean, want, peak, &format!("level {level} steps {steps:?} mean"));
            let Value::F64(max) = stats.max[0] else {
                panic!("an f32 grid's maximum is a float")
            };
            let want = cells.iter().fold(0.0f64, |a, b| a.max(*b));
            close_enough(max, want, peak, &format!("level {level} steps {steps:?} max-hold"));
            checked += 1;
        }
    }
    checked
}

/// The frequency overviews of every level against the naive steps: each cell the mean, min and max of its bins.
fn check_overviews(path: &Path, def: &TrackDefOwned, naive: &[Vec<f64>]) -> usize {
    let (layout, id) = layout(def);
    let file = ww_tape_fs::FileSource::open(path).expect("the project file");
    let r = TapeReader::open(&file).expect("a tape");
    let shape = SampleShape::scalar(ElementDesc::of(Element::F32));
    let peak = naive.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
    let (mut checked, mut buf) = (0, Vec::new());
    for level in 1..=layout.overview_levels() {
        let at = layout.overview(level).expect("a level");
        let whole: Vec<Range<u32>> = at.extents().iter().map(|(e, _)| 0..*e).collect();
        let b = at.tile_box(&whole).expect("its box");
        for i in 0..r.pieces().len() {
            for t in r.grid_tiles(i, id, i64::MIN..i64::MAX, &b).expect("overview chunks") {
                let block = r.read_block(i, &t.entry, &mut buf).expect("block");
                let chunk = block.chunk().expect("chunk");
                let head = chunk.head();
                let o = ww_tape::grid::Overview::of(&chunk, &layout, shape).expect("an overview");
                let mut cols = [vec![0f32; o.cells()], vec![0f32; o.cells()], vec![0f32; o.cells()]];
                for (col, s) in cols.iter_mut().zip([o.min(), o.max(), o.mean()]) {
                    s.decode(0, col).expect("decode");
                }
                let range = at.cell_range(0, t.tile.as_slice()[0]).expect("a tile");
                let mut k = 0;
                for step in head.first_item.get()..head.first_item.get() + u64::from(head.count) {
                    for cell in range.clone() {
                        let bins = (cell << level) as usize..((cell + 1) << level).min(naive[0].len() as u32) as usize;
                        let v = &naive[step as usize][bins];
                        let mean = v.iter().sum::<f64>() / v.len() as f64;
                        let what = format!("overview {level} step {step} cell {cell}");
                        close_enough(f64::from(cols[2][k]), mean, peak, &format!("{what} mean"));
                        close_enough(f64::from(cols[1][k]), v.iter().fold(0.0f64, |a, b| a.max(*b)), peak, &format!("{what} max"));
                        close_enough(f64::from(cols[0][k]), v.iter().fold(f64::MAX, |a, b| a.min(*b)), peak, &format!("{what} min"));
                        k += 1;
                        checked += 1;
                    }
                }
            }
        }
    }
    checked
}

/// `settings` as f32 power in tiles of 4 bins with space overviews: every value the engine computes, at every level.
fn full_f32(settings: Settings) -> Settings {
    Settings {
        precision: Precision::Power,
        overviews: true,
        tile_bins: 4,
        ..settings
    }
}

/// The spectrogram of two stretches by `engine`, every level checked against a naive DFT; its run.
fn two_stretches(engine: EngineKind) -> RunId {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let (mut w, mut s, input) = write_input(&project);
    s.push_samples(&input.values[0]).expect("first stretch");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    // Welch: 3 frames of 64 overlapping by 16 a step of 200 samples; tiles of 16 bins keep summary leaves of 16 steps,
    // several over the input's 165 steps
    let settings = Settings {
        engine,
        tile_bins: 16,
        ..full_f32(Settings::averaged(64, 200, 16))
    };
    assert_eq!((settings.frames(), settings.span()), (3, 160));
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let chain = reader.chain_of(input.track);
    let mut p =
        Producer::begin(&project, input.id, chain, input.track, settings, RunOptions::deterministic(), threads(3)).expect("producer");
    let axis = *p.axis();
    assert_eq!(
        (axis.bins, axis.origin, axis.step, axis.scale),
        (64, -500_000, 15_625, Magnitude::ONE),
        "1 MHz over 64 bins"
    );
    let def = p.def().clone();
    let progress = p.catch_up(chain).expect("caught up");
    let naive = naive(&input, &settings);
    assert_eq!((progress.lag(), progress.steps), (0, naive.len() as u64), "{progress:?}");
    let other = Producer::begin(
        &project,
        input.id,
        chain,
        input.track,
        Settings::stft(64, 48),
        RunOptions::deterministic(),
        threads(1),
    )
    .expect("a rerun with other settings");
    let run = p.run().id();
    assert_ne!(other.run().id(), run, "other settings are another run");
    other.finish().expect("closed empty");
    p.finish().expect("closed");
    project.close().expect("project closed");

    let TrackKindOwned::Series(g) = &def.kind else {
        unreachable!("a grid")
    };
    assert_eq!(g.axes[0].name, AXIS);
    assert_eq!(g.axes[0].coords, AxisCoordsOwned::Regular { origin: -500_000, step: 15_625 });
    let (cells, ticks) = read_cells(&path, &def, 64);
    let peak = naive.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
    assert_eq!(cells.len(), naive.len() * 64, "every cell once");
    for ((step, bin), v) in &cells {
        close_enough(f64::from(*v), naive[*step as usize][*bin as usize], peak, &format!("step {step} bin {bin}"));
    }
    // the tone at +100 kHz: bin 32 + 6.4
    let tone: f64 = naive[0][36..=41].iter().sum();
    assert!((tone - 0.238).abs() < 0.01, "a tone at 16000/32768 reads its square: {tone}");
    // a step's tick is its centre's: 80 samples in
    let first_two = (FIRST as u64 - settings.span()) / u64::from(settings.step) + 1;
    assert_eq!(ticks.get(&0), Some(&(START + 80 * PERIOD.cast_signed())));
    assert_eq!(ticks.get(&first_two), Some(&(RESTART + 80 * PERIOD.cast_signed())), "the second stretch's grid");
    assert!(check_summaries(&path, &def, &naive, 0..64) > 10, "summaries over the whole band");
    assert!(check_summaries(&path, &def, &naive, 32..64) > 10, "summaries over a band of two tiles");
    assert!(check_overviews(&path, &def, &naive) > 1000, "overviews over frequency");
    run
}

#[test]
fn a_spectrogram_of_two_stretches_matches_a_naive_dft_at_every_level() {
    two_stretches(EngineKind::Exact);
}

#[test]
fn the_rustfft_engine_matches_it_too_as_another_run() {
    assert_ne!(
        two_stretches(EngineKind::RustFft),
        two_stretches(EngineKind::Exact),
        "another engine is another run"
    );
}

#[test]
fn a_live_input_is_followed_to_the_same_result() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let (mut w, mut s, input) = write_input(&project);
    let settings = full_f32(Settings::stft(64, 32));
    let half = FIRST / 2;
    s.push_samples(&input.values[0][..2 * half]).expect("half the first stretch");
    s.seal().expect("sealed");
    project.flush().expect("placed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read");
    let mut p = Producer::begin(
        &project,
        input.id,
        reader.chain_of(input.track),
        input.track,
        settings,
        RunOptions::deterministic(),
        threads(2),
    )
    .expect("producer");
    let early = p.catch_up(reader.chain_of(input.track)).expect("early");
    assert!(early.steps > 0 && early.read <= half as u64, "{early:?}");
    // the recording goes on, the producer behind it
    s.push_samples(&input.values[0][2 * half..]).expect("the rest");
    s.gap(Tick(RESTART)).expect("gap");
    s.push_samples(&input.values[1]).expect("second stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    let reader = RunReader::open(&path, input.id, ReadMode::Prefix).expect("input read again");
    let late = p.catch_up(reader.chain_of(input.track)).expect("late");
    let naive = naive(&input, &settings);
    assert_eq!((late.lag(), late.steps), (0, naive.len() as u64), "{late:?}");
    let def = p.def().clone();
    p.finish().expect("closed");
    project.close().expect("project closed");
    let (cells, _) = read_cells(&path, &def, 64);
    let peak = naive.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
    assert_eq!(cells.len(), naive.len() * 64, "every cell once");
    for ((step, bin), v) in &cells {
        close_enough(f64::from(*v), naive[*step as usize][*bin as usize], peak, &format!("step {step} bin {bin}"));
    }
}

#[test]
fn a_run_begun_on_a_store_shows_as_it_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::new(ProjectOptions::deterministic())).expect("store");
    let mut w = store.begin_run(&record("rx"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = iq_def(c);
    let mut s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = Input {
        id: w.id(),
        track: eventfull_store::describe::track_def_id(&def),
        values: [signal(0, FIRST), signal(FIRST, SECOND)],
    };
    s.push_samples(&input.values[0]).expect("first stretch");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");

    let settings = full_f32(Settings::stft(64, 32));
    let held = store.read_run(input.id).expect("input read");
    let chain = held.chain_of(input.track);
    let mut p =
        Producer::begin_on(&store, input.id, chain, input.track, settings, RunOptions::deterministic(), threads(2)).expect("producer");
    let (run, track) = (p.run().id(), p.track());
    store.set_current(run).expect("shown before its first time step");
    let first = p.catch_up_by(chain, 4_096).expect("a batch");
    assert_eq!(first.read, 4_096, "{first:?}");
    assert!(first.steps > 0 && first.lag() > 0, "{first:?}");
    let early = store.timeline().expect("timeline").progress(run).expect("a derived run being written");
    assert_eq!(early.input, input.track, "{early:?}");
    let f = early.fraction();
    assert!(f > 0.0 && f < 4_096.0 / FIRST as f64, "the steps of a batch, behind its samples: {early:?}");
    assert!(early.remaining().is_some_and(|r| r.end() == early.reads.span.end()), "{early:?}");
    let shown = store.snapshot().expect("snapshot");
    assert!(
        shown.layers.get(&track).is_some_and(|l| l.iter().any(|l| l.run == run)),
        "the store shows the live run"
    );
    let rest = p.catch_up(chain).expect("the rest");
    p.seal().expect("sealed");
    let late = store.timeline().expect("timeline").progress(run).expect("still being written").fraction();
    assert!(late > f && late > 0.99, "the last step's centre, a half window from the end: {late}");
    let naive = naive(&Input { values: [input.values[0].clone(), Vec::new()], ..input }, &settings);
    assert_eq!((rest.lag(), rest.steps), (0, naive.len() as u64), "{rest:?}");
    let grid = p.def().clone();
    p.finish().expect("closed");
    let described = store.described(run).expect("the store reads the closed run");
    assert!(
        described.tracks.values().any(|d| eventfull_store::describe::track_def_id(d) == track),
        "its grid track"
    );
    drop(held);
    drop(store);
    let (cells, _) = read_cells(&path, &grid, 64);
    assert_eq!(cells.len(), naive.len() * 64, "every cell once");
}

/// A reader following a spectrogram being written sees it grow at each seal (CORE-178): a refresh names the grid's
/// track among those changed, and its index holds the steps sealed so far.
#[test]
fn a_grid_being_written_is_followed_step_by_step() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::new(ProjectOptions::deterministic())).expect("store");
    let mut w = store.begin_run(&record("rx"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = iq_def(c);
    let mut s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = (w.id(), eventfull_store::describe::track_def_id(&def));
    s.push_samples(&signal(0, FIRST)).expect("the input");
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");

    let held = store.read_run(input.0).expect("input read");
    let chain = held.chain_of(input.1);
    let settings = Settings::stft(64, 32);
    let mut p = Producer::begin_on(&store, input.0, chain, input.1, settings, RunOptions::deterministic(), threads(2)).expect("producer");
    p.catch_up_by(chain, 4_096).expect("a first batch");
    p.seal().expect("sealed");
    let track = p.track();
    let mut followed = store.read_run(p.run().id()).expect("the run being written");
    let steps = |f: &eventfull_store::HeldRun| f.chain_of(track).grid_index(track).expect("a grid").items().end;
    let mut seen = vec![steps(&followed)];
    for _ in 0..3 {
        p.catch_up_by(chain, 4_096).expect("a batch");
        p.seal().expect("sealed");
        let found = match followed.streams.get_mut(&track) {
            Some(c) => c.refresh(),
            None => followed.events.refresh(),
        }
        .expect("refreshed");
        assert!(found.tracks.contains(&track), "the grid named changed: {found:?}");
        seen.push(steps(&followed));
    }
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "more steps at each seal: {seen:?}");
    p.finish().expect("closed");
}

/// A spectrogram of an input being written has its track before the first sample and holds, in the store's readers,
/// every time step of the samples pushed, none of them sealed (AX-17).
#[test]
fn a_live_input_is_followed_to_its_newest_sample_without_a_seal() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::new(ProjectOptions::deterministic())).expect("store");
    let mut w = store.begin_run(&record("rx"), RunOptions::deterministic()).expect("input run");
    let c = w.add_clock(&clock()).expect("clock");
    let def = iq_def(c);
    let mut s = w.add_series_track(&def, Tick(START), None, SeriesChain::Shared).expect("series");
    let input = (w.id(), eventfull_store::describe::track_def_id(&def));
    let mut held = store.read_run(input.0).expect("input read");
    let settings = Settings::stft(64, 32);
    let mut p = Producer::begin_on(&store, input.0, held.chain_of(input.1), input.1, settings, RunOptions::deterministic(), threads(2))
        .expect("begun before a sample");
    let (run, track) = (p.run().id(), p.track());
    store.set_current(run).expect("shown before a sample");
    let shown = store.snapshot().expect("snapshot");
    assert!(shown.layers.get(&track).is_some_and(|l| l.iter().any(|l| l.run == run)), "its empty lane");
    let mut result = store.read_run(run).expect("the result read");
    let mut at = 0;
    for n in [40, 24, 32, 1_000] {
        s.push_samples(&signal(at, n)).expect("samples");
        at += n;
        assert!(store.refresh_held(&mut held).failed.is_none());
        let progress = p.catch_up(held.chain_of(input.1)).expect("followed");
        let steps = at.checked_sub(64).map_or(0, |past| past / 32 + 1) as u64;
        assert_eq!((progress.lag(), progress.steps), (0, steps), "after {at} samples");
        assert!(store.refresh_held(&mut result).failed.is_none());
        let index = result.chain_of(track).grid_index(track).expect("a grid");
        assert_eq!(index.items().end, steps, "the store's reader after {at} samples");
    }
    p.finish().expect("closed");
}

/// The producer says which tracks it reads: a series of numbers, not its own grid.
#[test]
fn the_producer_reads_a_series_and_not_a_grid() {
    let input = iq_def(1);
    assert!(eventfull_spectrogram::reads(&input));
    let mut grid = input.clone();
    if let TrackKindOwned::Series(series) = &mut grid.kind {
        series.axes = vec![ww_tape::FixedAxisOwned {
            name: "x".into(),
            extent: UNib32(4),
            tile_extent: UNib32(4),
            unit: None,
            scale: Magnitude::ONE,
            coords: AxisCoordsOwned::Regular { origin: 0, step: 1 },
            downsample: false,
        }];
    }
    assert!(!eventfull_spectrogram::reads(&grid));
}
