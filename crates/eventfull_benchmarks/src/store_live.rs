//! A store writer with a reader beside it: does a reader at frame rate slow the writer?
//!
//! The writer appends bursty items to one events track of a `ResultWriter` (reorder window 64, chunk 4096) in a
//! scratch folder. Beside it a reader thread takes a snapshot of the live result and reads the newest 2000 items:
//! not at all, every 16 ms (a widget frame), or back to back. Append time per item and its tail are compared.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{ChunkCache, OpenFiles, ResultOptions, ResultWriter};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data;

const ITEMS: usize = 4_000_000;
/// Items a frame reads, the newest.
const FRAME_ITEMS: i64 = 2000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Reader {
    None,
    Frame,
    Hammer,
}

fn result(dir: &std::path::Path, seed: u64) -> Result<ResultWriter, Box<dyn std::error::Error>> {
    let run = RunRecordOwned {
        producer: ProducerOwned {
            id: "bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
    };
    let mut o = ResultOptions::deterministic();
    o.chunk_items = 4096;
    let mut w = ResultWriter::create(dir, &run, o)?;
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    w.add_events_track(&TrackDefOwned {
        number: UNib32(1),
        key: ww_tape::track_key(0xbe7c, &[1]),
        clock: UNib32(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
        api: FullVersionOwned::new("bench".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(1)],
        item: None,
        label: "rx".into(),
        sticky: false,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
    })?;
    Ok(w)
}

/// Append every arrival with `reader` running beside; ns per item, p99 and max append ns, frames read.
fn one(dir: &std::path::Path, arrivals: &[i64], reader: Reader, seed: u64) -> Result<(f64, u64, u64, u64), Box<dyn std::error::Error>> {
    let mut w = result(dir, seed)?;
    let live = w.live();
    let newest = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let frames = Arc::new(AtomicU64::new(0));
    let cache = ChunkCache::new(64 << 20, OpenFiles::new(std::num::NonZeroUsize::new(16).ok_or("16")?));
    let t = {
        let (live, newest, stop, frames) = (Arc::clone(&live), Arc::clone(&newest), Arc::clone(&stop), Arc::clone(&frames));
        std::thread::spawn(move || {
            while reader != Reader::None && !stop.load(Ordering::Relaxed) {
                let snap = live.snapshot();
                let end = newest.load(Ordering::Relaxed) as i64;
                if let (Some(t), Some(span)) = (snap.tracks.values().next(), TickSpan::new(Tick(end - FRAME_ITEMS), Tick(end + 1))) {
                    std::hint::black_box(t.items(Some(span), &cache).map(|r| r.items.len()).unwrap_or(0));
                }
                frames.fetch_add(1, Ordering::Relaxed);
                if reader == Reader::Frame {
                    std::thread::sleep(Duration::from_millis(16));
                }
            }
        })
    };
    let mut lat = Vec::with_capacity(arrivals.len());
    let start = Instant::now();
    for &x in arrivals {
        let t1 = Instant::now();
        // late items go to the backfill result like any other
        w.push(1, Tick(x), Tick(x), 0, &[0u8; 8])?;
        lat.push(t1.elapsed().as_nanos() as u64);
        newest.fetch_max(x.max(0) as u64, Ordering::Relaxed);
    }
    let per = start.elapsed().as_nanos() as f64 / arrivals.len() as f64;
    stop.store(true, Ordering::Relaxed);
    t.join().map_err(|_e| "the reader panicked")?;
    w.finish()?;
    lat.sort_unstable();
    let p99 = lat[lat.len() * 99 / 100];
    let max = lat.last().copied().unwrap_or(0);
    Ok((per, p99, max, frames.load(Ordering::Relaxed)))
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut arrivals = data::bursty(ITEMS, false).starts;
    // the reorder window sees a little disorder, as from a merged log
    let mut rng = data::Rng::new(7);
    for i in (1..arrivals.len()).step_by(97) {
        if rng.next_u64().is_multiple_of(2) {
            arrivals.swap(i - 1, i);
        }
    }
    println!("== store live append, {ITEMS} items, chunk 4096, window 64, a reader beside the writer");
    for (k, reader) in [Reader::None, Reader::Frame, Reader::Hammer].into_iter().enumerate() {
        let dir = tempfile::tempdir_in(scratch)?;
        let (per, p99, max, frames) = one(dir.path(), &arrivals, reader, k as u64)?;
        println!("reader {reader:<7?} append {per:6.1} ns/item, p99 {p99:>6} ns, max {max:>9} ns, frames read {frames}");
    }
    Ok(())
}
