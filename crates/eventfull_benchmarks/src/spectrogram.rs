//! The spectrogram producer's time per input sample (P2555): the same audio at FFT 256, 1024 and 4096 points, with
//! Scopewright's STFT settings (`Settings::stft`, the time step the hop, overlap 50 % and 75 %), both engines, on 1
//! and 8 threads.
//!
//! The audio is [crate::heatmap_lane]'s: synthetic 192 kHz mono of a fixed seed. Each case is timed two ways, wall time, the
//! fastest of [RUNS] runs:
//! - `producer`: a [Producer] over the recording in the project file, run and sealed every 2^18 samples as
//!   Scopewright runs it, its grid written.
//! - `engine`: a [Stepper] fed every sample, then computing all its time steps in one call: the arithmetic alone.
//!
//! The FFT's work per input sample grows with `log2 fft` and the cells per input sample stay the same, so a smaller
//! FFT should cost no more per sample than a larger one. The last lines compare 256 points against 4096.

use std::path::Path;
use std::time::{Duration, Instant};

use eventfull_spectrogram::{EngineKind, Producer, Settings, Stepper, Threads};
use eventfull_store::{ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader};
use eventfull_time::FloatSecs;

use crate::heatmap_lane::{RATE_HZ, audio, write_audio};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The recording's length unless the caller names one.
const SPAN_DEFAULT: FloatSecs = FloatSecs::of(10.0);
/// Samples Scopewright runs a producer by before it seals.
const BATCH: u64 = 1 << 18;
/// The FFT sizes compared, in points.
const FFTS: [u32; 3] = [256, 1024, 4096];
/// The overlaps compared, in quarters of the FFT.
const OVERLAPS: [u32; 2] = [2, 3];
/// The thread counts compared.
const THREADS: [usize; 2] = [1, 8];
/// The engines compared.
const ENGINES: [EngineKind; 2] = [EngineKind::Exact, EngineKind::RustFft];
/// Runs of each case; the fastest counts.
const RUNS: usize = 3;

/// One case's times per input sample.
struct Case {
    engine: EngineKind,
    fft: u32,
    overlap: u32,
    threads: usize,
    producer: f64,
    engine_only: f64,
}

/// Writes the recording in `scratch`, times every case and prints a line each, then the comparison of 256 points
/// against 4096.
pub fn run(scratch: &Path, span: Option<FloatSecs>) -> Res<()> {
    let span = span.unwrap_or(SPAN_DEFAULT);
    let dir = tempfile::tempdir_in(scratch)?;
    let path = dir.path().join("spectrogram.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic())?;
    let (input_run, input) = write_audio(&project, span)?;
    let reader = RunReader::open(&path, input_run, ReadMode::Prefix)?;
    let samples: Vec<f32> = audio(span).iter().map(|s| f32::from(*s) / 32_768.0).collect();
    let n = samples.len() as f64;
    println!(
        "== spectrogram, {:.1} s of {RATE_HZ} Hz ({} samples), Scopewright's STFT, sealed every {BATCH} samples; ns per input sample, wall time",
        span.get(),
        samples.len()
    );
    println!("{:<8} {:>5} {:>8} {:>7} {:>10} {:>10}", "engine", "fft", "overlap", "threads", "producer", "engine");
    let only = std::env::var("CASE").ok();
    let mut cases = Vec::new();
    let mut instance = 0;
    for engine in ENGINES {
        for overlap in OVERLAPS {
            for threads in THREADS {
                for fft in FFTS {
                    let label = format!("{}-{fft}-{}-{threads}", name(engine), overlap * 25);
                    if only.as_ref().is_some_and(|o| !label.contains(o.as_str())) {
                        continue;
                    }
                    let (mut producer, mut engine_only) = (f64::INFINITY, f64::INFINITY);
                    for _ in 0..RUNS {
                        // each run another instance: a grid track of its own
                        let settings = Settings { engine, instance, ..Settings::stft(fft, fft / 4 * overlap) };
                        instance += 1;
                        let threads = Threads::new(threads)?;
                        let start = Instant::now();
                        let mut p = Producer::begin(
                            &project,
                            input_run,
                            reader.chain_of(input),
                            input,
                            settings,
                            RunOptions::deterministic(),
                            threads.clone(),
                        )?;
                        loop {
                            let progress = p.catch_up_by(reader.chain_of(input), BATCH)?;
                            p.seal()?;
                            if progress.lag() == 0 {
                                break;
                            }
                        }
                        p.finish()?;
                        producer = producer.min(per_sample(start.elapsed(), n));
                        let mut stepper = Stepper::new(settings, false, threads)?;
                        stepper.feed_real(samples.iter().copied());
                        let mut out = Vec::new();
                        let start = Instant::now();
                        stepper.compute(u64::MAX, &mut out);
                        engine_only = engine_only.min(per_sample(start.elapsed(), n));
                    }
                    let case = Case {
                        engine,
                        fft,
                        overlap: overlap * 25,
                        threads,
                        producer,
                        engine_only,
                    };
                    println!(
                        "{:<8} {:>5} {:>7}% {:>7} {:>10.2} {:>10.2}",
                        name(engine),
                        fft,
                        case.overlap,
                        threads,
                        producer,
                        engine_only
                    );
                    cases.push(case);
                }
            }
        }
    }
    println!("-- 256 points over 4096, producer and engine (1 or under: a small FFT is no slower)");
    for c in cases.iter().filter(|c| c.fft == 256) {
        let large = cases
            .iter()
            .find(|l| l.fft == 4096 && l.engine == c.engine && l.overlap == c.overlap && l.threads == c.threads);
        if let Some(l) = large {
            let (producer, engine) = (c.producer / l.producer, c.engine_only / l.engine_only);
            println!("{:<8} {:>3}% {} threads: {producer:.2} {engine:.2}", name(c.engine), c.overlap, c.threads);
        }
    }
    Ok(())
}

/// `d` in nanoseconds per one of `n` samples.
fn per_sample(d: Duration, n: f64) -> f64 {
    d.as_nanos() as f64 / n
}

/// The engine's name in the report.
fn name(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Exact => "exact",
        EngineKind::RustFft => "rustfft",
        EngineKind::Unknown(_) => "unknown",
    }
}
