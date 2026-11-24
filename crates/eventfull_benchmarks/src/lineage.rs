//! A run's lineage read back (CORE-87). `context_at` and `read_by` per call with a run root of 1, 100 and 1000 runs:
//! each call learns the runs the journal names once, again only on a change of it. Then `verify_lineage` of a run
//! that read a whole source of 1 Mi items (`N=` sets the count) in chunks of 16, 64 and 1024 items, a checkpoint per
//! 64 chunks (at least 1024 items: 1024 checkpoints in chunks of 16): ns per source item with the overview (a fold
//! over the unit hashes the source's index states) and strict (each source piece verified whole first). Per item
//! must stay flat as the source grows.

use std::hint::black_box;
use std::time::Instant;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_store::{
    ChunkCache, ChunkChecks, CloseAs, InputOptions, LineageCheck, LineageOptions, OpenFiles, RunOptions, Store, StoreOptions, StoreRoots,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_tape::{RelationDefOwned, RelationIndex, RelationTarget, RelationValues};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::relations::def;

const N: usize = 1 << 20;
const RUNS: [usize; 3] = [1, 100, 1000];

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

fn store(root: &std::path::Path, session: u64) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(
        StoreRoots::one(root),
        StoreOptions { session: Some(session), ..StoreOptions::deterministic() },
    )?)
}

/// Best of three, ns per call.
fn ns_per(iters: usize, mut f: impl FnMut() -> Result<usize, Box<dyn std::error::Error>>) -> Result<f64, Box<dyn std::error::Error>> {
    let mut best = f64::MAX;
    for _ in 0..3 {
        let t = Instant::now();
        for _ in 0..iters {
            black_box(f()?);
        }
        best = best.min(t.elapsed().as_nanos() as f64 / iters as f64);
    }
    Ok(best)
}

/// A root of `runs` runs: a state run, a run whose track names it by a context relation, the rest empty. The context
/// run and its track.
fn context_root(root: &std::path::Path, runs: usize) -> Result<(RunId, TrackId), Box<dyn std::error::Error>> {
    let s = store(root, 1)?;
    let mut state = s.begin_run(&record("state"), RunOptions::deterministic())?;
    state.add_clock(&host()?)?;
    let state_def = ww_tape::TrackDefOwned { repeat: ww_tape::TrackRepeat::STATE, ..def(2, "mode", vec![]) };
    let mut h = state.add_events_track(&state_def)?;
    h.push(Tick(10), Tick(10), 0, b"idle")?;
    drop(h);
    let state_id = state.id();
    state.close(CloseAs::Closed)?;
    let target = RelationTarget {
        run: eventfull_store::read::target_run(state_id),
        track: ww_tape::TrackId::new(eventfull_store::describe::track_def_id(&state_def).0),
    };
    let context = RelationDefOwned {
        name: "context.mode".into(),
        target: Some(target),
        values: RelationValues::None,
        monotone: false,
        index: RelationIndex::None,
    };
    let mut w = s.begin_run(&record("context"), RunOptions::deterministic())?;
    w.add_clock(&host()?)?;
    let track_def = def(1, "rx", vec![context]);
    let mut h = w.add_events_track(&track_def)?;
    h.push(Tick(60), Tick(60), 0, b"x")?;
    drop(h);
    let id = w.id();
    w.close(CloseAs::Closed)?;
    for i in 2..runs {
        let mut e = s.begin_run(&record(&format!("empty-{i}")), RunOptions::deterministic())?;
        e.add_clock(&host()?)?;
        e.close(CloseAs::Closed)?;
    }
    s.close()?;
    Ok((id, eventfull_store::describe::track_def_id(&track_def)))
}

fn context(scratch: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    println!("lineage: ns per call | runs in the root | context_at | read_by");
    for runs in RUNS {
        let dir = tempfile::tempdir_in(scratch)?;
        let (id, track) = context_root(dir.path(), runs)?;
        let s = store(dir.path(), 2)?;
        let context_at = ns_per(200, || Ok(s.context_at(id, track, Tick(60))?.len()))?;
        let read_by = ns_per(200, || Ok(s.read_by(id, track)?.runs.len()))?;
        println!("lineage | {runs} | {context_at:.0} | {read_by:.0}");
    }
    Ok(())
}

/// The run that read a whole source of `n` items in chunks of `chunk`, a checkpoint per 64 chunks.
fn verify_root(root: &std::path::Path, n: usize, chunk: u32) -> Result<RunId, Box<dyn std::error::Error>> {
    let s = store(root, 1)?;
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk;
    o.window = 0;
    let mut src = s.begin_run(&record("src"), o.clone())?;
    src.add_clock(&host()?)?;
    let src_def = def(1, "src", vec![]);
    let mut h = src.add_events_track(&src_def)?;
    o.lineage = Some(LineageOptions::deterministic());
    let mut w = s.begin_run(&record("dst"), o)?;
    w.add_clock(&host()?)?;
    let cache = ChunkCache::new(256 << 20, OpenFiles::new(std::num::NonZeroUsize::new(64).ok_or("64")?));
    let mut input = w.open_input(
        &src.input_source(),
        eventfull_store::describe::track_def_id(&src_def),
        InputOptions::default(),
        &cache,
    )?;
    for i in 0..n {
        h.push(Tick((i as u64).cast_signed()), Tick((i as u64).cast_signed()), 0, &[])?;
    }
    drop(h);
    src.close(CloseAs::Closed)?;
    let mut read = 0;
    loop {
        let got = input.read(4096)?.len();
        if got == 0 {
            break;
        }
        read += got;
    }
    assert_eq!(read, n, "every item read");
    drop(input);
    let id = w.id();
    w.close(CloseAs::Closed)?;
    s.close()?;
    Ok(id)
}

fn verify(scratch: &std::path::Path, n: usize) -> Result<(), Box<dyn std::error::Error>> {
    println!("lineage: verify_lineage, ns per source item | chunk | items | overview | strict");
    for chunk in [16, 64, 1024] {
        let dir = tempfile::tempdir_in(scratch)?;
        let id = verify_root(dir.path(), n, chunk)?;
        let s = store(dir.path(), 2)?;
        let mut per_item = Vec::new();
        for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
            let spans = || match s.verify_lineage(id, checks)? {
                LineageCheck::Checked { readers, .. } => Ok(readers.iter().map(|r| r.spans.len()).sum()),
                other => Err(format!("not checked: {other:?}").into()),
            };
            per_item.push(ns_per(1, spans)? / n as f64);
        }
        println!("lineage | {chunk} | {n} | {:.1} | {:.1}", per_item[0], per_item[1]);
    }
    Ok(())
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
    let scratch = std::path::Path::new(scratch);
    context(scratch)?;
    verify(scratch, n)
}
