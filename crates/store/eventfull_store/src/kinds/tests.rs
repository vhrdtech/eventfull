//! A bank of digital signals through every place that lists, copies, counts, drops or checks the chunks of a track: none
//! leaves its chunks out. Each test compares all the chunks and their changes, quiet chunks too: those hold no change, so
//! they have the first item of the chunk after them.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ProducerOwned, RunId, RunRecordOwned, TrackId};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use shrink_wrap::prelude::UNib32;
use ww_tape::bank::{LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::{BankShape, LevelsChunk, LevelsChunkBuilder, Planes, StretchBuf};
use ww_tape::{CloseReason, ColumnSpec, EventsDef, ItemNum, Magnitude, TrackDefOwned, TrackKindOwned};

use crate::chain::Chain;
use crate::check::Verdict;
use crate::describe::Scope;
use crate::project::run::{Sends, TrackOut};
use crate::write::Parked;
use crate::{
    Aborted, ChainReader, CloseAs, Follow, GatherOptions, MemoryBound, ProjectOptions, ReadMode, RunOptions, RunReader, Store, StoreError,
    StoreOptions, StoreWriter, TrackState,
};

const BANK: u32 = 7;
const NOTES: u32 = 2;
/// Ticks of a chunk.
const TICKS: i64 = 1_000;
/// Changes of a chunk that is not quiet: 10 of signal 0, 3 of signal 1.
const CHANGES: u64 = 13;

/// A chunk as a read gives it.
#[derive(Debug, PartialEq, Eq, Clone)]
struct Got {
    first_item: u64,
    count: u64,
    start: i64,
    last: i64,
    end: i64,
    /// Signal, tick and value of each change
    changes: Vec<(u32, i64, u64)>,
}

fn record(seed: u8) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: format!("bank {seed}"),
            version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 10, 1)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn def(number: u32, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xba, &[ww_tape::Segment::Index(number)]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: Vec::new(),
        items: ww_tape::ItemsOwned::RawBytes,
        label: format!("track {number}"),
        repeat: ww_tape::TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A bank of a wire and of a byte.
fn bank() -> TrackDefOwned {
    let signal = |width| SignalDefOwned {
        width: UNib32(width),
        levels: SignalLevels::Two,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let levels = LevelsDefOwned {
        signals: vec![signal(1), signal(8)],
        scopes: Vec::new(),
        names: Vec::new(),
        value_names: Vec::new(),
        early: 0,
    };
    def(BANK, TrackKindOwned::Levels(levels))
}

fn bank_id() -> TrackId {
    crate::describe::track_def_id(&bank())
}

fn shape() -> Arc<BankShape> {
    let signal = |width| ww_tape::levels::Signal {
        width: ww_tape::levels::SignalWidth::new(width).expect("a width"),
        alphabet: ww_tape::levels::Alphabet::Two,
    };
    Arc::new(BankShape::new([signal(1), signal(8)]).expect("a bank"))
}

/// Whether no signal changes in chunk `k`: two of three, so that two quiet ones follow each other.
fn is_quiet(k: i64) -> bool {
    k % 3 != 0
}

/// The changes of chunk `k`.
fn changes(k: i64) -> Vec<(u32, i64, u64)> {
    if is_quiet(k) {
        return Vec::new();
    }
    let start = k * TICKS;
    let wire = (0..10).map(|i| (0, start + 10 + i * 7, u64::from(i % 2 == 0)));
    let byte = (1..4).map(|i| (1, start + 20 * i, (k + i).cast_unsigned() % 251 + 1));
    wire.chain(byte).collect()
}

/// What a read of a bank of `chunks` chunks gives.
fn want(chunks: i64) -> Vec<Got> {
    let mut first_item = 0;
    let mut all = Vec::new();
    for k in 0..chunks {
        let changes = changes(k);
        let count = changes.len() as u64;
        let last = changes.iter().map(|c| c.1).max().unwrap_or(k * TICKS);
        all.push(Got {
            first_item,
            count,
            start: k * TICKS,
            last,
            end: (k + 1) * TICKS,
            changes,
        });
        first_item += count;
    }
    all
}

enum Out {
    Shared(Box<TrackOut>),
    Own(Box<Chain>),
}

/// The chunks of a bank as a writer makes them.
struct Bank {
    out: Out,
    chunks: LevelsChunkBuilder,
    next: i64,
    items: u64,
}

impl Bank {
    fn write(&mut self, chunks: i64) {
        for k in self.next..self.next + chunks {
            for (signal, tick, value) in changes(k) {
                self.chunks.push(signal, &[tick], Planes::of_value(&[value])).expect("in order");
            }
            let made = self.chunks.finish((k + 1) * TICKS).expect("its end is past its changes");
            let number = match &self.out {
                Out::Shared(out) => out.number(),
                Out::Own(_) => ww_tape::TrackNum::new(BANK),
            };
            let head = made.head(ww_tape::TrackId::new(bank_id().0), number, ItemNum::new(self.items));
            self.items += u64::from(made.changes);
            let columns = made.columns();
            match &mut self.out {
                Out::Shared(out) => {
                    let columns: Vec<(ColumnSpec, Vec<u8>)> = columns.map(|(spec, bytes)| (spec, bytes.to_vec())).into();
                    out.send(&head, columns, None).expect("placed");
                }
                Out::Own(chain) => {
                    chain.out().expect("a file").write_chunk(&head, &columns).expect("written");
                }
            }
        }
        self.next += chunks;
    }
}

/// A run of `store`, its clock added.
fn begin(store: &Store, seed: u8) -> StoreWriter {
    let mut w = store.begin_run(&record(seed), RunOptions::deterministic()).expect("begin");
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
    w.add_clock(&clock.expect("a clock")).expect("added");
    w
}

/// Add the bank to run `w`, its chunks in the project file or, `own`, in a stream file.
fn add_bank(w: &StoreWriter, own: bool) -> Bank {
    let shared = w.writer.shared();
    let def = bank();
    let out = if own {
        assert!(shared.reserve_stream().expect("room for a stream file"), "a project of a file");
        Out::Own(Box::new(shared.add_stream_track(&def, None).expect("added").0))
    } else {
        let mut core = shared.core();
        let id = shared.add_track(&mut core, &def, Scope::Shared, None).expect("added");
        Out::Shared(Box::new(core.add_to_project(&def, id, Sends::Series { summaries: false }).expect("in the file")))
    };
    // no handle of the run's own holds it
    shared.park(BANK, Parked::Dead);
    Bank {
        out,
        chunks: LevelsChunkBuilder::new(shape(), 0, 1 << 10),
        next: 0,
        items: 0,
    }
}

/// A closed run of `chunks` chunks of a bank.
fn write(store: &Store, seed: u8, chunks: i64, own: bool) -> RunId {
    let mut w = begin(store, seed);
    let mut bank = add_bank(&w, own);
    bank.write(chunks);
    if let Out::Own(chain) = bank.out {
        chain.close(CloseReason::Closed).expect("closed");
    }
    w.close(CloseAs::Closed).expect("closed").id
}

fn options() -> StoreOptions {
    StoreOptions::new(ProjectOptions::deterministic())
}

fn open(path: &Path) -> Store {
    Store::open(path, options()).expect("a store")
}

fn got<P: crate::PieceSources + Sync>(chain: &ChainReader<P>) -> Vec<Got> {
    let shape = shape();
    let mut buf = StretchBuf::default();
    let chunks = chain.chunks(bank_id()).expect("listed");
    let one = |c: &crate::read::ChunkRef| {
        let parsed = chain.chunk_apart(bank_id(), c).expect("it reads");
        let chunk = LevelsChunk::read(parsed.chunk().expect("a chunk"), &shape).expect("a chunk of the bank");
        assert!(chunk.is_whole());
        let mut changes = Vec::new();
        for e in chunk.directory().entries() {
            chunk.changes(e, &mut buf).expect("they unpack");
            changes.extend(buf.ticks().iter().zip(buf.levels().value).map(|(t, v)| (e.signal, *t, *v)));
        }
        Got {
            first_item: c.first_item,
            count: c.count,
            start: c.first_tick,
            last: c.last_tick,
            end: c.latest_end,
            changes,
        }
    };
    chunks.iter().map(one).collect()
}

fn read(store: &Store, run: RunId) -> Vec<Got> {
    let r = store.read_run(run).expect("the run");
    got(r.chain_of(bank_id()))
}

fn file(root: &tempfile::TempDir) -> std::path::PathBuf {
    root.path().join("p.wwt")
}

fn scratch() -> tempfile::TempDir {
    tempfile::tempdir().expect("scratch")
}

#[test]
fn each_kind_says_whether_it_is_a_chunk_as_ww_tape_does() {
    for v in 0..=u8::MAX {
        let kind = ww_tape::BlockKind::from_u8(v);
        assert_eq!(super::is_chunk(kind), kind.is_chunk(), "{kind:?}");
    }
}

#[test]
fn a_closed_run_reads_after_an_open_in_every_mode() {
    let root = scratch();
    let store = open(&file(&root));
    let run = write(&store, 1, 20, false);
    assert_eq!(read(&store, run), want(20), "by the store that wrote it");
    store.close().expect("closed");
    let store = open(&file(&root));
    assert_eq!(read(&store, run), want(20), "opened again");
    drop(store);
    for mode in [ReadMode::Prefix, ReadMode::Salvage] {
        let r = RunReader::open(&file(&root), run, mode).expect("open");
        assert_eq!(got(r.chain_of(bank_id())), want(20), "{mode:?}");
    }
}

#[test]
fn a_run_says_where_its_bank_ends() {
    let root = scratch();
    let store = open(&file(&root));
    let run = write(&store, 1, 20, false);
    let r = store.read_run(run).expect("the run");
    let ends = r.sealed_ends().expect("ends");
    let end = ends.get(&bank_id()).expect("the bank's");
    assert_eq!((end.items, end.latest_end), (7 * CHANGES, Some(20 * TICKS)));
    assert_eq!(r.ends().expect("ends").into_values().collect::<Vec<_>>(), [Tick(20 * TICKS)]);
}

#[test]
fn a_timeline_shows_a_bank_present_over_its_chunks() {
    let root = scratch();
    let store = open(&file(&root));
    let run = write(&store, 1, 20, false);
    store.put(run, &[bank_id()], None, Aborted::Refuse).expect("put");
    let track = store.timeline().expect("a timeline").track(bank_id()).expect("the bank");
    let [layer] = track.layers.as_slice() else {
        panic!("one layer: {:?}", track.layers)
    };
    assert_eq!(layer.state, TrackState::Present);
    let extent = store
        .timeline()
        .expect("a timeline")
        .run_extent(run, bank_id())
        .expect("its extent")
        .expect("chunks");
    assert_eq!((extent.span.start(), extent.span.end()), (Tick(0), Tick(20 * TICKS)));
}

/// A copy of the file as it is while the run is written is what a kill leaves.
#[test]
fn a_killed_run_keeps_the_chunks_placed() {
    let (root, killed) = (scratch(), scratch());
    let store = open(&file(&root));
    let w = begin(&store, 1);
    let mut bank = add_bank(&w, false);
    for part in 1..=4 {
        bank.write(5);
        store.project().flush().expect("flushed");
        if part == 2 {
            store.cut().expect("a cut");
        }
        let copy = killed.path().join(format!("{part}.wwt"));
        std::fs::copy(file(&root), &copy).expect("copied");
        let store = open(&copy);
        assert_eq!(read(&store, w.id()), want(part * 5), "recovered");
        store.compact().expect("compacted");
        assert_eq!(read(&store, w.id()), want(part * 5), "compacted");
        store.close().expect("closed");
        assert_eq!(read(&open(&copy), w.id()), want(part * 5), "opened again");
    }
}

#[test]
fn a_second_reader_follows_a_bank_being_written() {
    let root = scratch();
    let store = open(&file(&root));
    let w = begin(&store, 1);
    let mut bank = add_bank(&w, false);
    store.project().flush().expect("flushed");
    let reader = Store::open_read(&file(&root), options(), Follow::OnRefresh).expect("opened to read");
    let mut held = reader.read_run(w.id()).expect("the run");
    for part in 1..=4 {
        // one chunk a time: a quiet one is the last seen, and the next has its first item
        for k in 0..5 {
            bank.write(1);
            store.project().flush().expect("flushed");
            reader.refresh().expect("refreshed");
            reader.refresh_held(&mut held);
            let chunks = (part - 1) * 5 + k + 1;
            assert_eq!(got(held.chain_of(bank_id())), want(chunks), "read on");
            assert_eq!(read(&reader, w.id()), want(chunks), "read anew");
        }
        store.cut().expect("a cut");
    }
}

#[test]
fn a_gather_at_a_close_keeps_a_bank() {
    let root = scratch();
    let gather = GatherOptions {
        bytes_min: exact_units::Bytes::new(0),
        times_min: 0,
        ..Default::default()
    };
    let gathers = StoreOptions::new(ProjectOptions { gather, ..ProjectOptions::deterministic() });
    let mut runs = Vec::new();
    for seed in 1..4 {
        let store = Store::open(&file(&root), gathers.clone()).expect("a store");
        runs.push(write(&store, seed, 20, false));
        store.close().expect("closed");
    }
    let store = open(&file(&root));
    for run in runs {
        assert_eq!(read(&store, run), want(20));
    }
}

#[test]
fn a_compact_keeps_a_bank_and_frees_that_of_a_removed_run() {
    let root = scratch();
    let store = open(&file(&root));
    let (gone, kept) = (write(&store, 1, 300, false), write(&store, 2, 20, false));
    store.delete_run(gone).expect("removed");
    let told = store.bytes_of_compact_runs(&[gone]).expect("told");
    let done = store.compact().expect("compacted");
    assert!(done.bytes_freed() > 300 * 100, "its 300 chunks: {done:?}");
    assert!(told.bytes_freed_min() * 3 > done.bytes_freed() * 2, "told beforehand: {told:?}");
    assert_eq!(read(&store, kept), want(20));
    store.close().expect("closed");
    let store = open(&file(&root));
    assert_eq!(read(&store, kept), want(20), "opened again");
    let r = store.read_run(gone).expect("a removed run");
    assert!(r.chain_of(bank_id()).chunks(bank_id()).expect("listed").is_empty(), "its chunks are gone");
}

#[test]
fn a_spill_moves_a_bank_and_writes_on() {
    let root = scratch();
    let store = Store::memory(options(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("in memory");
    let mut w = begin(&store, 1);
    let mut bank = add_bank(&w, false);
    bank.write(10);
    store.cut().expect("a cut");
    bank.write(5);
    assert_eq!(read(&store, w.id()), want(15), "in memory");
    store.spill(&file(&root)).expect("spilled");
    assert_eq!(read(&store, w.id()), want(15), "spilled");
    bank.write(5);
    let run = w.close(CloseAs::Closed).expect("closed").id;
    assert_eq!(read(&store, run), want(20), "written on");
    store.close().expect("closed");
    assert_eq!(read(&open(&file(&root)), run), want(20), "opened");
}

#[test]
fn a_memory_project_that_drops_says_what_of_a_bank_it_dropped() {
    let store = Store::memory(options(), MemoryBound::dropping(crate::MEMORY_BYTES_MIN)).expect("in memory");
    let w = begin(&store, 1);
    let mut bank = add_bank(&w, false);
    let dropped = || store.memory_held().expect("in memory").expect("held").dropped_bytes;
    while dropped() == 0 {
        assert!(bank.next < 1_000_000, "the bound is reached");
        bank.write(1_000);
    }
    let all = want(bank.next);
    let left = read(&store, w.id());
    assert_eq!(left.as_slice(), all.get(all.len() - left.len()..).expect("no more than written"), "the newest");
    let from = left.first().expect("the newest are left").start;
    let evicted = store.evicted(w.id(), bank_id());
    let spans: Vec<_> = evicted.iter().map(|e| (e.span.start(), e.span.end())).collect();
    assert_eq!(spans, [(Tick(0), Tick(from))], "up to the first chunk left");
}

#[test]
fn a_copy_of_a_referenced_project_holds_its_bank() {
    let root = scratch();
    let named = || StoreOptions::new(ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() });
    let source = root.path().join("source.wwt");
    let s = Store::open(&source, named()).expect("a store");
    let (id, run) = (s.project().id(), write(&s, 1, 20, false));
    s.put(run, &[bank_id()], None, Aborted::Refuse).expect("put");
    s.close().expect("closed");
    let store = Store::open(&file(&root), named()).expect("a store");
    store.refer(id, "source.wwt", false).expect("referred");
    store.put_from(id, run, &[bank_id()], None, Aborted::Refuse).expect("put");
    store.self_contain().expect("copied");
    store.close().expect("closed");
    std::fs::remove_file(&source).expect("the source is gone");
    let store = Store::open(&file(&root), named()).expect("opened by its copy");
    assert_eq!(read(&store, run), want(20));
}

#[test]
fn a_straighten_leaves_a_bank_in_its_run() {
    let root = scratch();
    let store = open(&file(&root));
    let mut w = begin(&store, 1);
    let mut bank = add_bank(&w, false);
    bank.write(20);
    let mut notes = w.add_events_track(&def(NOTES, TrackKindOwned::Events(EventsDef::INSTANTS))).expect("notes");
    let id = notes.id();
    for t in [100, 5_000, 9_000_000, 7] {
        notes.push(Tick(t), Tick(t), 0, b"note").expect("taken");
        notes.seal().expect("sealed");
    }
    drop(notes);
    let run = w.close(CloseAs::Closed).expect("closed").id;
    let done = store.straighten(run).expect("straightened").expect("an item was late");
    assert_eq!((done.events, done.series_left), (vec![id], vec![bank_id()]));
    assert_eq!(read(&store, run), want(20));
}

#[test]
fn a_pruned_bank_keeps_its_chunks_without_their_changes() {
    let root = scratch();
    let store = open(&file(&root));
    let run = write(&store, 1, 20, true);
    assert_eq!(read(&store, run), want(20), "its stream file");
    let bytes = |store: &Store| {
        let r = store.read_run(run).expect("the run");
        let chain = r.chain_of(bank_id());
        let chunks = chain.chunks(bank_id()).expect("listed").to_vec();
        let reads = chunks.iter().filter(|c| chain.chunk_apart(bank_id(), c).is_ok()).count();
        let heads: Vec<_> = chunks.iter().map(|c| (c.first_item, c.count, c.first_tick, c.latest_end)).collect();
        (heads, reads)
    };
    let (heads, reads) = bytes(&store);
    assert_eq!((heads.len(), reads), (20, 20));
    store.prune_track(run, bank_id()).expect("pruned");
    assert_eq!(bytes(&store), (heads.clone(), 0), "its chunks listed, none read");
    store.close().expect("closed");
    assert_eq!(bytes(&open(&file(&root))), (heads, 0), "opened again");
}

#[test]
fn a_check_finds_a_project_with_a_bank_whole() {
    let root = scratch();
    let store = open(&file(&root));
    write(&store, 1, 20, false);
    store.close().expect("closed");
    let check = crate::check::check(&file(&root), &options()).expect("checked");
    assert_eq!((check.verdict(), check.damaged_data), (Verdict::Whole, 0));
}

/// A quiet chunk has the first item of the chunk after it: its damage is not the other's.
#[test]
fn a_damaged_quiet_chunk_costs_no_other() {
    let root = scratch();
    let store = open(&file(&root));
    let run = write(&store, 1, 20, false);
    let r = store.read_run(run).expect("the run");
    let chain = r.chain_of(bank_id());
    let bad = *chain.chunks(bank_id()).expect("listed").get(2).expect("a quiet chunk");
    drop(r);
    store.close().expect("closed");
    let mut bytes = std::fs::read(file(&root)).expect("the file");
    let at = usize::try_from(bad.offset + u64::from(bad.len)).expect("small") - 6;
    *bytes.get_mut(at).expect("in the file") ^= 1;
    std::fs::write(file(&root), &bytes).expect("written");
    let store = open(&file(&root));
    let r = store.read_run(run).expect("the run");
    let chain = r.chain_of(bank_id());
    let chunks = chain.chunks(bank_id()).expect("listed");
    assert_eq!(chunks.len(), 20);
    for _ in 0..2 {
        let failed = chunks.iter().enumerate().filter(|(_, c)| {
            let read = chain.chunk_apart(bank_id(), c);
            matches!(read, Err(StoreError::Damaged(_)))
        });
        assert_eq!(failed.map(|(i, _)| i).collect::<Vec<_>>(), [2]);
    }
}
