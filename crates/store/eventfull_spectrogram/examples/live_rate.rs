//! Whether the producer keeps up with a live 125 MS/s complex i16 recording at 1 ms steps of 1024 bins, on each engine.
//!
//! A writer thread records a tone and noise paced to the wall clock, sealing every 10 ms of signal; the producer
//! follows it, refreshing its reader. The producer's largest lag is reported, then a rerun over the closed recording
//! is timed alone, then the engine alone. The project file is in a scratch directory, removed at the end. Last, a table
//! of the engines alone on complex and real input: samples a second for 1, 2, 4 and on up to `THREADS` threads.
//!
//! `cargo run --release -p eventfull_spectrogram --example live_rate -- [SECONDS] [THREADS] [ENGINE]`
//!
//! `ENGINE`: `exact`, `rustfft`, or both comma separated (the default).

#![expect(clippy::print_stdout, reason = "an example reports to its terminal")]

use std::time::{Duration, Instant};

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_dsp::Complex;
use eventfull_spectrogram::{Producer, Samples, Settings, Stepper, Threads};
use eventfull_store::{CloseAs, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::UNib32;
use ww_tape::{Element, ElementDesc, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// Samples a millisecond: 125 MS/s.
const BLOCK: usize = 125_000;
/// Ticks of 1 ns a sample.
const PERIOD: u64 = 8;
/// Milliseconds of signal between seals.
const SEAL_MS: usize = 10;

fn input_def(clock: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::TrackKey(0x1a),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![ww_tape::DimensionOwned { name: "input".into(), value: "rx".into() }],
        items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::ComplexI16), unit: None },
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

/// A millisecond of a 10 MHz tone at half full scale and noise: whole cycles, so blocks repeat without a seam.
fn block() -> Vec<i16> {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    (0..BLOCK)
        .flat_map(|i| {
            let a = 2.0 * core::f64::consts::PI * 10e6 * i as f64 / 125e6;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let noise = ((x % 2001) as f64 - 1000.0, ((x >> 20) % 2001) as f64 - 1000.0);
            [
                (16_000.0 * libm::cos(a) + noise.0) as i16,
                (16_000.0 * libm::sin(a) + noise.1) as i16,
            ]
        })
        .collect()
}

#[path = "common/sweep.rs"]
mod sweep;

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: usize = args.next().map_or(2, |a| a.parse().expect("SECONDS: a whole number"));
    let threads: usize = args.next().map_or(8, |a| a.parse().expect("THREADS: a whole number"));
    let engines = sweep::engines(args.next().as_deref());
    let block = block();
    let settings = Settings::averaged(1024, 125_000, 0);
    for engine in &engines {
        live(seconds, threads, Settings { engine: *engine, ..settings }, &block);
    }

    // 128 time steps of each input, from memory: the complex signal, and its real parts as a real one
    let iq: Vec<Complex> = block
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[re, im]| Complex { re: f32::from(*re) / 32_768.0, im: f32::from(*im) / 32_768.0 })
        .cycle()
        .take(128 * BLOCK)
        .collect();
    let real: Vec<f32> = iq.iter().map(|c| c.re).collect();
    sweep::table(
        settings,
        &engines,
        &[("complex", Samples::Complex(&iq)), ("real", Samples::Real(&real))],
        threads,
        BLOCK as f64 * 1e3,
    );
}

/// The live recording followed by the producer on `settings`' engine, the rerun after it and the engine alone.
fn live(seconds: usize, threads: usize, settings: Settings, block: &[i16]) {
    let root = tempfile::tempdir().expect("a scratch directory");
    let path = root.path().join("live.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("project");
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "live_rate".into(),
            version: FullVersionOwned::new("example".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut w = RunWriter::begin_in(&project, &record, RunOptions::deterministic()).expect("input run");
    let clock =
        Clock::with_tick_resolution(ClockKey(0x5ec), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into()).expect("a clock");
    let def = input_def(w.add_clock(&clock).expect("clock"));
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Own).expect("series");
    let (input_run, input) = (w.id(), s.id());
    let total = (seconds * 1000 * BLOCK) as u64;
    // the first 10 ms sealed before the producer opens its reader
    for _ in 0..SEAL_MS {
        s.push_samples(block).expect("a block");
    }
    s.seal().expect("sealed");
    let mut reader = RunReader::open(&path, input_run, ReadMode::Prefix).expect("input read");
    let mut p = Producer::begin(
        &project,
        input_run,
        reader.chain_of(input),
        input,
        settings,
        RunOptions::deterministic(),
        Threads::new(threads).expect("the engine's threads"),
    )
    .expect("producer");
    let started = Instant::now();
    let (behind, busy, max_lag) = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut behind = Duration::ZERO;
            for ms in SEAL_MS..seconds * 1000 {
                let due = Duration::from_millis(ms as u64);
                match due.checked_sub(started.elapsed()) {
                    Some(wait) => std::thread::sleep(wait),
                    None => behind = behind.max(started.elapsed().saturating_sub(due)),
                }
                s.push_samples(block).expect("a block");
                if (ms + 1) % SEAL_MS == 0 {
                    s.seal().expect("sealed");
                }
            }
            drop(s);
            w.close(CloseAs::Closed).expect("input closed");
            behind
        });
        let (mut busy, mut max_lag) = (Duration::ZERO, 0u64);
        loop {
            let chain = reader.streams.get_mut(&input).expect("the input's chain");
            chain.refresh().expect("refreshed");
            let t = Instant::now();
            let progress = p.catch_up(chain).expect("caught up");
            busy += t.elapsed();
            // the signal written and not yet read, at the wall clock's pace
            let written = (started.elapsed().as_millis() as u64 + SEAL_MS as u64).min(seconds as u64 * 1000) * BLOCK as u64;
            max_lag = max_lag.max(written.saturating_sub(progress.read));
            if progress.read >= total {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        (writer.join().expect("the writer"), busy, max_lag)
    });
    let steps = p.run().id();
    p.finish().expect("closed");
    println!(
        "live, {} engine: {seconds} s of 125 MS/s complex i16, 1 ms steps of 1024 bins (122 frames each), {threads} threads",
        sweep::name(settings.engine)
    );
    println!(
        "  wall {:.3} s, producer busy {:.3} s, largest lag {:.1} ms",
        started.elapsed().as_secs_f64(),
        busy.as_secs_f64(),
        max_lag as f64 / BLOCK as f64
    );
    println!("  writer behind the wall clock at most {:.1} ms; result run {steps:?}", behind.as_secs_f64() * 1e3);

    // the closed recording again, alone: other settings are another run
    let reader = RunReader::open(&path, input_run, ReadMode::Prefix).expect("input read");
    let mut p = Producer::begin(
        &project,
        input_run,
        reader.chain_of(input),
        input,
        Settings { tile_bins: 8, ..settings },
        RunOptions::deterministic(),
        Threads::new(threads).expect("the engine's threads"),
    )
    .expect("producer");
    let t = Instant::now();
    let progress = p.catch_up(reader.chain_of(input)).expect("caught up");
    p.finish().expect("closed");
    let took = t.elapsed().as_secs_f64();
    println!(
        "after recording: {} steps in {took:.3} s, {:.1} MS/s, {:.2}x real time",
        progress.steps,
        total as f64 / took / 1e6,
        seconds as f64 / took
    );
    project.close().expect("project closed");

    // the arithmetic alone, the samples fed from memory
    let mut e = Stepper::new(settings, true, Threads::new(threads).expect("the engine's threads")).expect("an engine");
    let (mut feed, mut compute, mut out) = (Duration::ZERO, Duration::ZERO, Vec::new());
    for ms in 0..seconds * 1000 {
        let t = Instant::now();
        e.feed_complex(
            block
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[re, im]| Complex { re: f32::from(*re) / 32_768.0, im: f32::from(*im) / 32_768.0 }),
        );
        feed += t.elapsed();
        if ms % 16 == 15 {
            let t = Instant::now();
            e.compute(u64::MAX, &mut out);
            out.clear();
            compute += t.elapsed();
        }
    }
    println!("engine alone: feed {:.3} s, compute {:.3} s", feed.as_secs_f64(), compute.as_secs_f64());
}
