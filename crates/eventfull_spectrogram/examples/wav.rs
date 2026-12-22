//! The spectrogram of a PCM WAV file: its samples written as a series track of a project, the producer run over it,
//! both timed.
//!
//! ```text
//! cargo run --release -p eventfull_spectrogram --example wav -- \
//!     FILE.wav [PROJECT.wwt] [FFT] [STEP] [THREADS] [TILE_BINS] [ENGINE] [PRECISION] [OVERVIEWS]
//! ```
//!
//! 16- or 32-bit integer PCM, any number of channels (the spectrogram is of the first). Without `PROJECT.wwt` (or with
//! `-`) the project is written to a scratch directory and removed; with it, the project is kept for a heat-map lane to
//! open. `ENGINE`: `exact`, `rustfft`, or both comma separated (the default); each engine's spectrogram is a run of its
//! own. `PRECISION`: `power` (f32), `0.01`, `0.1` (the default) or `1` dB; `OVERVIEWS`: `overviews` to keep space
//! overviews. Each run's bytes in the project file are printed, also a time step. Last, a table of the engines alone
//! over the first channel: samples a second for 1, 2, 4 and on up to `THREADS` threads.

#![expect(clippy::print_stdout, reason = "an example reports to its terminal")]

use std::path::{Path, PathBuf};
use std::time::Instant;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_spectrogram::{Precision, Producer, Samples, Settings, Threads};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::UNib32;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// A WAV file's PCM samples, interleaved by channel.
enum Pcm {
    I16(Vec<i16>),
    I32(Vec<i32>),
}

struct Wav {
    channels: u16,
    rate: u32,
    pcm: Pcm,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The `fmt ` and `data` chunks of a RIFF WAVE file: integer PCM (format 1, or 0xFFFE with a PCM subformat).
fn parse(bytes: &[u8]) -> Result<Wav, &'static str> {
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("not a RIFF WAVE file");
    }
    let (mut at, mut format) = (12, None);
    while let (Some(id), Some(len)) = (bytes.get(at..at + 4), u32_at(bytes, at + 4)) {
        let len = len as usize;
        let body = bytes.get(at + 8..at + 8 + len).ok_or("a chunk past the end of the file")?;
        match id {
            b"fmt " => {
                let tag = u16_at(body, 0).ok_or("a short fmt chunk")?;
                let pcm = tag == 1 || (tag == 0xfffe && u16_at(body, 24) == Some(1));
                if !pcm {
                    return Err("not integer PCM");
                }
                let channels = u16_at(body, 2).ok_or("a short fmt chunk")?;
                let rate = u32_at(body, 4).ok_or("a short fmt chunk")?;
                let bits = u16_at(body, 14).ok_or("a short fmt chunk")?;
                format = Some((channels, rate, bits));
            }
            b"data" => {
                let (channels, rate, bits) = format.ok_or("data before its fmt chunk")?;
                let pcm = match bits {
                    16 => Pcm::I16(body.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()),
                    32 => Pcm::I32(body.as_chunks::<4>().0.iter().map(|b| i32::from_le_bytes(*b)).collect()),
                    _ => return Err("16- or 32-bit samples only"),
                };
                return Ok(Wav { channels, rate, pcm });
            }
            _ => {}
        }
        at += 8 + len + (len & 1);
    }
    Err("no data chunk")
}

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

/// The file's samples as a series track of a new run of `project`, on a clock of 1 ns ticks.
fn import(project: &ProjectFile, wav: &Wav, label: &str) -> (RunId, TrackId) {
    let mut w = RunWriter::begin_in(project, &record("wav"), RunOptions::deterministic()).expect("input run");
    let clock =
        Clock::with_tick_resolution(ClockKey(0x3a7), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "file".into()).expect("a clock");
    let clock = w.add_clock(&clock).expect("clock");
    let element = match wav.pcm {
        Pcm::I16(_) => Element::I16,
        Pcm::I32(_) => Element::I32,
    };
    let def = TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0xa0d),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "file".into(), value: label.into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: UNib32(u32::from(wav.channels)),
            period: Ratio64::new(1_000_000_000, u64::from(wav.rate)).expect("a sample rate above 0"),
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
    match &wav.pcm {
        Pcm::I16(v) => s.push_samples(v),
        Pcm::I32(v) => s.push_samples(v),
    }
    .expect("samples");
    let ids = (w.id(), s.id());
    drop(s);
    w.close(CloseAs::Closed).expect("input closed");
    ids
}

#[path = "common/sweep.rs"]
mod sweep;

fn main() {
    let mut args = std::env::args().skip(1);
    let file = PathBuf::from(args.next().expect("FILE.wav"));
    let kept = args.next().filter(|a| a != "-").map(PathBuf::from);
    let fft: u32 = args.next().map_or(1024, |a| a.parse().expect("FFT: a power of two"));
    let step: u32 = args.next().map_or(fft / 2, |a| a.parse().expect("STEP: samples"));
    let threads: usize = args.next().map_or(8, |a| a.parse().expect("THREADS: a whole number"));
    let settings = if step <= fft {
        Settings::stft(fft, fft - step)
    } else {
        Settings::averaged(fft, step, 0)
    };
    let tile_bins: u32 = args.next().map_or(settings.tile_bins, |a| a.parse().expect("TILE_BINS: a whole number"));
    let settings = Settings { tile_bins, ..settings };
    let engines = sweep::engines(args.next().as_deref());
    let precision = match args.next().as_deref() {
        None | Some("0.1") => Precision::DeciDecibels,
        Some("power") => Precision::Power,
        Some("0.01") => Precision::CentiDecibels,
        Some("1") => Precision::Decibels,
        Some(p) => panic!("PRECISION: power, 0.01, 0.1 or 1, not {p}"),
    };
    let overviews = args.next().is_some_and(|a| a == "overviews");
    let settings = Settings { precision, overviews, ..settings };

    let t = Instant::now();
    let bytes = std::fs::read(&file).expect("the WAV file");
    let wav = parse(&bytes).expect("a PCM WAV file");
    drop(bytes);
    let frames = match &wav.pcm {
        Pcm::I16(v) => v.len(),
        Pcm::I32(v) => v.len(),
    } / usize::from(wav.channels.max(1));
    let seconds = frames as f64 / f64::from(wav.rate);
    let read = t.elapsed().as_secs_f64();

    let scratch = tempfile::tempdir().expect("a scratch directory");
    let path = kept.clone().unwrap_or_else(|| scratch.path().join("wav.wwt"));
    let project = open(&path);
    let t = Instant::now();
    let label = file.file_stem().map_or_else(|| "wav".into(), |s| s.to_string_lossy().into_owned());
    let (run, input) = import(&project, &wav, &label);
    let imported = t.elapsed().as_secs_f64();
    let mut size = file_len(&path);

    let mut took = Vec::new();
    for engine in &engines {
        let settings = Settings { engine: *engine, ..settings };
        let t = Instant::now();
        let reader = RunReader::open(&path, run, ReadMode::Prefix).expect("input read");
        let mut p = Producer::begin(
            &project,
            run,
            reader.chain_of(input),
            input,
            settings,
            RunOptions::deterministic(),
            Threads::new(threads).expect("the engine's threads"),
        )
        .expect("producer");
        let progress = p.catch_up(reader.chain_of(input)).expect("caught up");
        let axis = *p.axis();
        p.finish().expect("closed");
        let grown = file_len(&path) - size;
        size += grown;
        took.push((*engine, progress, axis, t.elapsed().as_secs_f64(), grown));
    }
    project.close().expect("project closed");
    let axis = took.first().expect("at least one engine").2;

    println!(
        "{}: {frames} samples at {} Hz x {} channels, {seconds:.1} s",
        file.display(),
        wav.rate,
        wav.channels
    );
    println!(
        "settings: fft {fft}, step {step} ({} frames a step), {} bins from {} Hz by {} Hz in tiles of {tile_bins}, {:?}{}, {threads} threads",
        settings.frames(),
        axis.bins,
        axis.origin as f64 * axis.scale.to_f64(),
        axis.step as f64 * axis.scale.to_f64(),
        settings.precision,
        if settings.overviews { " with overviews" } else { "" }
    );
    println!("read {read:.3} s, import {imported:.3} s");
    for (engine, progress, _, took, grown) in &took {
        println!(
            "spectrogram, {} engine: {} steps in {took:.3} s, {:.0}x real time, {grown} bytes, {:.0} a step",
            sweep::name(*engine),
            progress.steps,
            seconds / took,
            *grown as f64 / progress.steps.max(1) as f64
        );
    }
    if let Some(p) = kept {
        println!("kept: {}", p.display());
    }

    let channels = usize::from(wav.channels.max(1));
    let first: Vec<f32> = match &wav.pcm {
        Pcm::I16(v) => v.iter().step_by(channels).map(|s| f32::from(*s) / 32_768.0).collect(),
        Pcm::I32(v) => v.iter().step_by(channels).map(|s| *s as f32 / 2_147_483_648.0).collect(),
    };
    sweep::table(settings, &engines, &[("real", Samples::Real(&first))], threads, f64::from(wav.rate));
}

/// The bytes of the project file at `path`.
fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).expect("the project file").len()
}

/// The project at `path`: opened when it is there, else created.
fn open(path: &Path) -> ProjectFile {
    if path.exists() {
        ProjectFile::open(path, ProjectOptions::deterministic()).expect("the project")
    } else {
        ProjectFile::create(path, ProjectOptions::deterministic()).expect("a project")
    }
}
