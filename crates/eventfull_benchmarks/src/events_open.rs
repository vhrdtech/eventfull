//! `events-open [SCRATCH]`: what the first look at a long events track costs when its chain holds about a million
//! chunks, as 1 TB of 1 MiB chunks would (TL-98).
//!
//! One events track in a project file of its own, chunks of 4 items (`CHUNKS=` of them, default 1 Mi), instants a
//! microsecond apart. The chain's cost at open grows with its entries, not its bytes, so tiny chunks stand in for
//! large ones. Then the medians of [REPS] fresh readers, warm and cold (the project's pages dropped before each
//! reader, see `cold.rs`): the open, the track's `event_reads`, and its first reads: a `get`, a `count` of the whole
//! track and the segments of a zoomed-out lane (about 1600 over the track).

use std::time::Instant;

use eventfull_core::{Ends, EventsDef};
use eventfull_store::{CloseAs, RunOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;

use crate::series_ingest::record;

/// Items a chunk holds.
const CHUNK_ITEMS: u32 = 4;
/// Fresh readers each case times.
const REPS: usize = 5;
/// Segments a zoomed-out lane asks for, about.
const SEGMENTS: u64 = 1600;
/// Ticks between items.
const STEP: i64 = 1000;

/// Milliseconds since `t`.
fn since_ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let chunks: u64 = match std::env::var("CHUNKS") {
        Ok(v) => v.parse()?,
        Err(_) => 1 << 20,
    };
    let dir = tempfile::tempdir_in(scratch)?;
    let d = crate::event_reads::def(1, "events-open", EventsDef { ends: Ends::Instants, flags: true });
    let id = eventfull_store::describe::track_def_id(&d);
    let mut o = RunOptions::deterministic();
    o.chunk_items = CHUNK_ITEMS;
    let mut w = crate::run_file::create(dir.path(), &record(5), o)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut h = w.add_events_track(&d)?;
    let items = chunks * u64::from(CHUNK_ITEMS);
    let written = Instant::now();
    for i in 0..items {
        let t = Tick(i64::try_from(i)? * STEP);
        h.push(t, t, 0, &[])?;
    }
    drop(h);
    let done = w.close(CloseAs::Closed)?;
    let write_s = written.elapsed().as_secs_f64();
    let span = TickSpan::new(Tick(0), Tick(i64::try_from(items)? * STEP)).ok_or("a span")?;
    let window = items * STEP as u64 / SEGMENTS;
    let open = || crate::run_file::open(dir.path(), done.id).expect("the run opens");
    // one look: each step's time, the open first
    let look = |cold: bool| -> [f64; 5] {
        if cold {
            crate::cold::drop_cache(dir.path()).expect("page cache dropped");
        }
        let (mut ms, t) = ([0.0; 5], Instant::now());
        let r = open();
        ms[0] = since_ms(t);
        let t = Instant::now();
        let reads = r.events.event_reads(id).expect("reads");
        ms[1] = since_ms(t);
        let t = Instant::now();
        reads.get(items / 2).expect("get");
        ms[2] = since_ms(t);
        let t = Instant::now();
        reads.count(span).expect("count");
        ms[3] = since_ms(t);
        let t = Instant::now();
        let n = reads.segments(span, window).expect("segments").count();
        std::hint::black_box(n);
        ms[4] = since_ms(t);
        ms
    };
    println!(
        "== events-open: {chunks} chunks of {CHUNK_ITEMS} items, {:.2} GiB on disk (written in {write_s:.1} s)",
        crate::store_open::bytes_on_disk(&crate::run_file::project_path(dir.path()))? as f64 / f64::from(1 << 30),
    );
    for (label, cold) in [("warm", false), ("cold", true)] {
        let runs: Vec<[f64; 5]> = (0..REPS).map(|_| look(cold)).collect();
        let step = |k: usize| {
            let mut v: Vec<f64> = runs.iter().map(|r| r[k]).collect();
            v.sort_by(f64::total_cmp);
            v[REPS / 2]
        };
        let m: Vec<f64> = (0..5).map(step).collect();
        println!(
            "{label}: open {:8.1} ms   event_reads {:8.1} ms   get {:8.3} ms   count {:8.3} ms   segments {:8.1} ms   first look {:.1} ms",
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m.iter().sum::<f64>()
        );
    }
    Ok(())
}
