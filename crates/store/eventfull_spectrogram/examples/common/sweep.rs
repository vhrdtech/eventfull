//! The engines alone over samples held in memory: samples a second for each engine, input kind and thread count.

use std::time::{Duration, Instant};

use eventfull_spectrogram::{EngineKind, Samples, Settings, Stepper, Threads};

/// Timed runs of each case; the fastest counts.
const RUNS: usize = 3;

/// The engines `arg` names: `exact`, `rustfft` or both, comma separated; both without it.
pub fn engines(arg: Option<&str>) -> Vec<EngineKind> {
    arg.unwrap_or("exact,rustfft")
        .split(',')
        .map(|e| match e {
            "exact" => EngineKind::Exact,
            "rustfft" => EngineKind::RustFft,
            _ => panic!("ENGINE: exact, rustfft or both, comma separated, not {e}"),
        })
        .collect()
}

/// The engine's name as `engines` takes it.
pub fn name(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Exact => "exact",
        EngineKind::RustFft => "rustfft",
        EngineKind::Unknown(_) => "unknown",
    }
}

/// 1, 2, 4 and on up to `max` threads, `max` the last.
pub fn thread_counts(max: usize) -> Vec<usize> {
    let mut counts: Vec<usize> = std::iter::successors(Some(1usize), |t| Some(t * 2)).take_while(|t| *t < max).collect();
    counts.push(max.max(1));
    counts
}

/// The time the fastest of [RUNS] computations of every time step of `samples` takes on `threads` threads.
fn fastest(settings: Settings, samples: Samples<'_>, threads: usize) -> Duration {
    (0..RUNS)
        .map(|_| {
            let mut s = Stepper::new(settings, samples.complex(), Threads::new(threads).expect("the engine's threads")).expect("an engine");
            match samples {
                Samples::Real(v) => s.feed_real(v.iter().copied()),
                Samples::Complex(v) => s.feed_complex(v.iter().copied()),
            }
            let mut out = Vec::with_capacity(usize::try_from(s.ready()).expect("steps in memory") * s.bins());
            let t = Instant::now();
            s.compute(u64::MAX, &mut out);
            t.elapsed()
        })
        .min()
        .expect("at least one run")
}

/// A table of millions of input samples a second, a row for each engine and input, a column for each thread count up
/// to `max_threads`. `rate` is the input's samples a second: each cell also says how many times real time it is.
pub fn table(settings: Settings, engines: &[EngineKind], inputs: &[(&str, Samples<'_>)], max_threads: usize, rate: f64) {
    let counts = thread_counts(max_threads);
    println!(
        "engines alone: fft {}, step {} ({} frames), MS/s (x real time at {rate:.0} samples/s) by threads",
        settings.fft,
        settings.step,
        settings.frames(),
    );
    print!("  {:<8} {:<8}", "engine", "input");
    for t in &counts {
        print!("{t:>18}");
    }
    println!();
    for engine in engines {
        for (input, samples) in inputs {
            let n = match samples {
                Samples::Real(v) => v.len(),
                Samples::Complex(v) => v.len(),
            };
            let settings = Settings { engine: *engine, ..settings };
            print!("  {:<8} {input:<8}", name(*engine));
            for t in &counts {
                let per_second = n as f64 / fastest(settings, *samples, *t).as_secs_f64();
                print!("{:>18}", format!("{:.1} ({:.2}x)", per_second / 1e6, per_second / rate));
            }
            println!();
        }
    }
}
