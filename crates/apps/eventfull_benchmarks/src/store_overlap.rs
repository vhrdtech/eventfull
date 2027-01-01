//! Timeline reads of a run whose backfill run's chunks overlap deeply: what a read costs per item, how often it
//! decodes a chunk again, and how much it holds, by read budget, against the same run straightened.
//!
//! One events track of `ON_TIME` items rising over the whole range, then `late` items late by any amount, spread
//! over all of it: each backfill chunk (4096 items) spans nearly the whole range, so a tick is under about
//! `late / 4096` chunks. Each case reads everything and a small range in the middle through a [Cursor] of a store
//! opened with that `read_alloc_bytes_max`.

use std::num::NonZeroUsize;
use std::time::Instant;

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{CloseAs, Cursor, ReadStats, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data;

/// Items of the run's own, one every 100 ticks.
pub(crate) const ON_TIME: i64 = 1_000_000;
/// Ticks a small-range read covers.
const SMALL_RANGE: i64 = 10_000;

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

pub(crate) fn track() -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("rx")]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("bench".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(1)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: "rx".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

pub(crate) fn open(root: &std::path::Path, read_alloc_bytes_max: usize) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(
        &crate::run_file::project_path(root),
        StoreOptions { read_alloc_bytes_max, ..StoreOptions::deterministic() },
    )?)
}

/// Write the run with `late` late items into `root`, finished and current; returns its id.
pub(crate) fn write(root: &std::path::Path, late: usize) -> Result<eventfull_core::RunId, Box<dyn std::error::Error>> {
    let store = open(root, eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT)?;
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    let mut w = store.begin_run(&record(), o)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut h = w.add_events_track(&track())?;
    for s in 0..ON_TIME {
        h.push(Tick(s * 100), Tick(s * 100), 0, &[0u8; 8])?;
    }
    let mut rng = data::Rng::new(11);
    for _ in 0..late {
        let s = (rng.next_u64() % (ON_TIME as u64 * 100)).cast_signed();
        h.push(Tick(s), Tick(s), 0, &[1u8; 8])?;
    }
    drop(h);
    let main = w.id();
    w.close(CloseAs::Closed)?;
    store.set_current(main)?;
    store.close()?;
    Ok(main)
}

/// Read `cursor` to its end: (items, ns per item, what it decoded).
fn drain(mut cursor: Cursor) -> Result<(u64, f64, ReadStats), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let step = NonZeroUsize::new(4096).ok_or("4096")?;
    let mut n = 0u64;
    while let Some(b) = cursor.next_batch(step)? {
        n += b.items.len() as u64;
        std::hint::black_box(&b);
    }
    let ns = t0.elapsed().as_nanos() as f64 / n.max(1) as f64;
    Ok((n, ns, cursor.stats()))
}

fn row(name: &str, budget: usize, root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let store = open(root, budget)?;
    let timeline = store.timeline()?;
    let track = timeline.track(eventfull_store::describe::track_def_id(&track()))?;
    let depth = track.overlap_depth();
    let (n, ns, s) = drain(track.cursor(None)?)?;
    let mid = ON_TIME * 50;
    let small = TickSpan::new(Tick(mid), Tick(mid + SMALL_RANGE)).ok_or("range")?;
    let (sn, sns, ss) = drain(track.cursor(Some(small))?)?;
    println!(
        "{name:<12} budget {:>4} MiB depth {depth:>4}: all {n:>8} items {ns:6.1} ns/item, {:>6} decodes ({:.4}/item), held max {:>6} KiB; small {sn:>4} items {sns:8.1} ns/item, {:>5} decodes, {:>6} items decoded, {:>6} KiB read, {:>6} KiB decompressed",
        budget >> 20,
        s.chunk_decodes,
        s.chunk_decodes as f64 / n.max(1) as f64,
        s.bytes_held_max >> 10,
        ss.chunk_decodes,
        ss.items_decoded,
        ss.bytes_read >> 10,
        ss.bytes_decompressed >> 10,
    );
    Ok(())
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("== store overlap read, {ON_TIME} items of the run's own, late items over all of it, chunk 4096");
    for late in [0usize, 100_000, 1_000_000] {
        let dir = tempfile::tempdir_in(scratch)?;
        let main = write(dir.path(), late)?;
        for budget in [eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT, 4 << 20] {
            row(&format!("late {late}"), budget, dir.path())?;
        }
        if late > 0 {
            let store = open(dir.path(), eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT)?;
            let s = store.straighten(main)?.ok_or("a backfill run")?;
            store.set_current(s.run)?;
            store.close()?;
            row(&format!("straight {late}"), eventfull_store::READ_ALLOC_BYTES_MAX_DEFAULT, dir.path())?;
        }
    }
    Ok(())
}
