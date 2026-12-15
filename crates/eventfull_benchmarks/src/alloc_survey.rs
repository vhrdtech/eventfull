//! `alloc-survey SCRATCH`: allocations and bytes allocated per unit of work on each hot path of the store, the lanes
//! and ww_tape, printed as one Markdown table.
//!
//! Each path's setup runs uncounted; then one measured part runs with every thread's allocations counted, and a row
//! divides them by the units of work it did: a push, a chunk, an item, a query, a call or a frame. Writes go into
//! folders in SCRATCH, about 300 MB at most, deleted after.
//!
//! With the `dhat` feature the global allocator is dhat's, and each measured part also writes `dhat-PATH.json` into
//! `DHAT_DIR` (the current folder when unset): its allocation sites with their stacks, for `dhat-top FILE` or dhat's
//! viewer. Stacks need line tables in the release build: `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use egui::vec2;
use eventfull_core::{Ends, EventsDef, TrackId};
use eventfull_datagen::can::busy;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, item, stream, write_labels_of};
use eventfull_samples::series::long_phase_run;
use eventfull_store::{ChunkCache, CloseAs, EventReads, OpenFiles, RunOptions, RunReader, SeriesChain};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{CategoryBits, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::series::{Channels, SeriesLane, SeriesTrack, ValueAxisState};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Magnitude;
use ww_tape::{Codec, Element, SampleShape};

use crate::allocs::{self, Allocs};
use crate::painting::Painting;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Frames of complex i16 the series ingest pushes: 128 MiB of samples.
const SERIES_FRAMES: usize = 32 << 20;
/// Frames a push hands over, a driver's buffer.
const BATCH_FRAMES: usize = 16 * 1024;
/// Items the events ingest pushes.
const EVENTS: usize = 2_000_000;
/// Bytes of an event's payload: a CAN frame's data.
const PAYLOAD_BYTES: usize = 8;
/// Point queries of each kind on the events track.
const QUERIES: usize = 100_000;
/// Items the walks over the events track visit.
const WALK_ITEMS: u64 = 100_000;
/// The lanes' length and a segment window's count, in points.
const LANE_PX: f64 = 2000.0;
/// Items of the busy CAN bus the event lane reads.
const LANE_EVENTS: usize = 4_000_000;
/// Frame 4's phase currents the series lane reads: 6 min, about 120 MB.
const LANE_SPAN: FloatSecs = FloatSecs::of(0.1 * 3600.0);
/// Frames each lane case counts.
const FRAMES: usize = 20;
/// Chunks the ww_tape rows write and read.
const TAPE_CHUNKS: u64 = 64;
/// Bytes of samples in a ww_tape series chunk: the store's default chunk.
const TAPE_CHUNK_BYTES: usize = 1 << 20;
/// Bytes of a ww_tape records block's one item.
const RECORD_BYTES: usize = 4000;

/// One row of the table: a path, its unit of work and what the measured part allocated.
struct Row {
    path: &'static str,
    unit: &'static str,
    units: u64,
    allocs: Allocs,
}

/// The rows measured so far, and where dhat's profiles go.
struct Survey {
    rows: Vec<Row>,
    #[cfg_attr(
        not(feature = "dhat"),
        expect(dead_code, reason = "dhat's profiles are written with the feature only")
    )]
    dhat_dir: PathBuf,
}

impl Survey {
    /// Runs `f` with its allocations counted (and profiled as `path` under the `dhat` feature).
    #[cfg_attr(
        not(feature = "dhat"),
        expect(clippy::unused_self, reason = "dhat's profiles are written with the feature only")
    )]
    fn count<T>(&self, path: &str, f: impl FnOnce() -> T) -> (Allocs, T) {
        #[cfg(feature = "dhat")]
        let profiler = dhat::Profiler::builder()
            .file_name(self.dhat_dir.join(format!("dhat-{path}.json")))
            .trim_backtraces(Some(40))
            .build();
        #[cfg(not(feature = "dhat"))]
        let _ = path;
        let mut out = None;
        let a = allocs::count(|| out = Some(f()));
        #[cfg(feature = "dhat")]
        drop(profiler);
        (a, out.expect("count runs its closure"))
    }

    /// Counts `f` as `path` and adds a row of `units` of `unit`.
    fn row<T>(&mut self, path: &'static str, unit: &'static str, units: u64, f: impl FnOnce() -> T) -> T {
        let (allocs, out) = self.count(path, f);
        self.rows.push(Row { path, unit, units, allocs });
        out
    }

    /// Adds a row counted by [Self::count] once its units are known.
    fn add(&mut self, path: &'static str, unit: &'static str, units: u64, allocs: Allocs) {
        self.rows.push(Row { path, unit, units, allocs });
    }

    fn print(&self) {
        println!("| Path | Unit | Units | Allocs a unit | Bytes a unit | Allocs | Bytes |");
        println!("|---|---|---|---|---|---|---|");
        for r in &self.rows {
            let n = r.units.max(1) as f64;
            println!(
                "| {} | {} | {} | {:.3} | {:.0} | {} | {} |",
                r.path,
                r.unit,
                r.units,
                r.allocs.count as f64 / n,
                r.allocs.bytes as f64 / n,
                r.allocs.count,
                r.allocs.bytes
            );
        }
    }
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    let dhat_dir = std::env::var_os("DHAT_DIR").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let mut s = Survey { rows: Vec::new(), dhat_dir };
    let dir = tempfile::tempdir_in(scratch)?;
    series(&mut s, dir.path())?;
    events(&mut s, dir.path())?;
    memory(&mut s)?;
    event_lane(&mut s)?;
    series_lane(&mut s, dir.path())?;
    tape(&mut s)?;
    s.print();
    Ok(())
}

/// A clock of 1 ns ticks, key 1.
fn host_clock() -> Res<Clock> {
    Ok(Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)
}

/// Series ingest, the run's close, open, timeline, summaries, columns and samples.
fn series(s: &mut Survey, scratch: &Path) -> Res<()> {
    let dir = tempfile::tempdir_in(scratch)?;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::ComplexI16));
    let track = crate::series_ingest::def(shape, true);
    let id = eventfull_store::describe::track_def_id(&track);
    let mut w = crate::run_file::create(dir.path(), &crate::series_ingest::record(11), RunOptions::deterministic())?;
    w.add_clock(&host_clock()?)?;
    let mut h = w.add_series_track(&track, Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
    let batch = crate::series_ingest::noise_i16(2 * BATCH_FRAMES);
    let pushes = SERIES_FRAMES / BATCH_FRAMES;
    let (ingest, pushed) = s.count("series-ingest", || -> Res<()> {
        for _ in 0..pushes {
            h.push_samples(&batch)?;
        }
        Ok(())
    });
    pushed?;
    drop(h);
    let done = s.row("series-close", "close", 1, || w.close(CloseAs::Closed))?;
    let open = || crate::run_file::open(dir.path(), done.id);
    let r = open()?;
    let chain = r.chain_of(id);
    let chunks = chain.chunks(id)?.len() as u64;
    s.add("series-ingest", "push of 16 Ki frames", pushes as u64, ingest);
    s.add("series-ingest", "chunk (1 MiB)", chunks, ingest);
    let frames = SERIES_FRAMES as u64;
    let level = chain.series_level(id, frames / 1600)?.unwrap_or(0);
    let nodes = chain.series_summaries(id, level, 0..frames)?.nodes.len() as u64;
    drop(r);
    s.row("series-open", "open", 1, open)?;
    let r = open()?;
    s.row("series-timeline", "call, cold", 1, || r.chain_of(id).series_timeline(id))?;
    s.row("series-timeline", "call, warm", 1, || r.chain_of(id).series_timeline(id))?;
    s.row("series-summaries", "node, cold", nodes, || r.chain_of(id).series_summaries(id, level, 0..frames))?;
    s.row("series-summaries", "node, warm", nodes, || r.chain_of(id).series_summaries(id, level, 0..frames))?;
    let columns = LANE_PX as usize;
    let mid = frames / 2;
    for (path, range) in [
        ("series-columns-whole", 0..frames),
        ("series-columns-1/100", mid..mid + frames / 100),
    ] {
        r.chain_of(id).series_columns(id, range.clone(), columns)?;
        s.row(path, "call of 2000 columns, warm", 1, || r.chain_of(id).series_columns(id, range.clone(), columns))?;
    }
    let window = mid..mid + (64 << 10);
    r.chain_of(id).samples::<i16>(id, Some(window.clone()))?;
    s.row("series-samples", "call of 64 Ki frames, warm", 1, || {
        r.chain_of(id).samples::<i16>(id, Some(window.clone()))
    })?;
    Ok(())
}

/// Events ingest with payloads, the live frame beside the writer, the close, the open and the reads.
fn events(s: &mut Survey, scratch: &Path) -> Res<()> {
    let dir = tempfile::tempdir_in(scratch)?;
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    let mut w = crate::run_file::create(dir.path(), &crate::series_ingest::record(12), o)?;
    w.add_clock(&host_clock()?)?;
    let def = crate::event_reads::def(1, "can", EventsDef { ends: Ends::Instants, flags: true });
    let id = eventfull_store::describe::track_def_id(&def);
    let mut h = w.add_events_track(&def)?;
    let load = eventfull_datagen::bursty(EVENTS, 1);
    let payload = [0x5au8; PAYLOAD_BYTES];
    let (ingest, pushed) = s.count("events-ingest", || -> Res<()> {
        for (i, t) in load.starts.iter().enumerate() {
            h.push(Tick(*t), Tick(*t), (i % 7) as u32, &payload)?;
        }
        Ok(())
    });
    pushed?;
    live_frame(s, &w, *load.starts.last().ok_or("an empty workload")?)?;
    drop(h);
    let done = s.row("events-close", "close", 1, || w.close(CloseAs::Closed))?;
    let r = crate::run_file::open(dir.path(), done.id)?;
    let chunks = r.events.chunks(id)?.len() as u64;
    s.add("events-ingest", "item", EVENTS as u64, ingest);
    s.add("events-ingest", "chunk (4096 items)", chunks, ingest);
    drop(r);
    s.row("events-open", "open", 1, || crate::run_file::open(dir.path(), done.id))?;
    let r = crate::run_file::open(dir.path(), done.id)?;
    event_queries(s, &r, id, &load.starts)?;
    segments(s, dir.path(), done.id, id, &load.starts)?;
    Ok(())
}

/// Series and events ingest into a run kept in memory at the default bound, with the live options: what an app
/// recording without a project file pays.
fn memory(s: &mut Survey) -> Res<()> {
    let bound = eventfull_store::MemoryBound { bytes_max: eventfull_store::MEMORY_BYTES_DEFAULT };
    let options = RunOptions {
        lineage: None,
        sync: ww_tape::SyncPolicy::None,
        ..RunOptions::live()
    };
    let mut w = eventfull_store::RunFile::memory(
        eventfull_store::ProjectOptions::deterministic(),
        bound,
        &crate::series_ingest::record(13),
        options,
    )?;
    w.add_clock(&host_clock()?)?;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::ComplexI16));
    let mut h = w.add_series_track(&crate::series_ingest::def(shape, true), Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
    let batch = crate::series_ingest::noise_i16(2 * BATCH_FRAMES);
    let pushes = SERIES_FRAMES / BATCH_FRAMES / 4;
    let pushed = s.row("memory-series-ingest", "push of 16 Ki frames", pushes as u64, || -> Res<()> {
        for _ in 0..pushes {
            h.push_samples(&batch)?;
        }
        Ok(())
    });
    pushed?;
    let def = crate::event_reads::def(2, "can", EventsDef { ends: Ends::Instants, flags: true });
    let mut e = w.add_events_track(&def)?;
    let load = eventfull_datagen::bursty(EVENTS / 4, 2);
    let payload = [0x5au8; PAYLOAD_BYTES];
    let pushed = s.row("memory-events-ingest", "item", load.starts.len() as u64, || -> Res<()> {
        for (i, t) in load.starts.iter().enumerate() {
            e.push(Tick(*t), Tick(*t), (i % 7) as u32, &payload)?;
        }
        Ok(())
    });
    pushed?;
    drop((h, e));
    w.close(CloseAs::Closed)?;
    Ok(())
}

/// A widget's frame on a run being written: a snapshot of the live run, the newest 2000 items of its track.
fn live_frame(s: &mut Survey, w: &eventfull_store::RunFile, end: i64) -> Res<()> {
    let live = w.live();
    let cache = ChunkCache::new(64 << 20, OpenFiles::new(NonZeroUsize::new(16).ok_or("16")?));
    let span = TickSpan::new(Tick(end - 2_000_000), Tick(end + 1)).ok_or("a span")?;
    let frame = || -> Res<usize> {
        let snap = live.snapshot();
        let mut n = 0;
        for t in snap.tracks.values() {
            n += t.items(Some(span), &cache)?.items.len();
        }
        Ok(n)
    };
    frame()?;
    s.row("live-frame", "snapshot and newest items, warm", 1, frame)?;
    Ok(())
}

/// Point queries and walks on a finished events track, warm.
fn event_queries(s: &mut Survey, r: &RunReader, id: TrackId, starts: &[i64]) -> Res<()> {
    let reads = r.events.event_reads(id)?;
    let n = starts.len() as u64;
    let mut rng = crate::data::Rng::new(7);
    let ts: Vec<i64> = (0..QUERIES).map(|_| rng.range(starts[0], starts[starts.len() - 1])).collect();
    let idx: Vec<u64> = (0..QUERIES).map(|_| rng.next_u64() % n).collect();
    // every chunk parsed once, as a reader kept across frames has
    reads.scan(0..n, false, |_| core::ops::ControlFlow::Continue(()))?;
    let q = QUERIES as u64;
    s.row("event-reads-lower-bound", "query", q, || {
        ts.iter().map(|t| reads.lower_bound(*t).unwrap_or(0)).sum::<u64>()
    });
    s.row("event-reads-times", "query", q, || {
        idx.iter().filter_map(|o| reads.times(*o).ok().flatten()).count()
    });
    s.row("event-reads-get", "query (with payload)", q, || {
        idx.iter().filter_map(|o| reads.get(*o).ok().flatten()).count()
    });
    let from = n / 2;
    s.row("event-reads-iter-times", "item", WALK_ITEMS, || reads.iter_times(from..from + WALK_ITEMS).count());
    s.row("event-reads-scan", "item", WALK_ITEMS, || {
        reads.scan(from..from + WALK_ITEMS, false, |b| {
            std::hint::black_box(b.starts.len());
            core::ops::ControlFlow::Continue(())
        })
    })?;
    let levels = r.events.event_tree_levels(id)?;
    let (level, _) = *levels.last().ok_or("an event tree level")?;
    let nodes = r.events.event_tree(id, level, 0..n)?.nodes.len() as u64;
    s.row("event-tree", "node, top level, warm", nodes, || r.events.event_tree(id, level, 0..n))?;
    Ok(())
}

/// `EventReads::segments` over windows of 2000 points at 1, 100 and 500 items a point, warm and on a reader just
/// opened.
fn segments(s: &mut Survey, dir: &Path, run: eventfull_core::RunId, id: TrackId, starts: &[i64]) -> Res<()> {
    let r = crate::run_file::open(dir, run)?;
    let reads = r.events.event_reads(id)?;
    let cases: [(&'static str, &'static str, f64); 3] = [
        ("segments-1", "segment, warm", 1.0),
        ("segments-100", "segment, warm", 100.0),
        ("segments-500", "segment, warm", 500.0),
    ];
    for (path, unit, per_px) in cases {
        let items = (per_px * LANE_PX) as usize;
        let a = starts.len() / 3;
        let range = TickSpan::new(Tick(starts[a]), Tick(starts[a + items])).ok_or("a window")?;
        let window = (range.end().0 - range.start().0).cast_unsigned() / LANE_PX as u64;
        let read = |reads: &EventReads<'_>| reads.segments(range, window).map_or(0, |s| s.filter_map(Result::ok).count());
        let n = read(&reads) as u64;
        s.row(path, unit, n, || read(&reads));
        let fresh = crate::run_file::open(dir, run)?;
        let cold_reads = fresh.events.event_reads(id)?;
        let (cold, _) = s.count(&format!("{path}-cold"), || read(&cold_reads));
        s.add(path, "segment, cold reader", n, cold);
    }
    Ok(())
}

/// The event lane's warm frame on a busy CAN bus: the layout alone, then layout, painting and tessellation.
fn event_lane(s: &mut Survey) -> Res<()> {
    let run = stream(busy(10, FloatSecs::of(0.002), 12.0, 0.000_05).take(LANE_EVENTS).map(|f| item(&f)))?;
    let reads = run.reads()?;
    let painting = Painting::new(&Theme::LIGHT)?;
    let clock = run.clock();
    let last = reads.len().checked_sub(1).ok_or("an empty track")?;
    let end_s = reads.get(last)?.ok_or("the last item")?.start as f64 / 1e9;
    let flags = FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))?;
    let look = |o: u64, _: u32, out: &mut eventfull_view::Texts| {
        // an item whose payload does not read has no label
        write_labels_of(&reads, o, |t| out.list_fmt(t)).unwrap_or(());
    };
    let width = |t: &str| t.chars().count() as f64 * 6.5;
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let cases: [(&'static str, &'static str, f64); 3] = [
        ("event-lane-1", "event-lane-1-paint", 1.0),
        ("event-lane-100", "event-lane-100-paint", 100.0),
        ("event-lane-2000", "event-lane-2000-paint", 2000.0),
    ];
    for (path, paint_path, per_px) in cases {
        let span_s = end_s * per_px * LANE_PX / reads.len() as f64;
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(end_s / 3.0), FloatSecs::of(span_s))?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        let input = EventLaneInput {
            axis: &axis,
            clock,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: 40.0,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: 14.0,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        };
        let mut lane = EventLane::default();
        eventfull_view::events::layout_into(&reads, &input, None, &mut lane)?;
        s.row(path, "frame, layout alone, warm", FRAMES as u64, || {
            for _ in 0..FRAMES {
                std::hint::black_box(eventfull_view::events::layout_into(&reads, &input, None, &mut lane).ok());
            }
        });
        let size = vec2(LANE_PX as f32, 40.0);
        s.row(paint_path, "frame, layout and paint, warm", FRAMES as u64, || {
            for _ in 0..FRAMES {
                eventfull_view::events::layout_into(&reads, &input, None, &mut lane).ok();
                std::hint::black_box(painting.lane(size, Orientation::Horizontal, Body::Events(&lane)));
            }
        });
    }
    Ok(())
}

/// The series lane's warm frame over frame 4's phase currents: the whole run and a 1/100 zoom.
fn series_lane(s: &mut Survey, scratch: &Path) -> Res<()> {
    let run = long_phase_run(scratch, 4, LANE_SPAN)?;
    let track = SeriesTrack::open(run.chain(), run.track())?;
    let clock = run.clock();
    let end_s = LANE_SPAN.get();
    let painting = Painting::new(&Theme::LIGHT)?;
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let cases: [(&'static str, &'static str, f64); 2] = [
        ("series-lane-whole", "series-lane-whole-paint", 1.0),
        ("series-lane-1/100", "series-lane-1/100-paint", 100.0),
    ];
    for (path, paint_path, zoom) in cases {
        let span_s = end_s / zoom;
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of((end_s - span_s) / 2.0), FloatSecs::of(span_s))?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        let value = ValueAxisState::default();
        let input = crate::series_lane::lane_input((&axis, clock), (Orientation::Horizontal, 72.0), Channels::Overlay, &value);
        let mut lane = SeriesLane::default();
        eventfull_view::series::layout_into(run.chain(), &track, &input, &mut lane)?;
        s.row(path, "frame, layout alone, warm", FRAMES as u64, || {
            for _ in 0..FRAMES {
                std::hint::black_box(eventfull_view::series::layout_into(run.chain(), &track, &input, &mut lane).ok());
            }
        });
        let size = vec2(LANE_PX as f32, 72.0);
        s.row(paint_path, "frame, layout and paint, warm", FRAMES as u64, || {
            for _ in 0..FRAMES {
                eventfull_view::series::layout_into(run.chain(), &track, &input, &mut lane).ok();
                std::hint::black_box(painting.lane(size, Orientation::Horizontal, Body::Series(&lane)));
            }
        });
    }
    Ok(())
}

/// ww_tape alone: a series chunk and a records block written into a memory tape, then the tape opened and every
/// block read back into one reused buffer.
fn tape(s: &mut Survey) -> Res<()> {
    use ww_tape::{BlockKind, MemSink, OpenOptions, SyncPolicy, TapeReader, TapeWriter};
    let e = |e: &dyn std::fmt::Debug| format!("{e:?}");
    let (mut defs, track) = crate::tape_defs::definitions()?;
    let events = crate::tape_defs::events_track(&mut defs)?;
    let count = u32::try_from(TAPE_CHUNK_BYTES / 2)?;
    let samples: Vec<u8> = (0..TAPE_CHUNK_BYTES).map(|i| (i * 31 % 251) as u8).collect();
    let spec = ww_tape::ColumnSpec {
        kind: ww_tape::ColumnKind::Samples,
        codec: Codec::RAW,
        param: 0,
        len: samples.len(),
    };
    let columns = [(spec, samples.as_slice())];
    let heads: Vec<_> = (0..TAPE_CHUNKS).map(|k| crate::tape_defs::head(track, k, count)).collect::<Res<_>>()?;
    let mut w = TapeWriter::create_on(MemSink::new(), SyncPolicy::None);
    // the first chunk starts the grid and the tape's index: what every later chunk does not
    w.write_chunk(&defs, &heads[0], &columns).map_err(|x| e(&x))?;
    let written = s.row("tape-write-chunk", "series chunk of 1 MiB into a MemSink", TAPE_CHUNKS - 1, || {
        heads.iter().skip(1).try_for_each(|h| w.write_chunk(&defs, h, &columns).map(|_| ()))
    });
    written.map_err(|x| e(&x))?;
    let item = vec![0xa5u8; RECORD_BYTES];
    let mut buf = vec![0u8; RECORD_BYTES + 256];
    let clock = ww_tape::ClockNum::new(1);
    let records = s.row("tape-write-records", "records block of one 4000 B item", TAPE_CHUNKS, || -> Res<()> {
        for k in 0..TAPE_CHUNKS {
            let mut b = ww_tape::BlockWriter::new(&mut buf, BlockKind::Records, w.next_id(), &[clock]).map_err(|x| e(&x))?;
            b.push(events, ww_tape::ClockTime::new(clock, k.cast_signed()), &[&item]).map_err(|x| e(&x))?;
            let n = b.finish();
            w.write_block(&defs, &buf[..n]).map_err(|x| e(&x))?;
        }
        Ok(())
    });
    records?;
    let tape = w.sink().tape();
    w.close().map_err(|x| e(&x))?;
    let bytes = tape.to_vec().map_err(|x| e(&x))?;
    let r = s.row("tape-open", "open of a tape in memory", 1, || {
        TapeReader::open_with(bytes.as_slice(), OpenOptions::default())
    });
    let r = r.map_err(|x| e(&x))?;
    let entries = s.row("tape-entries", "entry", 2 * TAPE_CHUNKS, || r.entries(0)).map_err(|x| e(&x))?;
    let mut out = Vec::new();
    r.read_block(0, &entries[0], &mut out).map_err(|x| e(&x))?;
    let n = entries.len() as u64;
    let read = s.row("tape-read-block", "block into a reused buffer", n, || {
        entries.iter().try_for_each(|x| r.read_block(0, x, &mut out).map(|_| ()))
    });
    read.map_err(|x| e(&x))?;
    Ok(())
}
