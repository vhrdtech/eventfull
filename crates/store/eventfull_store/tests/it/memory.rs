//! A run of a project kept in memory ([ProjectFile::memory](eventfull_store::ProjectFile::memory)): its pieces stay
//! within the bound, what it drops is counted, and a reader in the process reads and follows it as it reads a chain of
//! files.

use eventfull_store::{
    ChainReader, ChunkCache, CloseAs, Dropped, MEMORY_BYTES_MIN, MemoryBound, MemoryChain, OpenFiles, PieceSources, ProjectOptions,
    ReadMode, Refused, Rescanned, RunOptions, SeriesChain, StoreError, default_codec,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_tape::{ByteSource, Element, SyncPolicy};

use crate::common::{self, W};
use crate::refresh::{assert_same, ms_series, second, warm};
use crate::series::id;

/// The bound of these tests' runs, the smallest one taken: a piece is cut at an eighth of it.
const BOUND: u64 = MEMORY_BYTES_MIN;

fn events_track() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "ev", "a", eventfull_core::EventsDef::INSTANTS)
}

/// A run in memory of [second]'s four 1 ms series and one events track, all in the one chain.
pub(crate) fn memory_run() -> W {
    memory_run_of(BOUND)
}

/// [memory_run] bounded at `bytes_max`.
fn memory_run_of(bytes_max: u64) -> W {
    memory_run_with(bytes_max, |_| {})
}

/// [memory_run] bounded at `bytes_max`, its options changed by `options`.
fn memory_run_with(bytes_max: u64, options: impl FnOnce(&mut RunOptions)) -> W {
    memory_run_cut(bytes_max, 0, options)
}

/// [memory_run_with] whose pieces are cut at `piece_bytes` (0: the bound's piece).
fn memory_run_cut(bytes_max: u64, piece_bytes: u64, options: impl FnOnce(&mut RunOptions)) -> W {
    let mut o = RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    options(&mut o);
    let mut project = ProjectOptions::deterministic();
    project.cut.bytes = exact_units::Bytes::new(piece_bytes);
    let w = common::in_memory_on(&common::run_record(51), o, project, MemoryBound::dropping(bytes_max)).expect("create");
    let mut w = W::new(w);
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    for n in 0..4 {
        w.add_series_track(&ms_series(n), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("series");
    }
    w.add_events_track(&events_track()).expect("events");
    w
}

pub(crate) fn chain(w: &W) -> MemoryChain {
    w.memory_chain().expect("listed").expect("a run in memory")
}

/// Whatever how long the run, its pieces hold at most the bound and the piece being written, and every piece is either
/// held or counted as dropped.
#[test]
fn a_memory_run_holds_its_bound_and_counts_what_it_drops() {
    let mut w = memory_run();
    assert!(w.w.project.path().is_none(), "no file");
    let mut largest = 0;
    let mut s = 0;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces <= 20 {
        assert!(s < 3000, "{s} seconds and fewer than 21 pieces dropped");
        second(&mut w, s);
        s += 1;
        let held = w.memory_held().expect("in memory").expect("held");
        let c = chain(&w);
        let sizes: Vec<u64> = (c.first()..c.count()).map(|i| c.open(i).expect("held").size().expect("size")).collect();
        largest = largest.max(sizes.iter().copied().max().unwrap_or(0));
        assert!(held.bytes <= BOUND + largest, "second {s}: {held:?}, pieces up to {largest} bytes");
        assert_eq!(held.first_piece, held.dropped_pieces, "second {s}: the oldest are dropped, in order");
        assert_eq!(c.first() as u64, held.first_piece, "second {s}: sources numbered by piece");
        assert_eq!(held.pieces, sizes.len() as u64, "second {s}: a reader finds every piece held");
        assert_eq!(held.bytes, sizes.iter().sum::<u64>(), "second {s}");
    }
    let held = w.memory_held().expect("in memory").expect("held");
    assert!(held.dropped_pieces > 20, "{held:?}");
    assert!(held.dropped_bytes > 20 * BOUND / 16, "{held:?}");
    // a piece carries the definitions at its head, past the cut's budget, eventfull_core's bundle the largest of them;
    // a piece in memory gets no near copy of them (ww_tape's TRACK-12), which guards against a lost sector
    let carried = eventfull_core::SNAPSHOT_BUNDLE.len() as u64;
    assert!(largest <= BOUND / 8 + (64 << 10) + carried, "a piece is cut at an eighth of the bound: {largest}");
    w.close(CloseAs::Closed).expect("close");
}

/// What the bound drops reads as deliberately missing: the run's state names each track's dropped stretch, from its
/// first item to the first one held, and the bound that dropped it.
#[test]
fn a_drop_is_recorded_as_evicted_up_to_the_first_item_held() {
    let mut w = memory_run();
    let mut s = 0;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 6 {
        assert!(s < 3000, "{s} seconds and fewer than 6 pieces dropped");
        second(&mut w, s);
        s += 1;
    }
    let run = w.id();
    let state = w.w.project.state();
    let evicted = &state.runs.get(&run).expect("the run").evicted;
    let ev = evicted.get(&id(&events_track())).expect("the events track lost items");
    let [e] = ev.as_slice() else { panic!("one stretch: {ev:?}") };
    assert_eq!(e.bytes_max.get(), BOUND, "{e:?}");
    assert_eq!(e.span.start, Tick(0), "from the first item: {e:?}");
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    r.refresh().expect("refresh");
    let reads = r.event_reads(id(&events_track())).expect("reads");
    let dropped = TickSpan::new(Tick(i64::MIN), e.span.end).expect("a span");
    assert_eq!(reads.count(dropped).expect("count").items, 0, "nothing held before the hole's end: {e:?}");
    let at_end = TickSpan::new(e.span.end, Tick(e.span.end.0 + 1)).expect("a span");
    assert_eq!(
        reads.count(at_end).expect("count").items,
        1,
        "the first item held starts where the hole ends: {e:?}"
    );
    for n in 0..4 {
        let series = evicted.get(&id(&ms_series(n))).expect("each series lost samples");
        assert!(series.iter().all(|e| e.span.start == Tick(0) && e.bytes_max.get() == BOUND), "{n}: {series:?}");
    }
    w.close(CloseAs::Closed).expect("close");
}

/// A bound below [MEMORY_BYTES_MIN] is refused; the minimum is taken.
#[test]
fn a_bound_below_the_least_is_refused() {
    for bytes_max in [0, 7, MEMORY_BYTES_MIN - 1] {
        let got = common::in_memory(&common::run_record(52), RunOptions::deterministic(), MemoryBound::dropping(bytes_max));
        assert!(
            matches!(got, Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max: b })) if b == bytes_max),
            "{bytes_max}: {:?}",
            got.map(|_| ())
        );
    }
    let bound = MemoryBound::dropping(MEMORY_BYTES_MIN);
    common::in_memory(&common::run_record(53), RunOptions::deterministic(), bound).expect("the least bound");
}

/// The verdict cells of the chunks a drop let go go too, in the writer's table and in a reader's: each holds cells for
/// the chunks held, however many were dropped.
#[test]
fn a_drop_lets_go_of_the_verdict_cells_of_its_chunks() {
    let mut w = memory_run();
    second(&mut w, 0);
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let ev = id(&events_track());
    let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    let mut s = 1;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 40 {
        assert!(s < 3000, "{s} seconds and fewer than 40 pieces dropped");
        second(&mut w, s);
        r.refresh().expect("refresh");
        // a read gives the reader's chunks their cells, a zoomed-out series read its summary blocks theirs
        r.event_reads(ev).expect("reads").count(all).expect("count");
        let series = id(&ms_series(0));
        let held = r
            .chunks(series)
            .unwrap()
            .first()
            .map(|c| c.first_item)
            .zip(r.chunks(series).unwrap().last().map(|c| c.first_item + c.count));
        if let Some((from, to)) = held {
            for (level, _) in r.series_levels(series).expect("levels") {
                r.series_summaries(series, level, from..to).expect("summaries");
            }
        }
        s += 1;
    }
    let snapshot = w.live().snapshot();
    let held: usize = snapshot.tracks.values().map(|t| t.sealed.len()).sum();
    let pieces = w.memory_held().expect("in memory").expect("held");
    assert!(pieces.dropped_pieces > 4 * pieces.pieces, "the run dropped most of its pieces: {pieces:?}");
    assert!(
        w.live().verdict_cells() <= held,
        "the writer holds {} cells for {held} chunks",
        w.live().verdict_cells()
    );
    let reader_held: usize = r.tracks().map(|(t, _)| r.chunks(t).unwrap().len()).sum();
    assert!(
        r.verdict_cells() <= reader_held,
        "the reader holds {} cells for {reader_held} chunks",
        r.verdict_cells()
    );
}

/// A reader of a run in memory, refreshed each second while the bound drops pieces, reads what a fresh open reads, in
/// place: the pieces dropped leave its lists, the others keep their numbers.
#[test]
fn a_memory_chain_refreshed_across_drops_reads_what_a_fresh_open_reads() {
    let mut w = memory_run();
    second(&mut w, 0);
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let mut drops = 0;
    let mut s = 0;
    while drops <= 5 {
        assert!(s < 3000, "{s} seconds and {drops} refreshes dropped pieces");
        s += 1;
        let dropped = w.memory_held().expect("in memory").expect("held").dropped_pieces;
        second(&mut w, s);
        warm(&r);
        let got = r.refresh().expect("refresh");
        let now = w.memory_held().expect("in memory").expect("held").dropped_pieces;
        assert!(!got.reopened, "second {s}: read on in place");
        drops += usize::from(now != dropped);
        assert!(got.tracks.contains(&id(&ms_series(0))), "second {s}: {got:?}");
        assert_eq!(r.pieces().first() as u64, now, "second {s}: pieces numbered by the run's");
        let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
        assert_same(&r, &fresh, &format!("second {s}"));
        let ev = eventfull_store::describe::track_def_id(&events_track());
        let writer = w.live().snapshot().tracks[&ev].dropped();
        assert_eq!(r.dropped(ev).unwrap(), fresh.dropped(ev).unwrap(), "second {s}");
        assert_eq!(
            r.dropped(ev).unwrap().map(|d| d.items),
            writer.map(|d| d.items),
            "second {s}: the writer drops what the reader does"
        );
        if let Some(d) = r.dropped(ev).unwrap() {
            let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
            let count = r.event_reads(ev).expect("reads").count(all).expect("count");
            assert_eq!((count.dropped.clone(), count.lost_at_ends.len()), (Some(d.items), 0), "second {s}: {count:?}");
        }
    }
    w.close(CloseAs::Closed).expect("close");
    r.refresh().expect("refresh");
    assert_eq!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::piece::CloseReason::Closed });
    assert_same(
        &r,
        &ChainReader::open_as(chain_of_finished(&r), ReadMode::Prefix, r.described().owner()).expect("open"),
        "finished",
    );
}

/// The chain a reader reads, for a fresh open after its writer ended.
fn chain_of_finished(r: &ChainReader<MemoryChain>) -> MemoryChain {
    r.sources().clone()
}

/// A chain whose first pieces were dropped reads from the first piece held: each track from its first chunk there,
/// which the writer names ([RunWriter::memory_first_tick]).
#[test]
fn a_memory_chain_whose_first_pieces_are_gone_reads() {
    let mut w = memory_run();
    let mut seconds = 0;
    while w.memory_held().expect("in memory").expect("held").first_piece <= 10 {
        assert!(seconds < 3000, "{seconds} seconds and 10 pieces held");
        second(&mut w, seconds);
        seconds += 1;
    }
    let r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    assert!(r.damage().is_empty(), "{:?}", r.damage());
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let items = r.items(ev, None).expect("items");
    assert_eq!(items.stopped, None);
    let first = items.items.first().expect("events held").start;
    assert_eq!(w.memory_first_tick(Some(ev)), Some(first));
    assert!(first > 0, "the first seconds' events are gone");
    // five events a second, at 0 to 400 ms: none missing after the first one held
    let want: Vec<i64> = (0..i64::try_from(seconds).expect("small"))
        .flat_map(|s| (0..5).map(move |k| s * 1_000_000_000 + k * 100_000_000))
        .filter(|t| *t >= first)
        .collect();
    assert_eq!(items.items.iter().map(|i| i.start).collect::<Vec<_>>(), want);
    let samples = r.samples::<i32>(id(&ms_series(0)), None).expect("samples");
    let s0 = &samples.runs[0];
    assert_eq!(
        s0.values.len() as u64,
        seconds as u64 * 1000 - s0.first_index,
        "every sample from the first one held"
    );
    assert_eq!(w.memory_first_tick(Some(id(&ms_series(0)))), Some(s0.first_index.cast_signed() * 1_000_000));
    assert!(w.memory_first_tick(None) <= Some(first));
}

/// The explain of a memory run whose first pieces went, read on in place, counts the chunks held and only them: the
/// bytes, the largest chunk and the item tree's blocks a fresh open of the same pieces counts, the items dropped
/// apart.
#[test]
fn the_explain_of_a_memory_run_counts_only_the_chunks_held() {
    let mut w = memory_run();
    second(&mut w, 0);
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let mut seconds = 1;
    while w.memory_held().expect("in memory").expect("held").first_piece <= 10 {
        assert!(seconds < 3000, "{seconds} seconds and 10 pieces held");
        second(&mut w, seconds);
        seconds += 1;
        assert!(!r.refresh().expect("refresh").reopened, "second {seconds}: read on in place");
    }
    let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    let (x, y) = (
        r.event_reads(ev).expect("reads").explain(all, 64),
        fresh.event_reads(ev).expect("reads").explain(all, 64),
    );
    assert!(x.dropped > 0, "the first seconds' events are gone: {}", x.dropped);
    assert_eq!(x.dropped, y.dropped);
    assert_eq!((x.total, x.items, x.bytes, x.largest), (y.total, y.items, y.bytes, y.largest));
    assert_eq!(x.bytes, x.groups.iter().map(|g| g.bytes).sum::<u64>(), "the groups hold every byte counted");
    assert_eq!(x.items, x.groups.iter().map(|g| g.items).sum::<u64>());
    assert!(x.largest > 0 && x.largest <= x.bytes, "{} of {}", x.largest, x.bytes);
    let tree = |e: &eventfull_store::ChunksExplain| -> Vec<_> {
        e.levels
            .iter()
            .filter(|l| matches!(l.rung, eventfull_store::Rung::Tree(_)))
            .map(|l| (l.rung, l.total, l.blocks.clone()))
            .collect()
    };
    assert!(!tree(&y).is_empty(), "the item tree has levels");
    assert_eq!(tree(&x), tree(&y), "the item tree's blocks of the chunks held");
}

/// A memory run whose largest chunk is its first: read on in place, its explain names the largest chunk held, as a
/// fresh open of the same pieces does at every second, also once that first chunk is gone.
#[test]
fn the_explain_of_a_memory_run_lets_go_of_its_largest_chunk() {
    let mut w = memory_run();
    for k in 0..5i64 {
        w.push(1, Tick(k), Tick(k), 0, &[7; 3000]).expect("push");
    }
    second(&mut w, 0);
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let first = r.event_reads(ev).expect("reads").explain(all, 64).largest;
    let mut seconds = 1;
    let mut last = first;
    while w.memory_held().expect("in memory").expect("held").first_piece <= 3 {
        assert!(seconds < 3000, "{seconds} seconds and 3 pieces held");
        second(&mut w, seconds);
        seconds += 1;
        assert!(!r.refresh().expect("refresh").reopened, "second {seconds}: read on in place");
        let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
        let (x, y) = (
            r.event_reads(ev).expect("reads").explain(all, 64),
            fresh.event_reads(ev).expect("reads").explain(all, 64),
        );
        assert_eq!((x.total, x.bytes, x.largest), (y.total, y.bytes, y.largest), "second {seconds}");
        last = x.largest;
    }
    assert!(last < first, "the first chunk of {first} bytes is gone, the largest now {last}");
}

/// The writer's own live reads read sealed chunks of a run in memory through the chunk cache.
#[test]
fn the_live_chunk_cache_reads_a_memory_run() {
    let mut w = memory_run();
    for s in 0..3 {
        second(&mut w, s);
    }
    let cache = ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let snapshot = w.live().snapshot();
    let t = &snapshot.tracks[&ev];
    assert!(t.sealed.len() >= 3, "sealed chunks");
    let read = t.items(None, &cache).expect("items");
    assert_eq!(read.stopped, None);
    let starts: Vec<i64> = read.items.iter().map(|i| i.start).collect();
    let want: Vec<i64> = (0..3).flat_map(|s| (0..5).map(move |k| s * 1_000_000_000 + k * 100_000_000)).collect();
    assert_eq!(starts, want);
    assert!(cache.bytes() > 0, "the chunks are in the cache");
}

/// A memory project keeps no stream file: a series asking for a chain of its own goes to the project's pieces. A late
/// item goes to the run's backfill run in the same memory project, as in a file, and reads back from its pieces.
#[test]
fn a_memory_run_keeps_every_series_and_late_item_in_its_pieces() {
    let mut w = memory_run();
    w.chain = crate::common::own_series();
    w.add_series_track(&ms_series(9), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("an own chain goes to the project's pieces");
    w.push_samples(29, &[1i32, 2, 3]).expect("samples");
    let series = id(&ms_series(9));
    let chain_now = chain(&w);
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.streams.is_empty(), "no stream file: {:?}", done.streams);
    let r = ChainReader::open_as(chain_now, ReadMode::Prefix, eventfull_store::TrackOwner::Of(done.id.to_tape())).expect("open");
    let runs = r.samples::<i32>(series, None).expect("samples").runs;
    assert_eq!(runs.iter().flat_map(|s| s.values.iter().copied()).collect::<Vec<_>>(), [1, 2, 3]);
    let mut o = RunOptions::deterministic();
    o.window = 0;
    let mut w = W::new(common::in_memory(&common::run_record(52), o, MemoryBound::default()).expect("create"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&events_track()).expect("events");
    w.push(1, Tick(10), Tick(10), 0, b"a").expect("push");
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("a late item goes to the backfill run");
    w.push(1, Tick(10), Tick(10), 0, b"b").expect("an equal start is not late");
    let ev = eventfull_store::describe::track_def_id(&events_track());
    assert_eq!(w.live().snapshot().tracks[&ev].late_items(), 1);
    let chain = chain(&w);
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(done.late_items.get(&ev), Some(&1));
    let backfill = done.backfill.expect("a backfill run");
    let r = ChainReader::open_as(chain, ReadMode::Prefix, eventfull_store::TrackOwner::Of(backfill.id.to_tape())).expect("open");
    let items = r.items(ev, None).expect("items");
    assert_eq!(
        items.items.iter().map(|i| (i.start, i.payload.clone())).collect::<Vec<_>>(),
        [(5, b"late".to_vec())]
    );
}

/// Once the bound drops pieces, the writer's live lists name no chunk of them: a snapshot taken after reads every
/// sealed item still held, and a read through a snapshot taken before, of a chunk no cache holds, answers that it is no
/// longer held.
#[test]
fn the_live_lists_drop_the_chunks_of_dropped_pieces() {
    let mut w = memory_run();
    let ev = eventfull_store::describe::track_def_id(&events_track());
    second(&mut w, 0);
    let before = w.live().snapshot();
    let mut s = 1;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 3 {
        second(&mut w, s);
        s += 1;
    }
    let first = w.memory_held().expect("in memory").expect("held").first_piece;
    let after = w.live().snapshot();
    let t = &after.tracks[&ev];
    assert!(t.sealed.iter().all(|c| c.piece.seq >= first), "no chunk of a dropped piece is named");
    let cache = ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let read = t.items(None, &cache).expect("items");
    assert_eq!(read.stopped, None);
    let starts: Vec<i64> = read.items.iter().map(|i| i.start).collect();
    let held_from = w.memory_first_tick(Some(ev)).expect("events held");
    let want: Vec<i64> = (0..i64::try_from(s).expect("small"))
        .flat_map(|s| (0..5).map(move |k| s * 1_000_000_000 + k * 100_000_000))
        .filter(|t| *t >= held_from)
        .collect();
    assert_eq!(starts, want);
    let old = before.tracks[&ev].items(None, &ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX)));
    assert!(matches!(old, Err(StoreError::NoLongerHeld { piece: 0 })), "{old:?}");
}

/// A piece in memory whose reads are counted.
struct CountedTape {
    tape: Arc<eventfull_store::ProjectPiece>,
    bytes: Arc<AtomicU64>,
}

impl ByteSource for CountedTape {
    type Error = <MemoryChain as PieceSources>::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        self.tape.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.tape.read_at(offset, buf)
    }
}

/// A run's pieces in memory whose reads are counted.
#[derive(Clone)]
struct Counted {
    chain: MemoryChain,
    bytes: Arc<AtomicU64>,
}

impl PieceSources for Counted {
    type Error = <MemoryChain as PieceSources>::Error;
    type Source = CountedTape;

    fn count(&self) -> usize {
        self.chain.count()
    }

    fn first(&self) -> usize {
        self.chain.first()
    }

    fn open(&self, i: usize) -> Result<Arc<CountedTape>, StoreError> {
        Ok(Arc::new(CountedTape { tape: self.chain.open(i)?, bytes: Arc::clone(&self.bytes) }))
    }

    fn in_memory(&self) -> bool {
        true
    }

    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        self.chain.rescan()
    }
}

/// What the refreshes of a reader of a run in memory bounded at `bytes_max`, its pieces cut at `piece_bytes` (0: the
/// bound's piece), cost, one after each second while its bound drops pieces: the most allocations, bytes allocated and
/// bytes read of a refresh that dropped pieces, of one that didn't but started a new piece, and of one that read
/// only an entry of the run's facts track, as each drop writes one (an Evicted entry).
fn drop_work(bytes_max: u64, piece_bytes: u64) -> ([u64; 3], [u64; 3], [u64; 3]) {
    let mut w = memory_run_cut(bytes_max, piece_bytes, |_| {});
    second(&mut w, 0);
    let bytes = Arc::new(AtomicU64::new(0));
    let mut r = ChainReader::open_as(Counted { chain: chain(&w), bytes: Arc::clone(&bytes) }, ReadMode::Prefix, w.owner()).expect("open");
    let (mut drops, mut cuts) = ([0; 3], [0; 3]);
    let (mut dropping, mut cutting) = (0, 0);
    let mut s = 1;
    while dropping < 12 {
        let before = w.memory_held().expect("in memory").expect("held");
        second(&mut w, s);
        s += 1;
        warm(&r);
        let now = w.memory_held().expect("in memory").expect("held");
        bytes.store(0, Ordering::Relaxed);
        let (n0, b0) = crate::alloc::counts();
        let got = r.refresh().expect("refresh");
        let (n1, b1) = crate::alloc::counts();
        assert!(!got.reopened, "second {s}: read on in place");
        let step = [n1 - n0, b1 - b0, bytes.load(Ordering::Relaxed)];
        let most = match (
            now.dropped_pieces != before.dropped_pieces,
            now.first_piece + now.pieces != before.first_piece + before.pieces,
        ) {
            (true, _) => {
                dropping += 1;
                &mut drops
            }
            (false, true) => {
                cutting += 1;
                &mut cuts
            }
            (false, false) => continue,
        };
        for (m, v) in most.iter_mut().zip(step) {
            *m = (*m).max(v);
        }
    }
    assert!(cutting >= 4, "{cutting} pieces started before the bound dropped any");
    let mut entry = [0; 3];
    let (run, ev) = (w.id(), id(&events_track()));
    for k in 0..4 {
        let at = (1 << 50) + 10 * k;
        let span = TickSpan::new(Tick(at), Tick(at + 5)).expect("a span");
        w.w.project
            .call(eventfull_core::CallOwned::Gap(eventfull_core::Gap { run, track: ev, span }))
            .expect("gap");
        w.w.project.flush().expect("flush");
        warm(&r);
        bytes.store(0, Ordering::Relaxed);
        let (n0, b0) = crate::alloc::counts();
        r.refresh().expect("refresh");
        let (n1, b1) = crate::alloc::counts();
        for (m, v) in entry.iter_mut().zip([n1 - n0, b1 - b0, bytes.load(Ordering::Relaxed)]) {
            *m = (*m).max(v);
        }
    }
    (drops, cuts, entry)
}

/// A refresh that drops pieces does the work of one that starts a piece and reads the drop's Evicted entry: no more
/// allocations, bytes allocated or bytes read beyond a quarter. With eight times the bound, so eight times the chunks
/// held, the same allocations and bytes allocated, whether its pieces are eight times larger or eight times as many;
/// reading the chain again would read every piece held.
#[test]
fn a_refresh_that_drops_pieces_costs_what_a_cut_costs_whatever_the_bound() {
    let small = drop_work(BOUND, 0);
    let big = drop_work(8 * BOUND, 0);
    let many = drop_work(8 * BOUND, BOUND / 8);
    for (i, what) in ["allocations", "bytes allocated", "bytes read"].iter().enumerate() {
        for (run, (drops, cuts, entry)) in [("bound", small), ("8 times the bound", big), ("8 times the pieces", many)] {
            let (d, c, e) = (drops[i], cuts[i], entry[i]);
            assert!(d <= c + c / 4 + e, "{what}, {run}: {d} at a drop, {c} at a cut, {e} for an entry");
        }
    }
    for (i, what) in ["allocations", "bytes allocated"].iter().enumerate() {
        let d = small.0[i];
        for (run, (drops, _, _)) in [("8 times the bound", big), ("8 times the pieces", many)] {
            assert!(drops[i] <= d + d / 4, "{what}: {} at a drop with {run}, {d} with the bound", drops[i]);
        }
    }
}

/// `r`'s reads of `quiet`, wholly dropped as `dropped` names, go on from the drop.
fn assert_reads_go_on_from_the_drop<P: PieceSources + Sync>(r: &ChainReader<P>, who: &str, quiet: TrackId, dropped: &Dropped) {
    let all = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("a span");
    assert!(r.tracks().any(|(id, _)| id == quiet), "a track wholly dropped is still one of the chain's ({who})");
    assert_eq!(
        r.dropped(quiet).expect("the chain reads"),
        Some(dropped.clone()),
        "{who} names what the writer dropped"
    );
    let reads = r.event_reads(quiet).expect("reads");
    assert_eq!(
        (reads.end_ordinal(), reads.extent(), reads.len()),
        (15, None, 0),
        "{who}'s ordinals go on from the drop"
    );
    let count = reads.count(all).expect("count");
    assert_eq!(
        (count.items, count.dropped.clone(), count.lost_at_ends.clone()),
        (0, Some(0..15), Vec::new()),
        "{who}: {count:?}"
    );
}

/// A track quiet since its first items, all dropped with their piece, keeps its count: its next item takes the ordinal
/// after them, and its snapshot names what was dropped.
#[test]
fn a_track_wholly_dropped_keeps_its_count() {
    let mut w = memory_run();
    w.add_events_track(&common::track(2, 1, "quiet", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("events");
    let quiet = eventfull_store::describe::track_def_id(&common::track(2, 1, "quiet", "a", eventfull_core::EventsDef::INSTANTS));
    for k in 0..15 {
        w.push(2, Tick(k), Tick(k), 0, b"q").expect("push");
    }
    second(&mut w, 0);
    let mut follower = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let mut s = 1;
    while !w.live().snapshot().tracks[&quiet].sealed.is_empty() {
        assert!(
            s < 3000,
            "{s} seconds and the quiet track's chunks still held: {:?} {:?}",
            w.live().snapshot().tracks[&quiet].sealed.iter().map(|c| c.piece.seq).collect::<Vec<_>>(),
            w.memory_held()
        );
        second(&mut w, s);
        follower.refresh().expect("refresh");
        s += 1;
    }
    let t = &w.live().snapshot().tracks[&quiet];
    assert_eq!(t.len(), 15);
    let dropped = Dropped { items: 0..15, last_tick_dropped: 14, first_tick_held: None };
    assert_eq!(t.dropped(), Some(dropped.clone()));
    let cache = Arc::new(ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX)));
    let reads = t.reads(Arc::clone(&cache)).expect("reads");
    assert_eq!(
        (reads.end_ordinal(), reads.extent(), reads.len()),
        (15, None, 0),
        "the writer's reads go on from the drop"
    );
    let r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    for (r, who) in [(&r, "a fresh open"), (&follower, "a follower")] {
        assert_reads_go_on_from_the_drop(r, who, quiet, &dropped);
    }
    let t0 = i64::try_from(s).expect("small") * 1_000_000_000;
    w.push(2, Tick(t0), Tick(t0), 0, b"q").expect("push");
    let t = &w.live().snapshot().tracks[&quiet];
    assert_eq!(t.dropped(), Some(Dropped { first_tick_held: Some(t0), ..dropped }));
    let read = t.items(None, &cache).expect("items");
    assert_eq!(read.items.iter().map(|i| (i.ordinal, i.start)).collect::<Vec<_>>(), [(15, t0)]);
    w.seal_all().expect("seal");
    let t = &w.live().snapshot().tracks[&quiet];
    assert_eq!(t.sealed_items(), 16);
    assert_eq!(t.items(None, &cache).expect("items").items.first().map(|i| i.ordinal), Some(15));
}

/// A track whose chunks were all dropped keeps its definition: a fresh open names its kind, clock and label as a
/// follower does: each new piece starts with the definitions of the tracks it carries.
#[test]
fn a_track_wholly_dropped_keeps_its_definition() {
    let mut w = memory_run();
    let quiet_def = common::track(2, 1, "quiet", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&quiet_def).expect("events");
    let quiet = eventfull_store::describe::track_def_id(&quiet_def);
    w.push(2, Tick(0), Tick(0), 0, b"q").expect("push");
    second(&mut w, 0);
    let mut follower = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let mut s = 1;
    while !w.live().snapshot().tracks[&quiet].sealed.is_empty() {
        assert!(s < 3000, "{s} seconds and the quiet track's chunks still held");
        second(&mut w, s);
        follower.refresh().expect("refresh");
        s += 1;
    }
    let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    for (r, who) in [(&fresh, "a fresh open"), (&follower, "a follower")] {
        let def = r.tracks().find(|(id, _)| *id == quiet).and_then(|(_, def)| def.cloned());
        assert_eq!(def.map(|d| d.label), Some(quiet_def.label.clone()), "{who}");
    }
    assert_same(&follower, &fresh, "definitions after the drop");
}

/// A chunk cache read from while the bound drops pieces lets go of their chunks: it ends holding what a cache that
/// read only the chunks still held holds.
#[test]
fn the_chunk_cache_lets_go_of_dropped_pieces() {
    let mut w = memory_run();
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let cache = ChunkCache::new(64 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let mut s = 0;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 5 {
        assert!(s < 3000, "{s} seconds and fewer than 5 pieces dropped");
        second(&mut w, s);
        s += 1;
        w.live().snapshot().tracks[&ev].items(None, &cache).expect("items");
    }
    let fresh = ChunkCache::new(64 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    w.live().snapshot().tracks[&ev].items(None, &fresh).expect("items");
    assert!(fresh.bytes() > 0);
    assert_eq!(cache.bytes(), fresh.bytes());
}

/// A piece in memory whose read number `fail_at` of all fails, once.
struct FailingTape {
    tape: Arc<eventfull_store::ProjectPiece>,
    reads: Arc<AtomicU64>,
    fail_at: Arc<AtomicU64>,
}

impl ByteSource for FailingTape {
    type Error = <MemoryChain as PieceSources>::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        self.tape.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        if self.reads.fetch_add(1, Ordering::Relaxed) == self.fail_at.load(Ordering::Relaxed) {
            return Err(eventfull_store::PieceError::Memory(ww_tape::sink::MemError::OutOfRange));
        }
        self.tape.read_at(offset, buf)
    }
}

/// A run's pieces in memory, one of whose reads fails ([FailingTape]).
#[derive(Clone)]
struct Failing {
    chain: MemoryChain,
    reads: Arc<AtomicU64>,
    fail_at: Arc<AtomicU64>,
}

impl PieceSources for Failing {
    type Error = <MemoryChain as PieceSources>::Error;
    type Source = FailingTape;

    fn count(&self) -> usize {
        self.chain.count()
    }

    fn first(&self) -> usize {
        self.chain.first()
    }

    fn open(&self, i: usize) -> Result<Arc<FailingTape>, StoreError> {
        let (reads, fail_at) = (Arc::clone(&self.reads), Arc::clone(&self.fail_at));
        Ok(Arc::new(FailingTape { tape: self.chain.open(i)?, reads, fail_at }))
    }

    fn in_memory(&self) -> bool {
        true
    }

    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        self.chain.rescan()
    }
}

/// A refresh one of whose reads fails returns the error and leaves its reader as it was, or reads past it; either
/// way the next refresh reads what a fresh open reads, across cuts and drops (review probe T8). Pieces are cut every 4
/// chunks, so most refreshes index new pieces; a twin run written alike counts the reads of a clean refresh, and the
/// failing one moves through them.
#[test]
fn a_refresh_that_meets_a_read_error_leaves_its_reader_whole() {
    let run = || memory_run_with(BOUND, |o| o.cut.chunks = exact_units::Count::new(4));
    let (mut w, mut twin) = (run(), run());
    second(&mut w, 0);
    second(&mut twin, 0);
    let failing = |w: &W| {
        let (reads, fail_at) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(u64::MAX)));
        let sources = Failing {
            chain: chain(w),
            reads: Arc::clone(&reads),
            fail_at: Arc::clone(&fail_at),
        };
        (ChainReader::open_as(sources, ReadMode::Prefix, w.owner()).expect("open"), reads, fail_at)
    };
    let (mut r, reads, fail_at) = failing(&w);
    let (mut clean, clean_reads, _) = failing(&twin);
    let mut failed = 0;
    for k in 0..400u64 {
        second(&mut w, k as usize + 1);
        second(&mut twin, k as usize + 1);
        clean_reads.store(0, Ordering::Relaxed);
        clean.refresh().expect("refresh");
        let n = clean_reads.load(Ordering::Relaxed).max(1);
        reads.store(0, Ordering::Relaxed);
        fail_at.store(k.wrapping_mul(7919) % n, Ordering::Relaxed);
        let got = r.refresh();
        fail_at.store(u64::MAX, Ordering::Relaxed);
        let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
        match got {
            Ok(got) => {
                assert!(!got.reopened, "case {k}");
                assert_same(&r, &fresh, &format!("case {k}: a refresh that returned"));
            }
            Err(_) => failed += 1,
        }
        let got = r.refresh().expect("refresh");
        assert!(!got.reopened, "case {k}");
        assert_same(&r, &fresh, &format!("case {k}: the refresh after"));
        assert_same(&clean, &fresh, &format!("case {k}: the twin"));
    }
    assert!(w.memory_held().expect("in memory").expect("held").dropped_pieces > 5);
    assert!(failed > 100, "{failed} refreshes failed");
}

/// A reader not refreshed while the bound dropped every piece it read drops them all in place and reads the pieces
/// held, as a fresh open does.
#[test]
fn a_reader_behind_its_whole_chain_drops_it_in_place() {
    let mut w = memory_run();
    second(&mut w, 0);
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let read = r.pieces().end() as u64;
    let mut s = 1;
    while w.memory_held().expect("in memory").expect("held").first_piece <= read + 2 {
        assert!(s < 3000, "{s} seconds and the pieces read still held");
        second(&mut w, s);
        s += 1;
    }
    let got = r.refresh().expect("refresh");
    assert!(!got.reopened, "{got:?}");
    assert_same(&r, &ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open"), "behind");
}

/// A state track's puts in the pieces dropped leave a reader's records with them, as a fresh open finds none of them
/// (review mutant M7).
#[test]
fn the_records_of_dropped_pieces_go_with_them() {
    let mut w = memory_run();
    w.add_events_track(&common::state_track()).expect("state");
    second(&mut w, 0);
    let mut r = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
    let (mut drops, mut s) = (0, 1);
    while drops < 4 {
        assert!(s < 3000, "{s} seconds and {drops} refreshes dropped pieces");
        let before = w.memory_held().expect("in memory").expect("held").dropped_pieces;
        let t = i64::try_from(s).expect("small") * 1_000_000_000;
        w.push(2, Tick(t), Tick(t), 0, &t.to_le_bytes()).expect("put");
        second(&mut w, s);
        s += 1;
        let got = r.refresh().expect("refresh");
        assert!(!got.reopened, "second {s}");
        let fresh = ChainReader::open_as(chain(&w), ReadMode::Prefix, w.owner()).expect("open");
        assert_same(&r, &fresh, &format!("second {s}"));
        assert_eq!(r.state_records(2).expect("puts"), fresh.state_records(2).expect("puts"), "second {s}");
        let t = Tick(i64::try_from(s).expect("small") * 1_000_000_000);
        assert_eq!(
            r.state_at(common::state_id(), t).expect("the state reads").expect("state"),
            fresh.state_at(common::state_id(), t).expect("the state reads").expect("state")
        );
        drops += usize::from(w.memory_held().expect("in memory").expect("held").dropped_pieces != before);
    }
}

#[test]
fn a_run_of_puts_alone_stays_within_its_bound() {
    let mut o = RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    let w = common::in_memory(&common::run_record(52), o, MemoryBound::dropping(BOUND)).expect("create");
    let mut w = W::new(w);
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::state_track()).expect("state track");
    let payload = [7u8; 200];
    for i in 0..300_000i64 {
        let mut p = payload;
        p[..8].copy_from_slice(&i.to_le_bytes());
        w.push(2, Tick(i), Tick(i), 0, &p).expect("put");
    }
    let held = w.memory_held().expect("memory").expect("held");
    assert!(held.bytes <= 2 * BOUND, "held {} past bound {}", held.bytes, BOUND);
}

/// A backfill run's pieces are the project's: the bound counts them with its run's, drops the oldest of either, and a
/// reader of the backfill run reads on from what the bound left of it.
#[test]
fn the_bound_counts_the_pieces_of_a_backfill_run() {
    let mut o = RunOptions::deterministic();
    o.window = 0;
    o.sync = SyncPolicy::None;
    let mut w = W::new(common::in_memory(&common::run_record(53), o, MemoryBound::dropping(BOUND)).expect("create"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&events_track()).expect("events");
    w.push(1, Tick(i64::MAX / 2), Tick(i64::MAX / 2), 0, b"newest").expect("push");
    // payloads lz4 does not shrink, so pieces fill by item count
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut payload = [0u8; 256];
    let mut late = 0i64;
    while w.memory_held().expect("in memory").expect("held").dropped_pieces < 8 {
        assert!(late < 200_000, "{late} late items and fewer than 8 pieces dropped");
        for b in &mut payload {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            *b = (x >> 56) as u8;
        }
        w.push(1, Tick(late), Tick(late), 0, &payload).expect("a late item goes to the backfill run");
        late += 1;
        let held = w.memory_held().expect("in memory").expect("held");
        assert!(held.bytes <= BOUND + BOUND / 8 + (64 << 10), "late item {late}: {held:?}");
    }
    let ev = eventfull_store::describe::track_def_id(&events_track());
    let chain = chain(&w);
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.expect("a backfill run");
    let held = chain.seqs().count();
    assert!(held > 0, "pieces held");
    let r = ChainReader::open_as(chain, ReadMode::Prefix, eventfull_store::TrackOwner::Of(backfill.id.to_tape())).expect("open");
    let items = r.items(ev, None).expect("items").items;
    let n = i64::try_from(items.len()).expect("few");
    assert!(n > 0 && n < late, "the bound left {n} of {late} late items");
    let starts: Vec<i64> = items.iter().map(|i| i.start).collect();
    assert_eq!(starts, (late - n..late).collect::<Vec<_>>(), "the newest late items, in order");
}
