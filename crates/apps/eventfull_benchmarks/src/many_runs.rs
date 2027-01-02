//! `many-runs [SCRATCH]`: what a run more costs a project that holds many (CORE-289).
//!
//! One open store begins a run, writes [TRACKS] tracks of it, closes it and puts it over the runs before it, each round over
//! the next [TRACKS] of [LANES] lanes, as a service does that records a take at a time. At each count of [RUNS] the mean of
//! the last [MEAN] rounds is printed: the time of each step and the bytes it read, and the same of a timeline asked for after
//! the put, as the thread that draws asks. The closes and puts of a store that goes on cost what a run costs; a step that grows
//! down the table grows with the project.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_store::{Aborted, CloseAs, NotedFiles, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, ClockSpan, Rate, Tick, TickSpan};
use exact_units::Bytes;

use crate::series_ingest::record;
use crate::timing::ms;

/// Runs of the project at which a round is measured; `RUNS=` names others, ascending, a comma between, the first at least
/// [MEAN].
const RUNS: [u64; 3] = [100, 1000, 4000];
/// Rounds of each mean.
const MEAN: u64 = 10;
const LANES: u64 = 30;
const TRACKS: u64 = 4;
/// Items a track of a run holds.
const ITEMS: i64 = 100;
/// Ticks from one run's start to the next's.
const RUN_TICKS: i64 = 1000;
/// What a round does, in order.
const STEPS: [&str; 5] = ["begin", "write", "close", "put", "timeline"];

/// The time and the bytes read of each step, in sum.
#[derive(Default)]
struct Steps([(Duration, u64); STEPS.len()]);

impl Steps {
    /// Do `f`, step `n`.
    fn step<T>(
        &mut self,
        n: usize,
        files: &NotedFiles,
        f: impl FnOnce() -> Result<T, Box<dyn std::error::Error>>,
    ) -> Result<T, Box<dyn std::error::Error>> {
        let (read, at) = (files.bytes_read().get(), Instant::now());
        let done = f()?;
        if let Some((time, bytes)) = self.0.get_mut(n) {
            *time += at.elapsed();
            *bytes += files.bytes_read().get() - read;
        }
        Ok(done)
    }
}

/// The definition of lane `lane`, under `number` in its run.
fn track(number: u32, lane: u64) -> ww_tape::TrackDefOwned {
    let label = format!("lane {lane}");
    let mut def = crate::store_overlap::track();
    def.number = ww_tape::TrackNum::new(number);
    def.key = ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name(&label)]);
    def.label = label;
    def
}

/// Write run `n`, close it, put it over what its lanes show and ask for the timeline.
fn round(store: &Arc<Store>, files: &NotedFiles, n: u64, steps: &mut Steps) -> Result<(), Box<dyn std::error::Error>> {
    let options = RunOptions { chunk_bytes: 64 << 10, ..RunOptions::deterministic() };
    let mut run = steps.step(0, files, || Ok(store.begin_run(&record(n), options)?))?;
    let start = i64::try_from(n)? * RUN_TICKS;
    let tracks = steps.step(1, files, || {
        let rate = Rate::new(exact_units::Magnitude::pow10(9));
        run.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "host".into())?)?;
        let mut tracks = Vec::new();
        for (number, lane) in (1..).zip(n * TRACKS..(n + 1) * TRACKS) {
            let mut events = run.add_events_track(&track(number, lane % LANES))?;
            for at in (start..start + ITEMS).map(Tick) {
                events.push(at, at, 0, &[7; 32])?;
            }
            tracks.push(events.id());
        }
        Ok(tracks)
    })?;
    let id = run.id();
    steps.step(2, files, || Ok(run.close(CloseAs::Closed)?))?;
    let span = TickSpan::new(Tick(start), Tick(start + RUN_TICKS - 100)).ok_or("a run has ticks")?;
    let range = ClockSpan { clock: ClockKey(1), span };
    steps.step(3, files, || Ok(store.put(id, &tracks, Some(range), Aborted::Refuse)?))?;
    steps.step(4, files, || {
        std::hint::black_box(store.timeline()?.tracks().count());
        Ok(())
    })
}

/// Write the project in `scratch` and print the table.
pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let counts: Vec<u64> = match std::env::var("RUNS") {
        Ok(runs) => runs.split(',').map(str::parse).collect::<Result<_, _>>()?,
        Err(_) => RUNS.to_vec(),
    };
    let dir = tempfile::tempdir_in(Path::new(scratch))?;
    let files = Arc::new(NotedFiles::of_writer());
    let options = StoreOptions { files: Arc::clone(&files) as _, ..StoreOptions::deterministic() };
    let store = Arc::new(Store::open(&dir.path().join("rounds.wwt"), options)?);
    println!("a round at so many runs, ms and KB read, the mean of {MEAN}:");
    println!("| runs | {} | round |", STEPS.join(" | "));
    println!("|---|{}---|", "---|".repeat(STEPS.len()));
    let mut n = 0;
    for count in counts {
        let mut steps = Steps::default();
        while n < count {
            if n + MEAN == count {
                steps = Steps::default();
            }
            round(&store, &files, n, &mut steps)?;
            n += 1;
        }
        let cell =
            |time: Duration, bytes: u64| format!("{:.2} ms, {:.1} KB", ms(time) / MEAN as f64, Bytes::new(bytes / MEAN).get() as f64 / 1e3);
        let cells: Vec<String> = steps.0.iter().map(|(time, bytes)| cell(*time, *bytes)).collect();
        // the timeline is no part of it: a service that draws nothing asks for none
        let of_round = steps.0.iter().take(4).fold((Duration::ZERO, 0), |(t, b), (time, bytes)| (t + *time, b + bytes));
        println!("| {count} | {} | {} |", cells.join(" | "), cell(of_round.0, of_round.1));
    }
    Ok(())
}
