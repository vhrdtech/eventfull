//! Inputs read through a run's writer (CORE-87): items by ordinal from a source written in the same process, with
//! the run's lineage kept and without, read 64 items at a time. Swept over the source's chunk size (16, 64, 1024, 4096
//! items) and length (32 Ki, 128 Ki, 512 Ki items; `N=` sets the largest), from a live source (it pushes a batch, the
//! reader reads it) and a sealed one (written whole first). A read with the lineage kept folds the range hash only when
//! a checkpoint is due, over the unit hashes the source stated at seal, in memory; without it, it folds nothing. Per
//! item read must stay flat as the source grows.

use std::time::Instant;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{ChunkCache, CloseAs, InputOptions, LineageOptions, OpenFiles, ProjectFile, ProjectOptions, RunOptions, RunWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_version::{FullVersionOwned, VersionOwned};

use crate::relations::def;

const N: usize = 512 * 1024;
/// Items the reader asks for per read; the source pushes as many per step.
const BATCH: usize = 64;
const CHUNKS: [u32; 4] = [16, 64, 1024, 4096];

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
        covers_parts: Vec::new(),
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

/// ns per item read, from a source of `n` items in chunks of `chunk`, `live` or written first, with `lineage`.
fn one(
    scratch: &std::path::Path,
    (n, chunk, live): (usize, u32, bool),
    lineage: Option<LineageOptions>,
    tag: &str,
) -> Result<f64, Box<dyn std::error::Error>> {
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk;
    o.window = 0;
    let dir = tempfile::tempdir_in(scratch)?;
    let project = ProjectFile::create(&crate::run_file::project_path(dir.path()), ProjectOptions::deterministic())?;
    let mut src = RunWriter::begin_in(&project, &record(&format!("src-{tag}")), o.clone())?;
    src.add_clock(&host()?)?;
    let src_def = def(1, "src", vec![]);
    let id = eventfull_store::describe::track_def_id(&src_def);
    let mut h = src.add_events_track(&src_def)?;
    o.lineage = lineage;
    let mut w = RunWriter::begin_in(&project, &record(&format!("dst-{tag}")), o)?;
    w.add_clock(&host()?)?;
    let cache = ChunkCache::new(256 << 20, OpenFiles::new(std::num::NonZeroUsize::new(64).ok_or("64")?));
    let mut input = w.open_input(&src.input_source(), id, InputOptions::default(), &cache)?;
    let mut read = 0usize;
    let mut busy = std::time::Duration::ZERO;
    if !live {
        for i in 0..n {
            h.push(Tick((i as u64).cast_signed()), Tick((i as u64).cast_signed()), 0, &[])?;
        }
        h.seal()?;
    }
    for step in 0..n.div_ceil(BATCH) {
        if live {
            for i in step * BATCH..((step + 1) * BATCH).min(n) {
                h.push(Tick((i as u64).cast_signed()), Tick((i as u64).cast_signed()), 0, &[])?;
            }
        }
        let t = Instant::now();
        read += input.read(BATCH)?.len();
        busy += t.elapsed();
    }
    assert_eq!(read, n, "every item read");
    drop((h, input));
    w.close(CloseAs::Closed)?;
    src.close(CloseAs::Closed)?;
    drop((w, src));
    project.close()?;
    Ok(busy.as_nanos() as f64 / n as f64)
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let largest = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
    let dir = tempfile::tempdir_in(scratch)?;
    println!("inputs: ns per item read, {BATCH} at a time | chunk | items | live off/on | sealed off/on");
    for chunk in CHUNKS {
        for n in [largest / 16, largest / 4, largest] {
            let mut cols = Vec::new();
            for live in [true, false] {
                for lineage in [None, Some(LineageOptions::deterministic())] {
                    let tag = format!("{chunk}-{n}-{live}-{}", lineage.is_some());
                    cols.push(one(dir.path(), (n, chunk, live), lineage, &tag)?);
                }
            }
            println!("inputs | {chunk} | {n} | {:.0} / {:.0} | {:.0} / {:.0}", cols[0], cols[1], cols[2], cols[3]);
        }
    }
    Ok(())
}
