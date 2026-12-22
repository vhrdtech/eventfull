//! The bursts of sound files: each file's samples written as a series track of a project, the producer run over it,
//! both timed, with the bursts' counts and the files' levels to tune the settings by.
//!
//! `cargo run --release -p eventfull_bursts --example wav -- [OPTIONS] FILE...`
//!
//! WAV (integer or float PCM) or FLAC, the first channel. Options set the detector, the rest as [Settings::default]:
//! `--level ON,OFF` and `--ratio ON,OFF` in dB, or `none`; `--short`, `--long`, `--gap`, `--longest` in microseconds;
//! `--fft POINTS`. `--keep PROJECT.wwt` keeps the project of the last file for a timeline to open; else it is written
//! to a scratch directory and removed.

#![expect(clippy::print_stdout, reason = "an example reports to its terminal")]

use std::path::{Path, PathBuf};
use std::time::Instant;

use eventfull_bursts::{Hysteresis, Producer, Settings};
use eventfull_core::{Burst, ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, SeriesChain, SeriesWriter, Store, StoreOptions};
use eventfull_symphonia::{Encoding, SoundFile};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Micros, Ratio64};
use shrink_wrap::prelude::*;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// The blocks levels are measured over, in seconds.
const BLOCK_SECONDS: f64 = 0.01;

fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("example".into(), VersionOwned::new(0, 1, 0)),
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

/// The definition of a file's series track: `channels` of `element` at `rate` on a clock of 1 ns ticks.
fn series_def(clock: u32, label: &str, element: Element, channels: u16, rate: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xa0d),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "file".into(), value: label.into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(u32::from(channels)),
            period: Ratio64::new(1_000_000_000, u64::from(rate)).expect("a sample rate above 0"),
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

/// Every block of `file` pushed to `series` as `T`; the first channel's values, at full scale 1 by `unit`, kept in
/// `first`.
fn copy<T: eventfull_symphonia::FileSample + ww_tape::Sample>(
    file: &mut SoundFile,
    series: &mut SeriesWriter,
    (channels, unit): (usize, fn(T) -> f32),
    first: &mut Vec<f32>,
) {
    let mut block: Vec<T> = Vec::new();
    while file.next_block(&mut block).expect("a block").is_some() {
        series.push_samples(&block).expect("samples");
        first.extend(block.iter().step_by(channels).map(|v| unit(*v)));
    }
}

/// The file at `path` as a series track of a new run of `store`; its first channel's values and rate.
fn import(store: &Store, path: &Path, label: &str) -> (RunId, TrackId, Vec<f32>, u32) {
    let mut file = SoundFile::open_path(path).expect("a sound file");
    let info = *file.info();
    let (rate, channels) = (info.rate.get(), info.channels.get());
    let element = match file.encoding() {
        Encoding::Int8 | Encoding::Int16 => Element::I16,
        Encoding::Int24 | Encoding::Int32 => Element::I32,
        Encoding::Float32 | Encoding::Float64 => Element::F32,
    };
    let mut w = store.begin_run(&record("sound file"), RunOptions::deterministic()).expect("input run");
    let clock =
        Clock::with_tick_resolution(ClockKey(0x3a7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "file".into()).expect("a clock");
    let clock = w.add_clock(&clock).expect("clock");
    let def = series_def(clock, label, element, channels, rate);
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("series");
    let mut first = Vec::new();
    match element {
        Element::I16 => copy::<i16>(&mut file, &mut s, (usize::from(channels), |v| f32::from(v) / 32_768.0), &mut first),
        Element::I32 => copy::<i32>(&mut file, &mut s, (usize::from(channels), |v| v as f32 / 2_147_483_648.0), &mut first),
        _ => copy::<f32>(&mut file, &mut s, (usize::from(channels), |v| v), &mut first),
    }
    let ids = (w.id(), s.id());
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    (ids.0, ids.1, first, rate)
}

/// `p` of `sorted` (0 to 1), the nearest rank.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    let at = (p * (sorted.len().saturating_sub(1)) as f64).round() as usize;
    sorted.get(at).copied().unwrap_or(f64::NAN)
}

fn db(power: f64) -> f64 {
    10.0 * power.log10()
}

/// The 10 ms blocks' mean squares in dBFS: 10th, 50th, 90th percentile and most.
fn levels(x: &[f32], rate: u32) -> [f64; 4] {
    let block = ((f64::from(rate) * BLOCK_SECONDS) as usize).max(1);
    let mut ms: Vec<f64> = x
        .chunks(block)
        .map(|b| db(b.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / b.len() as f64))
        .collect();
    ms.sort_by(f64::total_cmp);
    [
        percentile(&ms, 0.1),
        percentile(&ms, 0.5),
        percentile(&ms, 0.9),
        percentile(&ms, 1.0),
    ]
}

/// The bursts of track `def` of run `run`, read back: span in seconds and item.
fn read_back(path: &Path, run: RunId, def: &TrackDefOwned) -> Vec<(f64, f64, Burst)> {
    let reader = RunReader::open(path, run, ReadMode::Prefix).expect("result read");
    let track = eventfull_store::describe::track_def_id(def);
    let items = reader.chain_of(track).items(track, None).expect("items");
    items
        .items
        .iter()
        .map(|i| (i.start as f64 * 1e-9, i.end as f64 * 1e-9, Burst::from_ww_bytes(&i.payload).expect("a burst")))
        .collect()
}

fn hysteresis(arg: &str) -> Option<Hysteresis> {
    if arg == "none" {
        return None;
    }
    let (on, off) = arg.split_once(',').expect("ON,OFF in dB");
    Some(Hysteresis::db(on.parse().expect("ON: whole dB"), off.parse().expect("OFF: whole dB")))
}

fn micros(arg: Option<String>) -> Micros<u32> {
    Micros::new(arg.expect("a time in microseconds").parse().expect("microseconds"))
}

fn main() {
    let mut s = Settings::default();
    let (mut files, mut keep) = (Vec::new(), None);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--level" => s.level = hysteresis(&args.next().expect("--level ON,OFF")),
            "--ratio" => s.ratio = hysteresis(&args.next().expect("--ratio ON,OFF")),
            "--short" => s.short = micros(args.next()),
            "--long" => s.long = micros(args.next()),
            "--gap" => s.gap = micros(args.next()),
            "--longest" => s.longest = micros(args.next()),
            "--fft" => s.fft = args.next().expect("--fft POINTS").parse().expect("points"),
            "--keep" => keep = Some(PathBuf::from(args.next().expect("--keep PROJECT.wwt"))),
            _ => files.push(PathBuf::from(a)),
        }
    }
    s.check().expect("settings");
    println!("settings: {s:?}");
    println!(
        "{:<32} {:>7} {:>7} {:>6} {:>5} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7} {:>8} {:>8} {:>8}",
        "file", "seconds", "bursts", "/s", "cut", "import", "detect", "xreal", "p10dB", "p50dB", "p90dB", "peakdB", "dur ms", "cent kHz"
    );
    let scratch = tempfile::tempdir().expect("a scratch directory");
    for (k, file) in files.iter().enumerate() {
        let path = match &keep {
            Some(p) if k + 1 == files.len() => p.clone(),
            _ => scratch.path().join(format!("{k}.wwt")),
        };
        let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
        let label = file.file_stem().map_or_else(|| "sound".into(), |s| s.to_string_lossy().into_owned());
        let t = Instant::now();
        let (run, input, first, rate) = import(&store, file, &label);
        let imported = t.elapsed().as_secs_f64();
        let seconds = first.len() as f64 / f64::from(rate);

        let t = Instant::now();
        let reader = RunReader::open(&path, run, ReadMode::Prefix).expect("input read");
        let chain = reader.chain_of(input);
        let mut p = Producer::begin(&store, run, chain, input, s, RunOptions::deterministic()).expect("producer");
        p.catch_up(chain).expect("caught up");
        let (result, def) = (p.run().id(), p.def().clone());
        p.finish().expect("closed");
        let detected = t.elapsed().as_secs_f64();
        store.close().expect("store closed");

        let bursts = read_back(&path, result, &def);
        let mut durations: Vec<f64> = bursts.iter().map(|b| (b.1 - b.0) * 1e3).collect();
        let mut peaks: Vec<f64> = bursts.iter().map(|b| 20.0 * f64::from(b.2.peak.get()).log10()).collect();
        let mut centroids: Vec<f64> = bursts.iter().map(|b| f64::from(b.2.centroid.get()) * 1e-3).collect();
        for v in [&mut durations, &mut peaks, &mut centroids] {
            v.sort_by(f64::total_cmp);
        }
        let [p10, p50, p90, _] = levels(&first, rate);
        println!(
            "{:<32} {seconds:>7.1} {:>7} {:>6.1} {:>5} {imported:>8.3} {detected:>8.3} {:>7.0} {p10:>7.1} {p50:>7.1} {p90:>7.1} {:>8.1} {:>8.2} {:>8.1}",
            label,
            bursts.len(),
            bursts.len() as f64 / seconds,
            bursts.iter().filter(|b| b.2.cut).count(),
            seconds / detected,
            percentile(&peaks, 0.5),
            percentile(&durations, 0.5),
            percentile(&centroids, 0.5),
        );
    }
    if let Some(p) = keep {
        println!("kept: {}", p.display());
    }
}
