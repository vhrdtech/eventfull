//! Inputs read through a run's writer (CORE-87): items by ordinal from a source written in the same process, with
//! the run's lineage kept and without, `N` items (`N=` sets the count, 2 M by default), chunk 4096, window 0. The
//! source pushes a batch, the reader reads it: the cost of the lineage per item read and per source chunk, which is
//! the fold of its range hash. The fold opens the source's piece again for each read that completes a chunk, until
//! ww_tape hands out a chunk's unit hash with its place.

use std::time::Instant;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{ChunkCache, InputOptions, LineageOptions, OpenFiles, RunOptions, RunWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_version::{FullVersionOwned, VersionOwned};

use crate::relations::def;

const N: usize = 2_000_000;
/// Items the source pushes, and the reader reads, per step.
const BATCH: usize = 1024;
const CHUNK: u32 = 4096;

fn record(seed: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: seed.into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
    }
}

fn host() -> Result<Clock, Box<dyn std::error::Error>> {
    Ok(Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)
}

/// ns per item read and the checkpoints written, with `lineage`.
fn one(scratch: &std::path::Path, n: usize, lineage: Option<LineageOptions>, tag: &str) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let mut o = RunOptions::deterministic();
    o.chunk_items = CHUNK;
    o.window = 0;
    let mut src = RunWriter::create(scratch, &record(&format!("src-{tag}")), o.clone())?;
    src.add_clock(&host()?)?;
    let src_def = def(1, "src", vec![]);
    let id = eventfull_store::describe::track_def_id(&src_def);
    let mut h = src.add_events_track(&src_def)?;
    o.lineage = lineage;
    let mut w = RunWriter::create(scratch, &record(&format!("dst-{tag}")), o)?;
    w.add_clock(&host()?)?;
    let cache = ChunkCache::new(256 << 20, OpenFiles::new(std::num::NonZeroUsize::new(64).ok_or("64")?));
    let mut input = w.open_input(&src.input_source(), id, InputOptions::default(), &cache)?;
    let mut read = 0usize;
    let mut busy = std::time::Duration::ZERO;
    for step in 0..n.div_ceil(BATCH) {
        for i in step * BATCH..((step + 1) * BATCH).min(n) {
            h.push(Tick(i as i64), Tick(i as i64), 0, &[])?;
        }
        let t = Instant::now();
        read += input.read(BATCH)?.len();
        busy += t.elapsed();
    }
    drop(h);
    src.finish()?;
    let t = Instant::now();
    while let got = input.read(BATCH)?.len()
        && got > 0
    {
        read += got;
    }
    busy += t.elapsed();
    assert_eq!(read, n, "every item read");
    drop(input);
    let done = w.finish()?;
    let checkpoint_bytes: u64 = done.events.iter().map(|p| p.piece.len).sum();
    Ok((busy.as_nanos() as f64 / n as f64, checkpoint_bytes as f64))
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
    let dir = tempfile::tempdir_in(scratch)?;
    let chunks = n.div_ceil(CHUNK as usize) as f64;
    let (off, off_bytes) = one(dir.path(), n, None, "off")?;
    let (on, on_bytes) = one(dir.path(), n, Some(LineageOptions::deterministic()), "on")?;
    println!(
        "inputs {n} items, batch {BATCH}, chunk {CHUNK}: read {off:.1} ns/item without lineage, {on:.1} with \
         ({:.1} µs per source chunk folded); run files {off_bytes:.0} B against {on_bytes:.0} B",
        (on - off) * n as f64 / chunks / 1e3
    );
    Ok(())
}
