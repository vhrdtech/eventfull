//! A compact joins the small pieces of a project that began in memory (CORE-208): its copy is cut where a file store cuts,
//! so a compact never makes the file larger, and the bytes told beforehand are never more than those freed.

use std::path::{Path, PathBuf};

use eventfull_core::{Actor, ActorId, CallOwned, EditPathsOwned, PathEditOwned, RunId, UndoKinds};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    CloseAs, Gathered, MemoryBound, ProjectFile, ProjectOptions, RunOptions, SeriesChain, Store, StoreOptions, default_codec,
};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, HOST};
use crate::common_paths::{put, remove, value};
use crate::gather::{always, never};
use crate::prune::{id, volts};

/// The cut size of the memory stores here.
const PIECE_BYTES: u64 = 1 << 20;
/// Samples of a run a compact removes.
const REMOVED_SAMPLES: usize = 1 << 20;

/// `n` samples of white noise from `seed`, which no codec makes small.
fn noise(seed: u32, n: usize) -> Vec<i32> {
    let mut x = seed;
    let next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x.cast_signed()
    };
    std::iter::repeat_with(next).take(n).collect()
}

/// A closed run of `n` samples of noise in the project's own pieces.
fn sound(store: &Store, seed: u32, n: usize) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(u64::from(seed)), RunOptions::deterministic()).expect("begin"));
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("series");
    for part in noise(seed, n).chunks(1 << 16) {
        w.push_samples(volts().number.get(), part).expect("samples");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

fn samples(store: &Store, run: RunId, n: usize) -> Vec<i32> {
    let r = store.read_run(run).expect("read");
    let read = r.chain_of(id(&volts())).samples::<i32>(id(&volts()), Some(0..n as u64)).expect("samples");
    assert_eq!(read.stopped, None);
    read.runs.into_iter().flat_map(|r| r.values).collect()
}

/// A project of a run of `n` samples written in memory in pieces of [PIECE_BYTES], then spilled and closed.
fn spilled(root: &Path, n: usize) -> (PathBuf, RunId) {
    let path = common::project_path(root);
    let mut project = ProjectOptions::deterministic();
    project.cut.bytes = Bytes::new(PIECE_BYTES);
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    let run = sound(&store, 1, n);
    store.spill(&path).expect("spill");
    store.close().expect("close");
    (path, run)
}

/// Bytes of the project file told of a compact of `run`, then those it frees.
fn told_and_freed(store: &Store, run: RunId) -> (u64, u64) {
    let told = store.bytes_of_compact_runs(&[run]).expect("told").project_bytes_min;
    let (before, after) = store.compact_runs(&[run]).expect("compacted").project_bytes;
    (told, before.checked_sub(after).expect("a compact never makes the file larger"))
}

/// Of three runs that come and go in a file that began in memory, each compact frees at least the bytes of the run,
/// however many pieces the rest lies in.
#[test]
fn a_file_that_began_in_memory_loses_the_bytes_of_each_run_removed() {
    for n in [1 << 17, 1 << 21, 1 << 23] {
        let root = tempfile::tempdir().expect("scratch");
        let (path, stays) = spilled(root.path(), n);
        let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
        for seed in [7, 8, 9] {
            let run = sound(&store, seed, REMOVED_SAMPLES);
            store.delete_run(run).expect("hidden");
            let (told, freed) = told_and_freed(&store, run);
            assert!(told > 4 << 20, "{told} bytes told of samples no codec makes small");
            assert!(freed >= told, "{n} samples that stay, seed {seed}: {told} told, {freed} freed");
            // a second one has nothing to do
            let file = std::fs::read(&path).expect("the file");
            assert_eq!(store.compact_runs(&[]).expect("nothing").bytes_freed(), 0);
            assert_eq!(store.compact().expect("nothing").bytes_freed(), 0);
            assert!(std::fs::read(&path).expect("the file") == file, "not a byte written");
        }
        // an opening starts from the newest, and still does
        assert_eq!(common::piece_spans(&path).len(), 2);
        assert_eq!(samples(&store, stays, n), noise(1, n));
        store.close().expect("close");
        let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
        assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    }
}

/// Tracks of each run of [small_run].
const TRACKS: u32 = 40;

/// A closed run of [TRACKS] events tracks, one item in each.
fn small_run(store: &Store, seed: u64) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    for number in 1..=TRACKS {
        w.add_events_track(&common::track(number, 1, &format!("events.{number}"), "a", eventfull_core::EventsDef::INSTANTS))
            .expect("a track");
        w.push(number, Tick(1), Tick(1), 0, &seed.to_le_bytes()).expect("pushed");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

fn items(store: &Store, run: RunId) -> Vec<Vec<u8>> {
    let r = store.read_run(run).expect("read");
    let payloads = |number: u32| {
        let track = id(&common::track(number, 1, &format!("events.{number}"), "a", eventfull_core::EventsDef::INSTANTS));
        r.chain_of(track).items(track, None).expect("items").items.into_iter().map(|i| i.payload)
    };
    (1..=TRACKS).flat_map(payloads).collect()
}

/// A project of `runs` small runs, a cut after each, closed; `project`'s options.
fn cut_often(path: &Path, project: ProjectOptions, runs: u64) -> Vec<RunId> {
    let store = Store::open(path, StoreOptions { project, ..StoreOptions::deterministic() }).expect("a store");
    let made = (0..runs)
        .map(|seed| {
            let run = small_run(&store, seed);
            store.cut().expect("cut");
            run
        })
        .collect();
    store.close().expect("close");
    made
}

fn assert_whole(path: &Path) {
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    assert_eq!((checked.damaged_data, checked.lost_items.len(), checked.unlisted), (0, 0, 0), "{checked:?}");
}

/// Many pieces and many definitions: no compact makes the file larger, whichever runs go, and the piece that stays cut
/// carries no more definitions than before.
#[test]
fn a_compact_of_many_pieces_with_many_definitions_never_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let runs = cut_often(&path, never(), 30);
    assert_eq!(common::piece_spans(&path).len(), 31);
    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store");
    for gone in [29, 0, 12] {
        store.delete_run(runs[gone]).expect("hidden");
        let (told, freed) = told_and_freed(&store, runs[gone]);
        assert!(told <= freed, "{told} told, {freed} freed");
        // more than one checkpoint would list
        assert!(common::piece_spans(&path).len() <= 4, "{}", common::piece_spans(&path).len());
    }
    store.close().expect("close");
    assert_whole(&path);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
    for (seed, run) in runs.iter().enumerate().filter(|(n, _)| ![29, 0, 12].contains(n)) {
        assert_eq!(items(&store, *run), vec![seed.to_le_bytes().to_vec(); TRACKS as usize]);
    }
}

/// A project that cuts its file by size keeps cuts of that size.
#[test]
fn a_compact_keeps_the_cuts_of_the_projects_own_size() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let runs = cut_often(&path, never(), 30);
    let whole = std::fs::metadata(&path).expect("a file").len();
    let mut project = never();
    project.cut.bytes = Bytes::new(whole / 6);
    let store = Store::open(&path, StoreOptions { project, ..StoreOptions::deterministic() }).expect("a store");
    store.delete_run(runs[3]).expect("hidden");
    let (told, freed) = told_and_freed(&store, runs[3]);
    assert!(told <= freed, "{told} told, {freed} freed");
    let pieces = common::piece_spans(&path);
    assert!((3..=8).contains(&pieces.len()), "{pieces:?}");
    store.close().expect("close");
    assert_whole(&path);
}

/// A project opened again no longer carries the tracks of the runs before: no piece of its copy carries them either.
#[test]
fn a_cut_that_stays_carries_what_the_old_piece_held() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let runs: Vec<RunId> = (0..12)
        .map(|seed| {
            let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store");
            store.cut().expect("cut");
            let run = small_run(&store, seed);
            store.close().expect("close");
            run
        })
        .collect();
    let held = |piece: Vec<u8>| definitions_in(piece).len();
    let most = common::pieces_of(&path).into_iter().map(held).max().expect("pieces");
    let mut project = never();
    // each old piece is full: by its chunks, as a cut by bytes waits for as much new data as the piece carries
    project.cut.chunks = exact_units::Count::new(1);
    let store = Store::open(&path, StoreOptions { project, ..StoreOptions::deterministic() }).expect("a store");
    store.delete_run(runs[3]).expect("hidden");
    let (told, freed) = told_and_freed(&store, runs[3]);
    assert!(told <= freed, "{told} told, {freed} freed");
    let now: Vec<usize> = common::pieces_of(&path).into_iter().map(held).collect();
    assert!(now.len() > 10 && now.iter().all(|n| *n <= most), "{now:?}, at most {most} before");
    store.close().expect("close");
    assert_whole(&path);
}

/// Values put, changed and removed in pieces that a compact joins read as they were, and every step is undone after it.
#[test]
fn values_changed_across_joined_cuts_stay_and_are_undone() {
    const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut project = never();
    project.actor = PERSON;
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::open(&path, options.clone()).expect("a store");
    let gone = small_run(&store, 1);
    let edits: [Vec<PathEditOwned>; 6] = [
        vec![put("data/a", value(1)), put("data/b", value(1)), put("data/c", value(1))],
        vec![put("data/a", value(2))],
        vec![remove("data/b")],
        vec![put("data/b", value(3)), remove("data/c")],
        vec![remove("data/b")],
        vec![put("data/a", value(4))],
    ];
    let values = |store: &Store| ["data/a", "data/b", "data/c"].map(|path| store.path_value(path));
    let mut states = vec![values(&store)];
    for edits in edits {
        store.project().call(CallOwned::EditPaths(EditPathsOwned { edits })).expect("an edit");
        states.push(values(&store));
        store.cut().expect("cut");
    }
    store.delete_run(gone).expect("hidden");
    store.compact_runs(&[gone]).expect("compacted");
    assert_eq!(Some(&values(&store)), states.last());
    store.close().expect("close");
    assert_whole(&path);

    let store = Store::open(&path, options).expect("opened again");
    assert_eq!(Some(&values(&store)), states.last());
    for (n, before) in states.iter().enumerate().rev().skip(1) {
        store.undo_by(PERSON, UndoKinds::default()).expect("undone");
        assert_eq!(&values(&store), before, "back to {n}");
    }
}

/// A gathered file stays gathered: an opening starts from its newest piece, and a close has nothing to gather.
#[test]
fn a_compact_keeps_the_piece_an_opening_starts_from() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let runs = cut_often(&path, never(), 12);
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store");
    store.delete_run(runs[3]).expect("hidden");
    let (told, freed) = told_and_freed(&store, runs[3]);
    assert!(told <= freed, "{told} told, {freed} freed");
    store.close().expect("close");
    assert_eq!(common::piece_spans(&path).len(), 2, "the older pieces are one");
    assert_whole(&path);
    // the same store, and one opened anew, gather again as after any entry
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_whole(&path);
}

/// A run of `n` items on one track, a chunk each.
fn dense(store: &Store, seed: u64, n: i64) -> RunId {
    let mut o = RunOptions::deterministic();
    (o.chunk_items, o.window) = (1, 1);
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&crate::prune::notes()).expect("a track");
    for i in 0..n {
        w.push(2, Tick(i), Tick(i), 0, &[1; 8]).expect("pushed");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// A long piece lists each block in a checkpoint too, which small pieces have none of. Many small blocks and few definitions,
/// where that weighs the most: the pieces are joined short of it, so no compact makes the file larger.
#[test]
fn a_compact_of_many_small_blocks_never_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut project = ProjectOptions::deterministic();
    project.cut.bytes = Bytes::new(PIECE_BYTES);
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    dense(&store, 1, 60_000);
    store.spill(&path).expect("spill");
    store.close().expect("close");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
    for seed in 7..11 {
        let run = dense(&store, seed, 100);
        store.delete_run(run).expect("hidden");
        let (told, freed) = told_and_freed(&store, run);
        assert!(told <= freed, "{told} told, {freed} freed");
        assert!(common::piece_spans(&path).len() <= 12, "joined two by two");
    }
}

/// How often each definition of the file at `path` is in it.
fn definition_records(path: &Path) -> std::collections::BTreeMap<Vec<u8>, usize> {
    definitions_in(std::fs::read(path).expect("file"))
}

/// How often each definition is in the blocks `bytes`.
fn definitions_in(bytes: Vec<u8>) -> std::collections::BTreeMap<Vec<u8>, usize> {
    let mut blocks = ww_tape::FileBlocks::new(std::io::Cursor::new(bytes));
    let (mut records, mut buf) = (std::collections::BTreeMap::new(), Vec::new());
    while let Some(block) = blocks.next_block() {
        let block = block.expect("block");
        if !block.is_repeat() {
            continue;
        }
        for record in block.decode(&mut buf).expect("body").records() {
            let record = record.expect("record");
            if record.track == ww_tape::RecordTrack::Definitions {
                *records.entry(record.item.to_vec()).or_default() += 1;
            }
        }
    }
    records
}

/// A file written as one keeps copies of its definitions against damage around one place. A compact makes none of its own and
/// loses none.
#[test]
fn a_compact_keeps_the_copies_of_definitions() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
    dense(&store, 1, 20_000);
    let run = dense(&store, 7, 100);
    store.delete_run(run).expect("hidden");
    store.project().flush().expect("flush");
    let before = definition_records(&path);
    let most = before.values().copied().max().expect("definitions");
    assert_eq!(most, 3, "a record and the two copies a writer makes");
    store.compact_runs(&[run]).expect("compacted");
    let after = definition_records(&path);
    assert_eq!(after.values().copied().max(), Some(most));
    let stay: Vec<_> = before.iter().filter_map(|(item, b)| Some((*b, *after.get(item)?))).collect();
    assert!(stay.iter().filter(|(b, _)| *b == most).count() > 4, "{stay:?}");
    // the run removed lay between the record and the one copy of a definition written last: no use beside each other
    let lost: Vec<_> = stay.iter().filter(|(b, a)| a != b).collect();
    assert!(matches!(lost[..], [] | [(2, 1)]), "{stay:?}");
}
