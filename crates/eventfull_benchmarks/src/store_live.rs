//! Store writers with a reader beside them: does a reader at frame rate slow the writers, and how long does the
//! reader wait for them?
//!
//! N worker threads each append bursty items to their own events track of one `RunWriter`, through the track's
//! handle (reorder window 64, chunk 4096), in a scratch folder. Beside them a reader thread takes a snapshot of the
//! live run and reads the newest 2000 items of every track: not at all, every 16 ms (a widget frame), or back to
//! back. The snapshot takes the tracks no writer holds without waiting and the busy ones last
//! (`LiveRun::snapshot_ready`); the reader times each wait for a busy track. Append time per item and its tail are
//! compared with the reader's longest wait: a seal writes its chunk under the shared chain's lock, outside the track's,
//! so the reader's wait is bounded by the open-chunk lock, not by a seal.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_store::{ChunkCache, CloseAs, EventsWriter, OpenFiles, RunOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data;

/// Items each writer appends.
const ITEMS: usize = 1_000_000;
/// Items a frame reads of each track, the newest.
const FRAME_ITEMS: i64 = 2000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Reader {
    None,
    Frame,
    Hammer,
}

/// What one run measured.
struct Measured {
    /// ns per item, over all writers
    per_item: f64,
    push_p99: Duration,
    push_max: Duration,
    frames: u64,
    /// Snapshots that found a track busy, the 99th percentile and the longest wait for one
    busy: u64,
    wait_p99: Duration,
    wait_max: Duration,
    /// The longest time per track a snapshot of the tracks no writer held took: the reader's own share
    ready_max: Duration,
}

/// Events track `n` of a bench run: instants of input `n` on clock 1.
pub(crate) fn events_def(n: u32) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(n),
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("rx")]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: format!("{n}") }],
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

fn make_run(
    dir: &std::path::Path,
    seed: u64,
    writers: u32,
    window: u32,
) -> Result<(eventfull_store::RunFile, Vec<EventsWriter>), Box<dyn std::error::Error>> {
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
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    o.window = window;
    let mut w = crate::run_file::create(dir, &run, o)?;
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let mut handles = Vec::new();
    for n in 1..=writers {
        handles.push(w.add_events_track(&events_def(n))?);
    }
    Ok((w, handles))
}

/// Append `arrivals` on each of `writers` tracks from its own thread with `reader` beside them.
fn one(dir: &std::path::Path, arrivals: &Arc<Vec<i64>>, writers: u32, reader: Reader) -> Result<Measured, Box<dyn std::error::Error>> {
    let (w, handles) = make_run(dir, u64::from(writers), writers, 64)?;
    let live = w.live();
    let newest = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let cache = ChunkCache::new(64 << 20, OpenFiles::new(std::num::NonZeroUsize::new(16).ok_or("16")?));
    let reading = {
        let (live, newest, stop) = (Arc::clone(&live), Arc::clone(&newest), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut frames = 0u64;
            let mut waits = Vec::new();
            let mut ready = Vec::new();
            while reader != Reader::None && !stop.load(Ordering::Relaxed) {
                let t0 = Instant::now();
                let (mut snap, waiting) = live.snapshot_ready();
                ready.push(t0.elapsed().as_nanos() as u64 / (snap.tracks.len() as u64).max(1));
                for t in waiting {
                    let t0 = Instant::now();
                    snap.tracks.insert(t.id, t.snapshot());
                    waits.push(t0.elapsed().as_nanos() as u64);
                }
                let end = (newest.load(Ordering::Relaxed)).cast_signed();
                if let Some(span) = TickSpan::new(Tick(end - FRAME_ITEMS), Tick(end + 1)) {
                    for t in snap.tracks.values() {
                        std::hint::black_box(t.items(Some(span), &cache).map(|r| r.items.len()).unwrap_or(0));
                    }
                }
                frames += 1;
                if reader == Reader::Frame {
                    std::thread::sleep(Duration::from_millis(16));
                }
            }
            (frames, waits, ready)
        })
    };
    let start = Instant::now();
    let threads: Vec<_> = handles
        .into_iter()
        .map(|mut h| {
            let (arrivals, newest) = (Arc::clone(arrivals), Arc::clone(&newest));
            std::thread::spawn(move || -> Result<Vec<u64>, eventfull_store::StoreError> {
                let mut lat = Vec::with_capacity(arrivals.len());
                for &x in arrivals.iter() {
                    let t1 = Instant::now();
                    // late items go to the backfill run like any other
                    h.push(Tick(x), Tick(x), 0, &[0u8; 8])?;
                    lat.push(t1.elapsed().as_nanos() as u64);
                    newest.fetch_max(x.max(0) as u64, Ordering::Relaxed);
                }
                Ok(lat)
            })
        })
        .collect();
    let mut lat = Vec::new();
    for t in threads {
        lat.extend(t.join().map_err(|_e| "a writer panicked")??);
    }
    let per_item = start.elapsed().as_nanos() as f64 / lat.len() as f64;
    stop.store(true, Ordering::Relaxed);
    let (frames, mut waits, mut ready) = reading.join().map_err(|_e| "the reader panicked")?;
    ready.sort_unstable();
    let ready_max = Duration::from_nanos(ready.last().copied().unwrap_or(0));
    waits.sort_unstable();
    let busy = waits.len() as u64;
    let wait_p99 = Duration::from_nanos(waits.get(waits.len() * 99 / 100).copied().unwrap_or(0));
    let wait_max = Duration::from_nanos(waits.last().copied().unwrap_or(0));
    w.close(CloseAs::Closed)?;
    lat.sort_unstable();
    let push_p99 = Duration::from_nanos(lat.get(lat.len() * 99 / 100).copied().unwrap_or(0));
    let push_max = Duration::from_nanos(lat.last().copied().unwrap_or(0));
    Ok(Measured {
        per_item,
        push_p99,
        push_max,
        frames,
        busy,
        wait_p99,
        wait_max,
        ready_max,
    })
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
    let arrivals = Arc::new(arrivals);
    println!("== store live append, {ITEMS} items per writer, chunk 4096, window 64, a reader beside the writers");
    for writers in [1, 4, 16] {
        for reader in [Reader::None, Reader::Frame, Reader::Hammer] {
            let dir = tempfile::tempdir_in(scratch)?;
            let m = one(dir.path(), &arrivals, writers, reader)?;
            println!(
                "writers {writers:>2} reader {reader:<7?} append {:6.1} ns/item, p99 {:>6} ns, max {:>9} ns; frames {:>6}, busy tracks {:>6}, wait p99 {:>6} ns, max {:>7} ns; free track max {:>7} ns",
                m.per_item,
                m.push_p99.as_nanos(),
                m.push_max.as_nanos(),
                m.frames,
                m.busy,
                m.wait_p99.as_nanos(),
                m.wait_max.as_nanos(),
                m.ready_max.as_nanos()
            );
        }
    }
    windows(scratch, &arrivals)
}

/// One writer, no reader: the reorder window's cases. W = 0 on items in order, W = 64 on the little disorder above,
/// steady disorder of up to 2048 places at W = 64 (most of it late) and at W = 4096 (none late), and the late path:
/// every 50th item starts a second before the newest, so it goes to the backfill run. Then the
/// cost of a snapshot of the track and its `stable_items()`.
fn windows(scratch: &str, disordered: &[i64]) -> Result<(), Box<dyn std::error::Error>> {
    println!("== reorder window, one writer, no reader");
    let mut sorted = disordered.to_vec();
    sorted.sort_unstable();
    // steady disorder up to 2048 places: each block of 2048 arrives reversed
    let blocks: Vec<i64> = sorted.chunks(2048).flat_map(|b| b.iter().rev().copied()).collect();
    let late: Vec<i64> = sorted.iter().enumerate().map(|(i, x)| if i % 50 == 49 { x - 1_000_000_000 } else { *x }).collect();
    let cases: [(&str, u32, &[i64]); 7] = [
        ("in order", 0, &sorted),
        ("in order", 64, &sorted),
        ("disorder", 64, disordered),
        ("2 % late", 0, &late),
        ("2 % late", 64, &late),
        ("2048 back", 64, &blocks),
        ("2048 back", 4096, &blocks),
    ];
    for (name, window, arrivals) in cases {
        let dir = tempfile::tempdir_in(scratch)?;
        let (w, mut handles) = make_run(dir.path(), 100 + u64::from(window), 1, window)?;
        let mut h = handles.pop().ok_or("one track")?;
        let mut lat = Vec::with_capacity(arrivals.len());
        let start = Instant::now();
        for &x in arrivals {
            let t1 = Instant::now();
            h.push(Tick(x), Tick(x), 0, &[0u8; 8])?;
            lat.push(t1.elapsed().as_nanos() as u64);
        }
        let per_item = start.elapsed().as_nanos() as f64 / lat.len() as f64;
        let live = h.live();
        let calls = 10_000u32;
        let t0 = Instant::now();
        let mut stable = 0u64;
        for _ in 0..calls {
            stable = std::hint::black_box(live.snapshot().stable_items());
        }
        let stable_ns = t0.elapsed().as_nanos() as f64 / f64::from(calls);
        let late_items = live.late_items();
        drop(h);
        w.close(CloseAs::Closed)?;
        lat.sort_unstable();
        let p99_ns = lat.get(lat.len() * 99 / 100).copied().unwrap_or(0);
        println!(
            "{name} W {window:>4}: append {per_item:6.1} ns/item, p99 {p99_ns:>6} ns; late {late_items:>6}; snapshot + stable_items {stable_ns:7.1} ns ({stable} stable)"
        );
    }
    Ok(())
}
