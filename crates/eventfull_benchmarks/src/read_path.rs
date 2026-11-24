//! The store's read path, timed: what a widget pays per frame to read a live run, and what a timeline read pays per
//! item.
//!
//! - newest: reads of the newest 2000 items of a track from a new snapshot per frame, through
//!   `TrackSnapshot::items` and through `TrackSnapshot::reads`, split into the open chunk's items and sealed ones.
//! - sealed 20: a read of 20 sealed items from a new snapshot per frame at 16 KiB, 140 KiB and 1 MiB chunks.
//! - iter past budget: `EventReads::iter_items` with no cache, per item.
//! - snapshots: `LiveRun::snapshot` after each track took 1000 items, with N busy tracks, as a widget at 60 Hz
//!   would take it; dropping the last snapshot first, or holding it.
//! - timeline: a timeline `Cursor` per item, on a finished run and on a live one, against `EventReads`' scan.
//! - nodes: 1600 `EventReads::node` over 10 M items per frame, as a zoomed-out lane asks them.
//! - segments: `EventReads::segments` of 10 M items at windows that give 160 and 1600 segments per frame.
//! - zoom: `EventReads::segments` of a 10 M item busy bus at 1, 1/100 and 1/10 000 of the run, 1600 columns.
//! - residency: `EventReads::residency` of 10 M items in 160 and 1600 columns, and `residency_version`.
//! - series: `series_summaries` and `series_columns` of a three-channel series of 64 Mi frames at 1, 1/10 and
//!   1/100 of it, 1600 columns.
//! - sweep: `EventReads::segments` of a 100 M item busy bus at 1 to 50 000 items per column, 1600 and 2000 columns.
//!
//! Chunk caches are warm: a frame after the first reads no file.

use eventfull_time::push_fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Instant;

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned, TrackId};
use eventfull_store::{
    ChainReader, ChunkChecks, CloseAs, Cursor, EventsWriter, ReadMode, RunOptions, Store, StoreOptions, StoreRoots, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Ticks between items.
const STEP: i64 = 100;
/// Items a frame reads, the newest.
const NEWEST: u64 = 2000;
/// Frames each timed case runs.
const FRAMES: usize = 200;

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
    }
}

fn def(n: u32) -> TrackDefOwned {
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
        },
        label: "rx".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Instants, flags: true }),
        owner: [0; 32],
        relations: Vec::new(),
    }
}

fn id(n: u32) -> TrackId {
    eventfull_store::describe::track_def_id(&def(n))
}

fn open(root: &std::path::Path, session: u64) -> Res<Store> {
    Ok(Store::open(
        StoreRoots::one(root),
        StoreOptions { session: Some(session), ..StoreOptions::deterministic() },
    )?)
}

/// A run of `tracks` events tracks in `store`, chunk 4096.
fn begin(store: &Store, tracks: u32) -> Res<(StoreWriter, Vec<EventsWriter>)> {
    begin_defs(store, &(1..=tracks).map(def).collect::<Vec<_>>())
}

/// A run of the events tracks `defs` in `store`, chunk 4096.
fn begin_defs(store: &Store, defs: &[TrackDefOwned]) -> Res<(StoreWriter, Vec<EventsWriter>)> {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    o.chunk_bytes = 4 << 20;
    let mut w = store.begin_run(&record(), o)?;
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let handles = defs.iter().map(|d| w.add_events_track(d)).collect::<Result<_, _>>()?;
    Ok((w, handles))
}

/// Random bytes payloads are cut from, so chunks hold as many bytes as their payloads (lz4 finds nothing).
fn noise() -> &'static [u8] {
    static NOISE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    NOISE.get_or_init(|| {
        let mut rng = crate::data::Rng::new(5);
        (0..1 << 20).map(|_| rng.next_u64() as u8).collect()
    })
}

/// Items `from..to`, each with `payload` random bytes.
fn push(h: &mut EventsWriter, from: i64, to: i64, payload: usize) -> Res<()> {
    let noise = noise();
    for i in from..to {
        let at = (i as usize * 7919) % (noise.len() - payload);
        h.push(Tick(i * STEP), Tick(i * STEP), 0, &noise[at..at + payload])?;
    }
    Ok(())
}

/// Median and best of `frames` timings, ns: the median, as other work on the machine stretches some frames.
fn median_best(mut ns: Vec<f64>) -> (f64, f64) {
    ns.sort_by(f64::total_cmp);
    (ns.get(ns.len() / 2).copied().unwrap_or(0.0), ns.first().copied().unwrap_or(0.0))
}

/// Median and best of `frames` timings of `f`, ns.
fn timed(frames: usize, mut f: impl FnMut() -> Res<u64>) -> Res<(f64, f64)> {
    let mut ns = Vec::with_capacity(frames);
    let mut acc = 0u64;
    for _ in 0..frames {
        let t = Instant::now();
        acc = acc.wrapping_add(f()?);
        ns.push(t.elapsed().as_nanos() as f64);
    }
    std::hint::black_box(acc);
    Ok(median_best(ns))
}

fn span(from: u64, to: u64) -> Res<TickSpan> {
    TickSpan::new(Tick(from.cast_signed() * STEP), Tick(to.cast_signed() * STEP)).ok_or_else(|| "a span".into())
}

/// Newest 2000 items from a new snapshot per frame, ns per item: through `items` and `reads`, from the open chunk
/// and from sealed chunks.
fn newest(scratch: &str) -> Res<()> {
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    let h = hs.first_mut().ok_or("a track")?;
    // 97 chunks sealed, the rest open
    let n: u64 = 97 * 4096 + 2500;
    push(h, 0, n.cast_signed(), 8)?;
    let live = w.live();
    let cache = Arc::clone(store.cache());
    let snap = live.snapshot();
    let t = snap.tracks.values().next().ok_or("a track")?;
    let (sealed, open) = (t.sealed_items(), t.open.len() as u64);
    println!("== newest {NEWEST} items from a new snapshot per frame: {sealed} sealed, {open} open, payload 8 B, chunk 4096");
    let parts = [
        ("open", n - open, n - open + NEWEST.min(open)),
        ("sealed", sealed - NEWEST, sealed),
        ("newest", n - NEWEST, n),
    ];
    for (name, from, to) in parts {
        let range = span(from, to)?;
        let items = timed(FRAMES, || {
            let snap = live.snapshot();
            let t = snap.tracks.values().next().ok_or("a track")?;
            Ok(t.items(Some(range), &cache)?.items.len() as u64)
        })?;
        let reads = timed(FRAMES, || {
            let snap = live.snapshot();
            let t = snap.tracks.values().next().ok_or("a track")?;
            let r = t.reads(Arc::clone(&cache))?;
            let mut k = 0u64;
            for i in r.iter_items(from..to) {
                k += i?.payload.len() as u64;
            }
            Ok(k)
        })?;
        let per = (to - from) as f64;
        println!(
            "{name:<7} {:>5} items: items() {:7.1} ns/item (best {:6.1}), reads().iter_items {:7.1} ns/item (best {:6.1})",
            to - from,
            items.0 / per,
            items.1 / per,
            reads.0 / per,
            reads.1 / per
        );
    }
    drop(hs);
    w.close(CloseAs::Closed)?;
    Ok(())
}

/// A read of 20 sealed items from a new snapshot per frame, by chunk size.
fn sealed_20(scratch: &str) -> Res<()> {
    println!("== 20 sealed items from a new snapshot per frame, by chunk bytes (chunk 4096 items)");
    for payload in [3usize, 33, 254] {
        let dir = tempfile::tempdir_in(scratch)?;
        let store = open(dir.path(), 1)?;
        let (mut w, mut hs) = begin(&store, 1)?;
        let h = hs.first_mut().ok_or("a track")?;
        push(h, 0, 8 * 4096 + 100, payload)?;
        let live = w.live();
        let cache = Arc::clone(store.cache());
        let snap = live.snapshot();
        let t = snap.tracks.values().next().ok_or("a track")?;
        let len = t.sealed.iter().nth(3).ok_or("chunk 3")?.len;
        let from = 3 * 4096 + 2000;
        let range = span(from, from + 20)?;
        let items = timed(FRAMES, || {
            let snap = live.snapshot();
            let t = snap.tracks.values().next().ok_or("a track")?;
            Ok(t.items(Some(range), &cache)?.items.len() as u64)
        })?;
        let reads = timed(FRAMES, || {
            let snap = live.snapshot();
            let t = snap.tracks.values().next().ok_or("a track")?;
            let r = t.reads(Arc::clone(&cache))?;
            let mut k = 0u64;
            for o in from..from + 20 {
                k += r.get(o)?.map_or(0, |i| i.payload.len() as u64 + 1);
            }
            Ok(k)
        })?;
        println!(
            "chunk {:>7} B: items() {:8.2} us (best {:8.2}), reads().get x20 {:8.2} us (best {:8.2})",
            len,
            items.0 / 1e3,
            items.1 / 1e3,
            reads.0 / 1e3,
            reads.1 / 1e3
        );
        drop(hs);
        w.close(CloseAs::Closed)?;
    }
    Ok(())
}

/// `iter_items` on a finished run with no cache against the reader's cache, ns per item.
fn iter_past_budget(scratch: &str) -> Res<()> {
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    let n = 40 * 4096;
    push(hs.first_mut().ok_or("a track")?, 0, n, 8)?;
    drop(hs);
    let done = w.close(CloseAs::Closed)?;
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").events(), ReadMode::Prefix)?;
    let span = 20_000u64;
    let walk = |cached: bool| -> Res<f64> {
        let (median, _) = timed(5, || {
            let reads = r.event_reads(id(1))?;
            let reads = if cached { reads } else { reads.without_cache() };
            let mut k = 0u64;
            for i in reads.iter_items(0..span) {
                k += i?.start as u64;
            }
            Ok(k)
        })?;
        Ok(median / span as f64)
    };
    let (kept, none) = (walk(true)?, walk(false)?);
    println!("== iter_items over {span} items of a finished run: the reader's cache {kept:.1} ns/item, no cache {none:.1} ns/item");
    Ok(())
}

/// `LiveRun::snapshot` with `tracks` busy tracks, each taking `per_frame` items between snapshots: us per track.
fn snapshots(scratch: &str) -> Res<()> {
    println!("== snapshots with N busy tracks taking items (payload 8 B) between snapshots, chunk 4096");
    for (tracks, per_frame) in [(16u32, 100i64), (16, 1000), (256, 100), (256, 1000)] {
        for hold in [false, true] {
            let dir = tempfile::tempdir_in(scratch)?;
            let store = open(dir.path(), 1)?;
            let (mut w, mut hs) = begin(&store, tracks)?;
            let live = w.live();
            let mut last = None;
            let frames = 240usize;
            let mut per_track = Vec::with_capacity(frames);
            for f in 0..frames {
                for h in &mut hs {
                    push(h, (f as u64).cast_signed() * per_frame, ((f as u64).cast_signed() + 1) * per_frame, 8)?;
                }
                if !hold {
                    drop(last.take());
                }
                let t = Instant::now();
                let s = live.snapshot();
                let ns = t.elapsed().as_nanos() as f64 / f64::from(tracks);
                std::hint::black_box(&s);
                last = Some(s);
                per_track.push(ns);
            }
            let (median, best) = median_best(per_track);
            drop(last);
            println!(
                "tracks {tracks:>3}, {per_frame:>4} items each, last snapshot {}: {:6.2} us per track (best {:6.2}), {:7.1} us per frame",
                if hold { "held   " } else { "dropped" },
                median / 1e3,
                best / 1e3,
                median * f64::from(tracks) / 1e3
            );
            drop(hs);
            w.close(CloseAs::Closed)?;
        }
    }
    Ok(())
}

/// 160 and 1600 nodes over equal slices of 10 M items, as a zoomed-out lane of a widget asks them each frame: new
/// reads per frame, from a finished run and from a snapshot; the slices' edges exact, and moved to the nearer edge of a
/// level-0 node ([EventReads::leaf_edge](eventfull_store::EventReads::leaf_edge)).
fn nodes(scratch: &str) -> Res<()> {
    let n = 2442 * 4096i64;
    println!("== nodes over equal slices of {n} items, chunk 4096, new reads per frame");
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    let h = hs.first_mut().ok_or("a track")?;
    for i in 0..n {
        let flags = if i % 9973 == 0 { 1 << (i % 5) } else { 0 };
        h.push(Tick(i * STEP), Tick(i * STEP), flags, &[])?;
    }
    let frame = |reads: &eventfull_store::EventReads<'_>, (slices, snap): (u64, bool)| -> Res<u64> {
        let end = reads.end_ordinal();
        let edge = |o: u64| if snap { reads.leaf_edge(o) } else { o };
        let mut k = 0u64;
        for s in 0..slices {
            let (a, b) = (edge(end * s / slices), edge(end * (s + 1) / slices));
            k += reads.node(a..b)?.map_or(0, |n| u64::from(n.flags));
        }
        Ok(k)
    };
    let cases = [(160, false), (1600, false), (160, true), (1600, true)];
    let live = w.live();
    let cache = Arc::clone(store.cache());
    let mut snap_ns = Vec::new();
    for case in cases {
        snap_ns.push(
            timed(20, || {
                let snap = live.snapshot();
                let t = snap.tracks.values().next().ok_or("a track")?;
                frame(&t.reads(Arc::clone(&cache))?, case)
            })?
            .0,
        );
    }
    drop(hs);
    let done = w.close(CloseAs::Closed)?;
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").events(), ReadMode::Prefix)?;
    for ((slices, snap), snap_ns) in cases.into_iter().zip(snap_ns) {
        let (chain_ns, _) = timed(20, || frame(&r.event_reads(id(1))?, (slices, snap)))?;
        let edges = if snap { "leaf edges" } else { "exact" };
        println!(
            "{slices:>5} nodes, {edges:>10}: snapshot {:8.2} ms per frame, finished run {:8.2} ms per frame",
            snap_ns / 1e6,
            chain_ns / 1e6
        );
    }
    // the first look at a run not opened before, 1600 nodes at leaf edges: overview checks read no chunk, strict
    // checks check every chunk once; and the pass that checks the whole run
    let path = done.dir.as_ref().expect("a folder").events();
    let (open_ns, _) = timed(5, || ChainReader::open_dir(&path, ReadMode::Prefix).map(|_| 0).map_err(Into::into))?;
    let (first_ns, _) = timed(5, || {
        let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
        let reads = r.event_reads(id(1))?;
        let k = frame(&reads, (1600, true))?;
        if reads.parses() != 0 {
            return Err(format!("the first overview look read {} chunks", reads.parses()).into());
        }
        Ok(k)
    })?;
    let (strict_ns, _) = timed(5, || {
        let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
        frame(&r.event_reads(id(1))?.with_checks(ChunkChecks::Strict), (1600, true))
    })?;
    let (verify_ns, _) = timed(5, || {
        let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
        Ok(r.event_reads(id(1))?.verify(0..u64::MAX)?.checked as u64)
    })?;
    // the overview look split: the track's reads made (its chunk directory and leaf nodes), then the nodes asked
    let (reads_ns, _) = timed(5, || {
        let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
        Ok(r.event_reads(id(1))?.end_ordinal())
    })?;
    // the first items of a run not opened before: 20 items in the middle, read by the chain reader
    let mid = (n / 2) as u64;
    let range = span(mid, mid + 20)?;
    let (items_ns, _) = timed(5, || {
        let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
        Ok(r.items(id(1), Some(range))?.items.len() as u64)
    })?;
    println!(
        " first look, 1600 nodes at leaf edges, open {:.2} ms apart: overview {:8.2} ms (no chunk read; reads made \
         {:.2} ms, nodes {:.2} ms), strict {:8.2} ms; verify the run {:8.2} ms",
        open_ns / 1e6,
        (first_ns - open_ns) / 1e6,
        (reads_ns - open_ns) / 1e6,
        (first_ns - reads_ns) / 1e6,
        (strict_ns - open_ns) / 1e6,
        (verify_ns - open_ns) / 1e6
    );
    println!(" first items() of 20, the open apart: {:8.3} ms", (items_ns - open_ns) / 1e6);
    Ok(())
}

/// The segments of 10 M items at windows that give about 160 and 1600 of them, as a zoomed-out lane draws them each
/// frame: new reads per frame, from a finished run and from a snapshot.
fn segments(scratch: &str) -> Res<()> {
    let n = 2442 * 4096i64;
    println!("== segments of {n} items, chunk 4096, new reads per frame");
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    let h = hs.first_mut().ok_or("a track")?;
    for i in 0..n {
        let flags = if i % 9973 == 0 { 1 << (i % 5) } else { 0 };
        h.push(Tick(i * STEP), Tick(i * STEP), flags, &[])?;
    }
    let range = TickSpan::new(Tick(0), Tick(n * STEP)).ok_or("a span")?;
    let frame = |reads: &eventfull_store::EventReads<'_>, segments: i64| -> Res<u64> {
        let window = (n * STEP / segments) as u64;
        let mut k = 0u64;
        for s in reads.segments(range, window)? {
            k += u64::from(s?.flags().unwrap_or(0)) + 1;
        }
        Ok(k)
    };
    let live = w.live();
    let cache = Arc::clone(store.cache());
    let mut snap = Vec::new();
    for segments in [160, 1600] {
        snap.push(timed(20, || {
            let s = live.snapshot();
            let t = s.tracks.values().next().ok_or("a track")?;
            frame(&t.reads(Arc::clone(&cache))?, segments)
        })?);
    }
    drop(hs);
    let done = w.close(CloseAs::Closed)?;
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").events(), ReadMode::Prefix)?;
    for (segments, (snap_ns, _)) in [160, 1600].into_iter().zip(snap) {
        let (chain_ns, _) = timed(20, || frame(&r.event_reads(id(1))?, segments))?;
        println!(
            "{segments:>5} segments: snapshot {:8.2} ms per frame, finished run {:8.2} ms per frame",
            snap_ns / 1e6,
            chain_ns / 1e6
        );
    }
    // the first look at a run not opened before: a reader opened per frame
    let path = done.dir.as_ref().expect("a folder").events();
    let (open_ns, _) = timed(5, || ChainReader::open_dir(&path, ReadMode::Prefix).map(|_| 0).map_err(Into::into))?;
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        let (first_ns, _) = timed(5, || {
            let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
            frame(&r.event_reads(id(1))?.with_checks(checks), 1600)
        })?;
        println!(
            " first look, 1600 segments, {checks:?} checks: {:8.2} ms, the open apart",
            (first_ns - open_ns) / 1e6
        );
    }
    Ok(())
}

/// Items of the zoom case.
const ZOOM_ITEMS: i64 = 10_000_000;
/// Columns of the zoom case: a lane's width in pixels.
const ZOOM_COLUMNS: u64 = 1600;

/// A busy CAN bus as spans of 1 ns ticks: bursts of 5 to 19 frames of 260 us, back to back with short gaps, a burst
/// every 2 ms on average (exponential gaps); one frame in 20 000 flagged.
fn can_bursts(h: &mut EventsWriter, n: i64) -> Res<()> {
    let mut rng = crate::data::Rng::new(11);
    let frame = 260_000i64;
    let mut t = 0i64;
    let mut i = 0i64;
    while i < n {
        let burst = 5 + (rng.unit() * 15.0) as i64;
        for _ in 0..burst.min(n - i) {
            let flags = u32::from(i % 20_000 == 0);
            h.push(Tick(t), Tick(t + frame), flags, &[])?;
            t += frame + (frame as f64 * (0.05 + 0.75 * rng.unit())) as i64;
            i += 1;
        }
        t += rng.exponential(2e6);
    }
    Ok(())
}

/// The segments of a 10 M item busy bus over the whole run, a hundredth and a ten-thousandth of it, at [ZOOM_COLUMNS]
/// columns: reads kept across frames, as a view keeps them, and new reads per frame, with overview and strict checks.
fn zoom(scratch: &str) -> Res<()> {
    let n = ZOOM_ITEMS;
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let mut spans = def(1);
    spans.kind = TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
    let id = eventfull_store::describe::track_def_id(&spans);
    let (mut w, mut hs) = begin_defs(&store, &[spans])?;
    can_bursts(hs.first_mut().ok_or("a track")?, n)?;
    drop(hs);
    let done = w.close(CloseAs::Closed)?;
    let path = done.dir.as_ref().expect("a folder").events();
    let r = ChainReader::open_dir(&path, ReadMode::Prefix)?;
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        zoom_frames(&r, id, n, checks)?;
    }
    Ok(())
}

/// The frames of [zoom] with `checks`.
fn zoom_frames(r: &ChainReader<eventfull_store::PieceFiles>, id: eventfull_core::TrackId, n: i64, checks: ChunkChecks) -> Res<()> {
    let kept = r.event_reads(id)?.with_checks(checks);
    let (first, last) = kept.extent().ok_or("an empty track")?;
    println!(
        "== segments of {n} bus frames over {:.0} s, {ZOOM_COLUMNS} columns, {checks:?} checks",
        (last - first) as f64 / 1e9
    );
    for zoom in [1i64, 100, 10_000] {
        let len = (last - first) / zoom;
        // a window a third of the way in, so its edges fall inside chunks
        let from = if zoom == 1 { first } else { first + (last - first) / 3 };
        let range = TickSpan::new(Tick(from), Tick(from + len)).ok_or("a span")?;
        let window = (len as u64).div_ceil(ZOOM_COLUMNS);
        let frame = |reads: &eventfull_store::EventReads<'_>| -> Res<u64> {
            let mut k = 0u64;
            for s in reads.segments(range, window)? {
                k += s?.count();
            }
            Ok(k)
        };
        let items = frame(&kept)?;
        let segments = kept.segments(range, window)?.count();
        let (kept_ns, kept_best) = timed(FRAMES, || frame(&kept))?;
        let (new_ns, new_best) = timed(20, || frame(&r.event_reads(id)?.with_checks(checks)))?;
        println!(
            " 1/{zoom:<6} {items:>9} items, {segments:>5} segments: reads kept {:7.3} ms (best {:6.3}), new reads {:7.3} ms (best {:6.3}) per frame",
            kept_ns / 1e6,
            kept_best / 1e6,
            new_ns / 1e6,
            new_best / 1e6
        );
    }
    Ok(())
}

/// The residency of 10 M items in 160 and 1600 columns, as a lane's thin strip asks it each frame: new reads per frame
/// from a snapshot whose cache holds 64 chunks, and from a finished run whose reads hold 64 and verified half; then the
/// version a view compares each frame.
fn residency(scratch: &str) -> Res<()> {
    let n = 2442 * 4096i64;
    println!("== residency of {n} items, chunk 4096, new reads per frame");
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    let h = hs.first_mut().ok_or("a track")?;
    for i in 0..n {
        h.push(Tick(i * STEP), Tick(i * STEP), 0, &[])?;
    }
    let range = TickSpan::new(Tick(0), Tick(n * STEP)).ok_or("a span")?;
    let held = |reads: &eventfull_store::EventReads<'_>| -> Res<()> {
        for c in 0..64u64 {
            reads.get(c * 37 * 4096)?;
        }
        Ok(())
    };
    let frame = |reads: &eventfull_store::EventReads<'_>, columns: usize| -> Res<u64> {
        Ok(reads.residency(range, columns).columns.iter().map(|c| u64::from(c.ram)).sum())
    };
    let live = w.live();
    let cache = Arc::clone(store.cache());
    {
        let s = live.snapshot();
        held(&s.tracks.values().next().ok_or("a track")?.reads(Arc::clone(&cache))?)?;
    }
    let mut snap = Vec::new();
    for columns in [160, 1600] {
        snap.push(timed(20, || {
            let s = live.snapshot();
            let t = s.tracks.values().next().ok_or("a track")?;
            frame(&t.reads(Arc::clone(&cache))?, columns)
        })?);
    }
    drop(hs);
    let done = w.close(CloseAs::Closed)?;
    let r = ChainReader::open_dir(&done.dir.as_ref().expect("a folder").events(), ReadMode::Prefix)?;
    let reads = r.event_reads(id(1))?;
    reads.verify(0..(n / 2) as u64)?;
    held(&reads)?;
    for (columns, (snap_ns, _)) in [160, 1600].into_iter().zip(snap) {
        let (chain_ns, _) = timed(20, || frame(&reads, columns))?;
        println!(
            "{columns:>5} columns: snapshot {:8.3} ms per frame, finished run {:8.3} ms per frame",
            snap_ns / 1e6,
            chain_ns / 1e6
        );
    }
    let (version_ns, _) = timed(20, || {
        let mut k = 0u64;
        for _ in 0..1000 {
            k += std::hint::black_box(reads.residency_version()).held;
        }
        Ok(k)
    })?;
    println!(" residency_version: {:8.1} ns", version_ns / 1000.0);
    Ok(())
}

/// Read `cursor` to its end: items and ns per item.
fn drain(mut cursor: Cursor) -> Res<(u64, f64)> {
    let t0 = Instant::now();
    let step = NonZeroUsize::new(4096).ok_or("4096")?;
    let mut n = 0u64;
    while let Some(b) = cursor.next_batch(step)? {
        n += b.items.len() as u64;
        std::hint::black_box(&b);
    }
    Ok((n, t0.elapsed().as_nanos() as f64 / n.max(1) as f64))
}

/// A timeline cursor per item, on a live run and a finished one, against `EventReads`.
fn timeline(scratch: &str) -> Res<()> {
    let n = 250 * 4096i64;
    println!("== timeline read of {n} items, payload 8 B, chunk 4096");
    let dir = tempfile::tempdir_in(scratch)?;
    let store = open(dir.path(), 1)?;
    let (mut w, mut hs) = begin(&store, 1)?;
    push(hs.first_mut().ok_or("a track")?, 0, n, 8)?;
    let row = |name: &str, store: &Store| -> Res<()> {
        let track = store.timeline()?.track(id(1))?;
        let best = (0..3).map(|_| drain(track.cursor(None)?)).collect::<Res<Vec<_>>>()?;
        let (items, ns) = best.iter().copied().fold((0, f64::MAX), |a, b| (b.0, a.1.min(b.1)));
        println!("{name:<9} cursor: {items} items, {ns:6.1} ns/item");
        Ok(())
    };
    store.set_current(w.id())?;
    row("live", &store)?;
    let live = w.live();
    let snap = live.snapshot();
    let t = snap.tracks.values().next().ok_or("a track")?;
    let reads = t.reads(Arc::clone(store.cache()))?;
    let end = reads.end_ordinal();
    let (iter, _) = timed(5, || {
        let mut k = 0u64;
        for i in reads.iter_items(0..end) {
            k += i?.payload.len() as u64;
        }
        Ok(k)
    })?;
    let (scan, _) = timed(5, || {
        let mut k = 0u64;
        reads.scan(0..end, false, |b| {
            k += b.starts.len() as u64;
            core::ops::ControlFlow::Continue(())
        })?;
        Ok(k)
    })?;
    println!(
        "live      EventReads: iter_items {:6.1} ns/item, scan {:6.2} ns/item",
        iter / end as f64,
        scan / end as f64
    );
    drop(reads);
    drop(snap);
    drop(hs);
    let run = w.id();
    w.close(CloseAs::Closed)?;
    store.set_current(run)?;
    row("finished", &store)?;
    Ok(())
}

/// Frames of a three-channel i16 series in [series], about 23 min at 48 kHz.
const SERIES_FRAMES: usize = 64 << 20;
/// Columns a series frame asks for.
const SERIES_COLUMNS: u64 = 1600;

/// Summary reads of a three-channel i16 series in its own chain, level-0 nodes of 64 frames: at 1, 1/10 and 1/100 of
/// the run, the nodes of the level a column holds, with the reader kept between frames.
fn series(scratch: &str) -> Res<()> {
    use crate::series_ingest::{def, noise_i16, record};
    use eventfull_store::{RunReader, RunWriter, SeriesChain};
    use ww_tape::{Codec, Element, SampleShape};
    let dir = tempfile::tempdir_in(scratch)?;
    let mut track = def(SampleShape::new(ww_tape::ElementDesc::of(Element::I16), 3), true);
    if let TrackKindOwned::Series(s) = &mut track.kind
        && let Some(spec) = &mut s.summaries
    {
        spec.base_shift = 6;
    }
    let id = eventfull_store::describe::track_def_id(&track);
    let mut w = RunWriter::create(dir.path(), &record(3), RunOptions::deterministic())?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut s = w.add_series_track(&track, Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
    let batch = noise_i16(3 << 16);
    for _ in 0..SERIES_FRAMES / (1 << 16) {
        s.push_samples(&batch)?;
    }
    drop(s);
    let done = w.close(CloseAs::Closed)?;
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix)?;
    let chain = r.chain_of(id);
    println!("== series summaries of {SERIES_FRAMES} frames of 3 i16 channels, {SERIES_COLUMNS} columns, reader kept");
    for zoom in [1u64, 10, 100] {
        let len = SERIES_FRAMES as u64 / zoom;
        let from = if zoom == 1 { 0 } else { SERIES_FRAMES as u64 / 3 };
        let range = from..from + len;
        let Some(level) = chain.series_level(id, len / SERIES_COLUMNS)? else {
            println!(" 1/{zoom:<4} no level holds a column");
            continue;
        };
        let nodes = chain.series_summaries(id, level, range.clone())?.nodes.len();
        let (ns, best) = timed(FRAMES, || Ok(chain.series_summaries(id, level, range.clone())?.nodes.len() as u64))?;
        let (cols_ns, cols_best) = timed(FRAMES, || {
            Ok(chain
                .series_columns(id, range.clone(), SERIES_COLUMNS as usize)?
                .stats
                .iter()
                .map(|s| s.samples)
                .sum())
        })?;
        println!(
            " 1/{zoom:<4} level {level}, {nodes:>5} nodes: summaries {:7.3} ms (best {:6.3}), columns {:7.3} ms (best {:6.3})",
            ns / 1e6,
            best / 1e6,
            cols_ns / 1e6,
            cols_best / 1e6
        );
    }
    Ok(())
}

/// Items of the run [sweep] writes: 50 000 items per column over 2000 columns.
const SWEEP_ITEMS: i64 = 100_000_000;

/// The segments of a 100 M item busy bus over ranges holding 1 to 50 000 items per column, at 1600 and 2000 columns,
/// with overview and strict checks: reads kept across frames (warm) and new reads per frame (cold), and the chunks a
/// cold frame parses. SWEEP_BUDGET (bytes) bounds the process' chunk cache the reads keep parsed chunks in, below the window's chunks: the store's
/// sums of 128 items, kept apart, then answer the cut (P2555#19nov-1104).
fn sweep(scratch: &str) -> Res<()> {
    let n = SWEEP_ITEMS;
    let mut spans = def(1);
    spans.kind = TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Spans, flags: true });
    let id = eventfull_store::describe::track_def_id(&spans);
    // SWEEP_RUN keeps the run written there and reads it on later runs; SWEEP_PER picks one row
    let kept_run = std::env::var("SWEEP_RUN").ok().map(std::path::PathBuf::from);
    let events = match &kept_run {
        Some(p) if p.join("events").exists() => p.join("events"),
        _ => {
            let dir = tempfile::tempdir_in(scratch)?.keep();
            let store = open(&dir, 1)?;
            let (mut w, mut hs) = begin_defs(&store, &[spans])?;
            can_bursts(hs.first_mut().ok_or("a track")?, n)?;
            drop(hs);
            let events = w.close(CloseAs::Closed)?.dir.as_ref().expect("a folder").events();
            if let Some(p) = &kept_run {
                std::fs::create_dir_all(p)?;
                std::os::unix::fs::symlink(&events, p.join("events"))?;
            }
            events
        }
    };
    let r = ChainReader::open_dir(&events, ReadMode::Prefix)?;
    // the reader keeps its chunks in the process' cache: the budget bounds it
    if let Some(b) = std::env::var("SWEEP_BUDGET").ok().map(|b| b.parse()).transpose()? {
        eventfull_store::ChunkCache::process().set_budget(b);
    }
    let reads = || -> Res<eventfull_store::EventReads<'_>> { Ok(r.event_reads(id)?) };
    let budget = eventfull_store::ChunkCache::process().budget_bytes();
    let n = n as u64;
    let rows: Vec<u64> = match std::env::var("SWEEP_PER") {
        Ok(p) => vec![p.parse()?],
        Err(_) => vec![1, 10, 100, 500, 2000, 5000, 50_000],
    };
    for checks in [ChunkChecks::Overview, ChunkChecks::Strict] {
        println!(
            "== segments of {n} bus frames by items per column, {checks:?} checks, cache budget {budget} bytes: warm / cold ms (best), chunks a cold frame parses after the first, segments and blocks visited a frame"
        );
        let kept = reads()?.with_checks(checks);
        for per in rows.iter().copied() {
            let mut line = format!(" {per:>6} per column");
            for columns in [1600u64, 2000] {
                let items = (per * columns).min(n - 1);
                let first = (n - 1 - items) / 3;
                let at = |o: u64| -> Res<i64> { Ok(kept.get(o)?.ok_or("an item")?.start) };
                let range = TickSpan::new(Tick(at(first)?), Tick(at(first + items)?)).ok_or("a span")?;
                let window = ((range.end().0 - range.start().0) as u64).div_ceil(columns);
                let frame = |reads: &eventfull_store::EventReads<'_>| -> Res<u64> {
                    let mut k = 0u64;
                    for s in reads.segments(range, window)? {
                        k += s?.count();
                    }
                    Ok(k)
                };
                frame(&kept)?;
                let (warm, warm_best) = timed(FRAMES, || frame(&kept))?;
                let (cold, cold_best) = timed(20, || frame(&reads()?.with_checks(checks)))?;
                let fresh = reads()?.with_checks(checks);
                frame(&fresh)?;
                let (mut segs, mut visits) = (0usize, 0usize);
                let mut it = kept.segments(range, window)?;
                for s in it.by_ref() {
                    s?;
                    segs += 1;
                }
                visits += it.visits();
                push_fmt!(
                    line,
                    "  {columns}: {:6.3} ({:6.3}) / {:7.3} ({:7.3}) {:>5} {segs:>5} {visits:>6}",
                    warm / 1e6,
                    warm_best / 1e6,
                    cold / 1e6,
                    cold_best / 1e6,
                    fresh.parses()
                );
            }
            println!("{line}");
        }
    }
    Ok(())
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    let only = std::env::var("CASE").ok();
    type Case = fn(&str) -> Res<()>;
    let cases: [(&str, Case); 11] = [
        ("newest", newest),
        ("sealed20", sealed_20),
        ("iter", iter_past_budget),
        ("snapshots", snapshots),
        ("timeline", timeline),
        ("nodes", nodes),
        ("segments", segments),
        ("zoom", zoom),
        ("residency", residency),
        ("series", series),
        ("sweep", sweep),
    ];
    for (name, f) in cases {
        if only.as_deref().is_none_or(|o| o == name) {
            f(scratch)?;
        }
    }
    Ok(())
}
