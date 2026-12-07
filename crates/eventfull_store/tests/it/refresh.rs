//! A reader following a chain still being written, in place ([ChainReader::refresh]): it reads what a fresh open of
//! the same bytes reads, and a refresh after one more chunk reads a bounded number of bytes, however long the run.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_core::TrackId;
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    ChainReader, ChunksExplain, CloseAs, PieceFiles, PieceSources, ReadMode, Refreshed, Rescanned, RunOptions, Rung, StoreError,
    default_codec,
};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{ByteSource, Element, SyncPolicy, TrackKindOwned};

use crate::common::{self, W};
use crate::series::{id, voltage, wave_i32};

/// Every read a view makes of `r` gives what it gives of `fresh`, a reader opened on the same bytes.
pub(crate) fn assert_same<P: PieceSources + Sync, Q: PieceSources + Sync>(r: &ChainReader<P>, fresh: &ChainReader<Q>, at: &str) {
    assert_eq!(r.pieces(), fresh.pieces(), "{at}: pieces");
    assert_eq!(r.end(), fresh.end(), "{at}: end");
    assert_eq!(r.described(), fresh.described(), "{at}: definitions");
    assert_eq!(r.damage(), fresh.damage(), "{at}: damage");
    let tracks: Vec<_> = fresh.tracks().map(|(id, _)| id).collect();
    assert_eq!(r.tracks().map(|(id, _)| id).collect::<Vec<_>>(), tracks, "{at}: tracks");
    for def in fresh.described().tracks.values() {
        let n = def.number.get();
        assert_eq!(r.records(n), fresh.records(n), "{at}: records of {n}");
        assert_eq!(
            r.state_records(n).expect("the puts read"),
            fresh.state_records(n).expect("the puts read"),
            "{at}: puts of {n}"
        );
    }
    for id in tracks {
        assert_eq!(
            r.chunks(id).expect("the chain reads"),
            fresh.chunks(id).expect("the chain reads"),
            "{at}: chunks of {id:?}"
        );
        match fresh.described().track_by_id(id).map(|d| &d.kind) {
            Some(TrackKindOwned::Events(_)) => {
                assert_events_same(r, fresh, id, at);
            }
            Some(TrackKindOwned::Series(_)) => {
                assert_series_same(r, fresh, id, at);
            }
            _ => {}
        }
    }
}

/// The event reads of `id` in `r` give what they give in `fresh`.
fn assert_events_same<P: PieceSources + Sync, Q: PieceSources + Sync>(r: &ChainReader<P>, fresh: &ChainReader<Q>, id: TrackId, at: &str) {
    assert_eq!(r.items(id, None).expect("items"), fresh.items(id, None).expect("items"), "{at}: items of {id:?}");
    assert_eq!(r.unsealed(id).map(|(f, o)| (f, o.len())), fresh.unsealed(id).map(|(f, o)| (f, o.len())));
    assert_eq!(r.event_tree_levels(id).expect("levels"), fresh.event_tree_levels(id).expect("levels"));
    let (a, b) = (r.event_reads(id).expect("reads"), fresh.event_reads(id).expect("reads"));
    assert_eq!(a.len(), b.len(), "{at}: count of {id:?}");
    assert_eq!(a.extent(), b.extent(), "{at}: extent of {id:?}");
    let end = b.end_ordinal();
    for ordinals in [0..end, end / 3..end, end.saturating_sub(5000)..end] {
        assert_eq!(a.node(ordinals.clone()).expect("node"), b.node(ordinals).expect("node"), "{at}: node of {id:?}");
    }
    if let Some((s, e)) = b.extent() {
        let span = TickSpan::new(Tick(s), Tick(e)).expect("a span");
        assert_eq!(a.count(span).expect("count"), b.count(span).expect("count"), "{at}: count of {id:?}");
        // what is in RAM depends on what each reader read before, not on the chain
        let (x, y) = (a.explain(span, 64), b.explain(span, 64));
        let facts = |e: &ChunksExplain| -> Vec<_> {
            e.groups
                .iter()
                .map(|g| (g.column, g.chunks, g.ordinals, g.ticks, g.items, g.bytes, g.sources))
                .collect()
        };
        assert_eq!(facts(&x), facts(&y), "{at}: chunks explained of {id:?}");
        assert_eq!((x.total, x.items, x.lost, x.damaged), (y.total, y.items, y.lost, y.damaged), "{at}: {id:?}");
        assert_eq!((x.bytes, x.largest, x.dropped), (y.bytes, y.largest, y.dropped), "{at}: bytes of {id:?}");
        assert_eq!((&x.stretches, chain_levels(&x)), (&y.stretches, chain_levels(&y)), "{at}: {id:?}");
    }
}

/// A level's rung, its count of blocks and each block's ordinals, ticks and blocks joined.
type LevelFacts = (Rung, usize, Vec<((u64, u64), Option<(i64, i64)>, usize)>);

/// The block levels of `e` the chain fixes, the item tree's and the stored series levels: which sums a reader holds
/// depends on what it read before.
fn chain_levels(e: &ChunksExplain) -> Vec<LevelFacts> {
    e.levels
        .iter()
        .filter(|l| matches!(l.rung, Rung::Tree(_) | Rung::Series(_)))
        .map(|l| (l.rung, l.total, l.blocks.iter().map(|b| (b.ordinals, b.ticks, b.joined)).collect()))
        .collect()
}

/// The series reads of `id` in `r` give what they give in `fresh`.
fn assert_series_same<P: PieceSources + Sync, Q: PieceSources + Sync>(r: &ChainReader<P>, fresh: &ChainReader<Q>, id: TrackId, at: &str) {
    assert_eq!(
        r.series_timeline(id).expect("timeline"),
        fresh.series_timeline(id).expect("timeline"),
        "{at}: timeline"
    );
    assert_eq!(
        r.samples::<i32>(id, None).expect("samples"),
        fresh.samples::<i32>(id, None).expect("samples"),
        "{at}"
    );
    assert_eq!(r.series_levels(id).expect("levels"), fresh.series_levels(id).expect("levels"), "{at}: levels");
}

/// Every events track's reads and every series' timeline made, so a refresh has kept caches to extend.
pub(crate) fn warm<P: PieceSources + Sync>(r: &ChainReader<P>) {
    let tracks: Vec<_> = r.tracks().map(|(id, d)| (id, d.map(|d| d.kind.clone()))).collect();
    for (id, kind) in tracks {
        match kind {
            Some(TrackKindOwned::Events(_)) => {
                let reads = r.event_reads(id).expect("reads");
                reads.node(0..reads.end_ordinal()).expect("node");
            }
            Some(TrackKindOwned::Series(_)) => {
                r.series_timeline(id).expect("timeline");
            }
            _ => {}
        }
    }
}

fn live_options(chunks_per_piece: u64) -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.sync = SyncPolicy::None;
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    o
}

/// A writer with the three events tracks of [common::workloads] and the voltage series in the shared chain.
fn live_writer(root: &Path, o: RunOptions) -> W {
    let mut w = common::start(root, 31, o);
    w.chain = eventfull_store::SeriesChain::Shared;
    for (def, _) in common::workloads(1, 31) {
        w.add_events_track(&def).expect("track");
    }
    w.add_series_track(&voltage(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("series");
    w
}

#[test]
fn a_reader_refreshed_as_a_writer_seals_reads_what_a_fresh_open_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = live_writer(root.path(), live_options(9));
    let tracks = common::workloads(3000, 31);
    let late = common::track(4, 1, "late", "c", eventfull_core::EventsDef::INSTANTS);
    let run = w.id();
    w.seal_all().expect("seal");
    let mut r = common::open_run(root.path(), run, ReadMode::Prefix).expect("open");
    let mut samples = 0;
    for round in 0..40 {
        for i in round * 75..(round + 1) * 75 {
            for (def, items) in &tracks {
                let it = &items[i];
                w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
            }
        }
        if round == 20 {
            w.add_events_track(&late).expect("a track added while the run goes on");
        }
        if round >= 20 {
            let t = Tick(i64::try_from(round).expect("small"));
            w.push(late.number.get(), t, t, 0, b"late").expect("push");
        }
        w.push_samples(voltage().number.get(), &wave_i32(500, i32::try_from(round).expect("small")))
            .expect("samples");
        samples += 500;
        w.seal_all().expect("seal");
        warm(&r);
        let got = r.refresh().expect("refresh");
        assert!(!got.reopened, "round {round}: read on in place");
        assert!(got.tracks.contains(&id(&voltage())), "round {round}: {got:?}");
        assert!(got.described || round != 20, "round {round}: the new track's definition read");
        assert_same(&r, &common::read_run(root.path(), run), &format!("round {round}"));
    }
    assert!(r.pieces().len() > 3, "{} pieces: the writer cut pieces", r.pieces().len());
    assert_eq!(r.samples::<i32>(id(&voltage()), None).expect("samples").runs[0].values.len(), samples);
    assert!(r.refresh().expect("refresh").is_empty(), "nothing written since");
    w.close(CloseAs::Closed).expect("close");
    let done = r.refresh().expect("refresh");
    assert!(!done.reopened);
    assert_eq!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::piece::CloseReason::Closed });
    assert_same(&r, &common::read_run(root.path(), run), "finished");
}

#[test]
fn a_reader_refreshed_as_the_bytes_grow_reads_what_a_fresh_open_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let from = written(root.path(), 32, 4);
    let other = tempfile::tempdir().expect("scratch");
    let to = other.path();
    let mut r: Option<ChainReader<PieceFiles>> = None;
    let mut reopened = 0;
    // 97 bytes: most steps end inside a block, some inside a piece's head
    grow(root.path(), to, 97, |n| {
        let r = match &mut r {
            Some(r) => {
                reopened += usize::from(r.refresh().expect("refresh").reopened);
                r
            }
            None => r.insert(common::open_run(to, from, ReadMode::Prefix).expect("open")),
        };
        warm(r);
        assert_same(r, &common::read_run(to, from), &format!("step {n}"));
    });
    assert_eq!(reopened, 0, "every step read on in place");
    let r = r.expect("a reader");
    assert_eq!(r.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::piece::CloseReason::Closed });
}

#[test]
fn a_salvaging_reader_reads_the_chain_again_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = live_writer(root.path(), live_options(0));
    w.push(1, Tick(1), Tick(1), 0, b"a").expect("push");
    w.seal_all().expect("seal");
    let run = w.id();
    let mut r = common::open_run(root.path(), run, ReadMode::Salvage).expect("open");
    w.push(1, Tick(2), Tick(2), 0, b"b").expect("push");
    w.seal_all().expect("seal");
    let got = r.refresh().expect("refresh");
    assert!(got.reopened);
    let id = track_def_id(&common::workloads(1, 31)[0].0);
    assert!(got.tracks.contains(&id));
    assert_eq!(r.items(id, None).expect("items").items.len(), 2);
}

/// A piece file whose reads are counted.
struct CountedFile {
    file: Arc<<PieceFiles as PieceSources>::Source>,
    bytes: Arc<AtomicU64>,
}

impl ByteSource for CountedFile {
    type Error = <PieceFiles as PieceSources>::Error;

    fn size(&self) -> Result<u64, Self::Error> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Self::Error> {
        self.bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.file.read_at(offset, buf)
    }
}

/// Piece files whose reads are counted.
#[derive(Clone)]
struct Counted {
    files: PieceFiles,
    bytes: Arc<AtomicU64>,
}

impl PieceSources for Counted {
    type Error = <PieceFiles as PieceSources>::Error;
    type Source = CountedFile;

    fn count(&self) -> usize {
        self.files.count()
    }

    fn open(&self, i: usize) -> Result<Arc<Self::Source>, StoreError> {
        Ok(Arc::new(CountedFile { file: self.files.open(i)?, bytes: Arc::clone(&self.bytes) }))
    }

    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        self.files.rescan()
    }
}

/// Bytes a refresh reads after one more chunk of one events track, with `n` chunks before it in the piece being
/// written, and what it found.
fn refresh_bytes(n: usize) -> (u64, Refreshed) {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = live_writer(root.path(), live_options(0));
    let track = 1;
    for i in 0..i64::try_from(n).expect("small") {
        w.push(track, Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("push");
        w.seal_all().expect("seal");
    }
    let bytes = Arc::new(AtomicU64::new(0));
    let files = PieceFiles::new(
        vec![common::project_path(root.path())],
        eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX),
    );
    let mut r = ChainReader::open_as(Counted { files, bytes: Arc::clone(&bytes) }, ReadMode::Prefix, w.owner()).expect("open");
    warm(&r);
    let t = Tick(i64::try_from(n).expect("small"));
    w.push(track, t, t, 0, &n.to_le_bytes()).expect("push");
    w.seal_all().expect("seal");
    bytes.store(0, Ordering::Relaxed);
    let got = r.refresh().expect("refresh");
    let read = bytes.load(Ordering::Relaxed);
    warm(&r);
    let id = track_def_id(&common::workloads(1, 31)[0].0);
    assert_eq!(r.items(id, None).expect("items").items.len(), n + 1);
    (read, got)
}

#[test]
fn a_refresh_after_one_more_chunk_reads_a_bounded_number_of_bytes() {
    let id = track_def_id(&common::workloads(1, 31)[0].0);
    let (few, got) = refresh_bytes(100);
    assert!(!got.reopened);
    assert!(got.tracks.contains(&id), "{got:?}");
    let (many, got) = refresh_bytes(10_000);
    assert!(!got.reopened);
    assert!(got.tracks.contains(&id), "{got:?}");
    // the new chunk block and what follows it: none of the chunks before
    assert!(few <= 1 << 10, "{few} bytes read after 100 chunks");
    assert_eq!(many, few, "bytes read after 10 000 chunks and after 100");
}

/// A run as the gallery's Live page writes it: four series on a 1 ms grid and one events track in the shared chain,
/// `seals` seals of one second each, a piece cut every 35 chunks so the folder holds many; a reader opened on it
/// through counted files, and warmed.
fn second_seals(root: &Path, seals: usize) -> (W, ChainReader<Counted>, Arc<AtomicU64>) {
    second_seals_in(root, seals, 35)
}

/// [second_seals] with pieces cut every `chunks_per_piece` chunks, 0 for none.
fn second_seals_in(root: &Path, seals: usize, chunks_per_piece: u64) -> (W, ChainReader<Counted>, Arc<AtomicU64>) {
    let mut o = live_options(chunks_per_piece);
    // a summary block every second or so: what a refresh reads then follows the second written, not where each
    // level's batch is in filling a larger block, which differs by up to a kilobyte at any length of the run
    o.summary_block_bytes = 2048;
    let mut w = common::start(root, 33, o);
    w.chain = eventfull_store::SeriesChain::Shared;
    for n in 0..4 {
        w.add_series_track(&ms_series(n), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("series");
    }
    w.add_events_track(&common::track(1, 1, "ev", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("events");
    for s in 0..seals {
        second(&mut w, s);
    }
    let bytes = Arc::new(AtomicU64::new(0));
    let files = PieceFiles::new(vec![common::project_path(root)], eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let r = ChainReader::open_as(Counted { files, bytes: Arc::clone(&bytes) }, ReadMode::Prefix, w.owner()).expect("open");
    warm(&r);
    (w, r, bytes)
}

/// Series track `n` of [second_seals]: `i32` on a 1 ms grid.
pub(crate) fn ms_series(n: u32) -> ww_tape::TrackDefOwned {
    let ms = exact_units::Ratio64::new(1_000_000, 1).expect("positive");
    let scalar = ww_tape::SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32));
    crate::series::series_track(20 + n, 1, &format!("s{n}"), scalar, ms, exact_units::Magnitude::ONE)
}

/// One second of the run of [second_seals], sealed and placed in the pieces: a reader refreshed or opened after it
/// reads all of it, so two readers compared read the same bytes.
pub(crate) fn second(w: &mut W, s: usize) {
    for n in 0..4 {
        w.push_samples(20 + n, &wave_i32(1000, i32::try_from(s).expect("small") * 4 + n.cast_signed()))
            .expect("samples");
    }
    for k in 0..5i64 {
        let t = i64::try_from(s).expect("small") * 1_000_000_000 + k * 100_000_000;
        w.push(1, Tick(t), Tick(t), 0, b"tick").expect("push");
    }
    w.seal_all().expect("seal");
    // the project's mux places the sealed chunks on its own thread
    w.w.project.flush().expect("flush");
}

/// The median over 14 refreshes, each after one more second, of what a refresh allocates (allocations, bytes) and
/// reads (bytes), on a run of `seals` seconds, its pieces cut every `chunks_per_piece` chunks (0: one piece), read by
/// a reader opened at its end.
fn refresh_work(seals: usize, chunks_per_piece: u64) -> (u64, u64, u64) {
    let root = tempfile::tempdir().expect("scratch");
    let (mut w, mut r, read) = second_seals_in(root.path(), seals, chunks_per_piece);
    let mut steps = Vec::new();
    for k in 0..14 {
        second(&mut w, seals + k);
        read.store(0, Ordering::Relaxed);
        let (n0, b0) = crate::alloc::counts();
        let got = r.refresh().expect("refresh");
        let (n1, b1) = crate::alloc::counts();
        assert!(!got.reopened, "{seals} seconds, step {k}");
        assert!(got.tracks.contains(&id(&ms_series(0))), "{got:?}");
        steps.push((n1 - n0, b1 - b0, read.load(Ordering::Relaxed)));
        warm(&r);
    }
    let median = |f: fn(&(u64, u64, u64)) -> u64| {
        let mut v: Vec<u64> = steps.iter().map(f).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    (median(|s| s.0), median(|s| s.1), median(|s| s.2))
}

/// The work of a refresh after one more second doesn't grow with the run: 30 times the seconds and pieces, the same
/// allocations, allocated bytes and bytes read within a quarter, what one second's blocks differ by as their values
/// compress; a pass over the run would cost 30 times. A cut, once per piece, relinks the chain's pieces; it is not the
/// median.
#[test]
fn a_refresh_does_the_same_work_however_long_the_run() {
    let short = refresh_work(100, 35);
    let long = refresh_work(3000, 35);
    assert_work_alike(short, long);
}

/// A reader opened on a long piece still being written refreshes at the work of one opened on a short one: what it
/// keeps of the piece's blocks to undo a refresh that fails is not a copy of them (review M-a).
#[test]
fn a_reader_opened_on_a_long_piece_refreshes_as_one_opened_early() {
    let short = refresh_work(100, 0);
    let long = refresh_work(3000, 0);
    assert_work_alike(short, long);
}

/// Work `long` within a quarter of work `short`: allocations, bytes allocated, bytes read.
fn assert_work_alike(short: (u64, u64, u64), long: (u64, u64, u64)) {
    for (what, a, b) in [
        ("allocations", short.0, long.0),
        ("bytes allocated", short.1, long.1),
        ("bytes read", short.2, long.2),
    ] {
        assert!(b <= a + a / 4, "{what}: {a} after 100 seconds, {b} after 3000");
    }
}

/// A piece cut back below what a reader read reads the chain again whole: the reader no longer lists items the bytes
/// lost (review M3).
#[test]
fn a_piece_cut_back_under_a_reader_reads_the_chain_again() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, mut r, _) = second_seals(root.path(), 5);
    let path = common::project_path(root.path());
    let len = std::fs::metadata(&path).expect("size").len();
    std::fs::OpenOptions::new().write(true).open(&path).expect("open").set_len(len / 2).expect("cut");
    let got = r.refresh().expect("refresh");
    assert!(got.reopened, "{got:?}");
    assert_same(&r, &common::read_run(root.path(), w.id()), "cut back");
}

/// The project file under `from` copied to `to`, `step` bytes more at a time, calling `each` after each step.
fn grow(from: &Path, to: &Path, step: usize, mut each: impl FnMut(usize)) {
    let bytes = std::fs::read(common::project_path(from)).expect("the project file");
    let done = common::project_path(to);
    let (mut at, mut n) = (0, 0);
    while at < bytes.len() {
        at = at.saturating_add(step).min(bytes.len());
        std::fs::write(&done, &bytes[..at]).expect("write");
        each(n);
        n += 1;
    }
}

/// A closed run of events cut every `chunks_per_piece` chunks under `root`; its id.
fn written(root: &Path, seed: u64, chunks_per_piece: u64) -> eventfull_core::RunId {
    let mut o = crate::live::options(8, 0);
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    let mut w = crate::live::writer(root, seed, o);
    for i in 0..200i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), (i % 4) as u32, &[i as u8; 5]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close").id
}
