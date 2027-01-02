//! Where a memory store's file is cut once it spilled (CORE-198): as a file store cuts, from the spill on, over a compact and a
//! later spill. Until the spill the store cuts at its own small size, whatever its file will.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::check::{Verdict, check};
use eventfull_store::{CloseAs, EventItem, MemoryBound, ProjectOptions, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common::{self, HOST, piece_spans, project_path};
use crate::common_paths::open;
use crate::compact::{lay_out, notes};
use crate::recover::boundaries;

/// The cut size in memory: a run of [bulk] fills two pieces and more.
const SMALL: u64 = 128 << 10;
/// The cut size of a file here: three runs of [bulk] fill one piece and more.
const LARGE: u64 = 768 << 10;
/// What a piece holds past its cut size at most: the definitions it starts with, the bundle of the core's types and its copy
/// nearly all of them, the chunk that fills it, its end.
const OVER: u64 = 2 * eventfull_core::SNAPSHOT_BUNDLE.len() as u64 + (64 << 10);

/// Options cut at `memory` bytes in memory, where given, and at `file` in a file, 0 for never.
fn options(memory: Option<u64>, file: u64) -> StoreOptions {
    let mut project = ProjectOptions::deterministic();
    project.memory_cut_bytes = memory.map(Bytes::new);
    project.cut.bytes = Bytes::new(file);
    StoreOptions { project, ..StoreOptions::deterministic() }
}

/// A closed run of 4,000 notes of 64 bytes that don't compress, in chunks of 128.
fn bulk(store: &Store, seed: u64) -> RunId {
    let options = RunOptions { chunk_items: 128, ..RunOptions::deterministic() };
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&crate::prune::notes()).expect("notes");
    let mut x = seed;
    for i in 0..4_000 {
        let payload: [u8; 64] = std::array::from_fn(|_| {
            // a linear congruential step, its high byte taken
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            x.to_be_bytes()[0]
        });
        w.push(2, Tick(i * 1_000), Tick(i * 1_000), 0, &payload).expect("push");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// A memory store kept whole, cut at [SMALL] until it spills and at `file` then.
fn store(file: u64) -> Store {
    Store::memory(options(Some(SMALL), file), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory")
}

/// The sizes of the pieces in the file at `path` which `store` writes, all it was given placed there.
fn sizes(store: &Store, path: &Path) -> Vec<u64> {
    store.project().flush().expect("flush");
    piece_spans(path).into_iter().map(|p| p.len() as u64).collect()
}

/// Write runs of [bulk] by `seeds`: each with what it reads as.
fn write(store: &Store, seeds: std::ops::Range<u64>) -> Vec<(RunId, Vec<EventItem>)> {
    let written = seeds.map(|seed| bulk(store, seed)).collect::<Vec<_>>();
    written.into_iter().map(|run| (run, notes(store, run))).collect()
}

fn assert_reads(store: &Store, runs: &[(RunId, Vec<EventItem>)]) {
    for (run, whole) in runs {
        assert_eq!(whole.len(), 4_000);
        assert_eq!(&notes(store, *run), whole);
    }
}

fn assert_whole(path: &Path) {
    let found = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(found.verdict(), Verdict::Whole, "{found:?}");
}

/// Each piece but the last of `sizes` is cut at [LARGE].
fn assert_large(sizes: &[u64]) {
    let (_, cut) = sizes.split_last().expect("a piece");
    assert!(!cut.is_empty(), "a piece was filled");
    assert!(cut.iter().all(|s| (LARGE..LARGE + OVER).contains(s)), "{sizes:?}");
}

/// Small pieces in memory; once spilled one piece takes all that follows, as that of a project file never cut by size.
#[test]
fn a_spilled_store_goes_on_in_one_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = store(0);
    let mut runs = write(&store, 1..4);
    store.spill(&path).expect("spill");
    let at_spill = sizes(&store, &path);
    let (_, small) = at_spill.split_last().expect("a piece");
    assert!(small.len() >= 6, "small pieces from memory: {at_spill:?}");
    assert!(small.iter().all(|s| *s < SMALL + OVER), "{at_spill:?}");

    runs.extend(write(&store, 4..10));
    let after = sizes(&store, &path);
    assert_eq!(after.len(), at_spill.len(), "{after:?}");
    assert_eq!(after[..small.len()], *small, "the pieces of before stay as they are");
    assert!(after[small.len()] > 6 * 256_000, "six runs in the last: {after:?}");
    assert_reads(&store, &runs);
    store.close().expect("close");
    assert_whole(&path);
    assert_reads(&open(&path), &runs);
}

/// A size the project's own options give is that of the pieces after the spill, as a file store cuts.
#[test]
fn a_spilled_store_cuts_at_the_size_of_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, of_file) = (project_path(root.path()), root.path().join("file.wwt"));
    let store = store(LARGE);
    write(&store, 1..2);
    store.spill(&path).expect("spill");
    let before = sizes(&store, &path).len() - 1;
    let runs = write(&store, 2..11);
    let after = sizes(&store, &path).split_off(before);
    assert_large(&after);
    let file = Store::open(&of_file, options(Some(SMALL), LARGE)).expect("a file store");
    write(&file, 2..11);
    let twin = sizes(&file, &of_file);
    assert_large(&twin);
    assert_eq!(after.len(), twin.len(), "as many pieces as a file store makes: {after:?}, {twin:?}");
    assert_reads(&store, &runs);
}

/// With no size of its own a store in memory takes its file's, and keeps it over the spill.
#[test]
fn a_store_with_one_size_keeps_it_over_the_spill() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::memory(options(None, SMALL), MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
    write(&store, 1..3);
    store.spill(&path).expect("spill");
    let before = sizes(&store, &path).len();
    write(&store, 3..7);
    let after = sizes(&store, &path);
    assert!(after.len() >= before + 6, "{before} pieces, then {after:?}");
    // in the file a piece holds as much new data as it carries at least, and what it carries is near OVER here
    assert!(after.iter().all(|s| *s < SMALL.max(OVER) + OVER), "{after:?}");
}

/// A compact's copy is written on in pieces of the file's size, and so is the file of a later spill.
#[test]
fn the_size_of_the_file_stays_over_a_compact_and_a_later_spill() {
    for file in [0, LARGE] {
        let root = tempfile::tempdir().expect("scratch");
        let (first, second) = (root.path().join("first.wwt"), root.path().join("second.wwt"));
        let store = store(file);
        let mut runs = write(&store, 1..4);
        store.spill(&first).expect("spill");
        let (gone, _) = runs.remove(0);
        store.compact_runs(&[gone]).expect("compacted");
        let mut before = sizes(&store, &first).len();
        let mut grown = |path: &Path, seeds| {
            runs.extend(write(&store, seeds));
            let now = sizes(&store, path);
            if file == 0 {
                assert_eq!(now.len(), before, "{now:?}");
            } else {
                // the piece the copy ended in is filled on
                assert_large(&now[before - 1..]);
            }
            before = now.len();
        };
        grown(&first, 4..10);
        store.spill(&second).expect("a move");
        grown(&second, 10..16);
        assert_reads(&store, &runs);
        store.close().expect("close");
        assert_whole(&second);
        assert_reads(&open(&second), &runs);
    }
}

/// The writer that goes on after a compact found the disk full cuts at the file's size, as the one before it.
#[cfg(unix)]
#[test]
fn the_size_of_the_file_stays_over_a_compact_without_room() {
    for file in [0, LARGE] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = store(file);
        let mut runs = write(&store, 1..4);
        store.spill(&path).expect("spill");
        let before = sizes(&store, &path);
        let full = eventfull_testfork::FileSizeMax::set(before.iter().sum());
        store.compact_runs(&[runs[0].0]).expect_err("no room");
        drop(full);
        runs.extend(write(&store, 4..10));
        let after = sizes(&store, &path);
        if file == 0 {
            assert_eq!(after.len(), before.len(), "{after:?}");
        } else {
            assert_large(&after[before.len() - 1..]);
        }
        assert_reads(&store, &runs);
        store.close().expect("close");
        assert_whole(&path);
        assert_reads(&open(&path), &runs);
    }
}

/// A store that drops its oldest pieces cuts by its bound until it spills, and as a file from then on.
#[test]
fn a_store_that_dropped_goes_on_in_one_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 20)).expect("memory");
    write(&store, 1..2);
    bulk(&store, 2);
    for seed in 3..8 {
        bulk(&store, seed);
    }
    assert!(store.memory_held().expect("in memory").expect("held").dropped_pieces > 0);
    store.spill(&path).expect("spill");
    let at_spill = sizes(&store, &path).len();
    assert!(at_spill > 4, "{at_spill} pieces");
    let runs = write(&store, 8..14);
    assert_eq!(sizes(&store, &path).len(), at_spill);
    assert_reads(&store, &runs);
    store.close().expect("close");
    assert_reads(&open(&path), &runs);
}

/// A store never spilled is cut at its small size whatever its file's, byte for byte as one whose file has that size, and after a
/// spill that failed too.
#[test]
fn a_store_never_spilled_is_cut_as_before() {
    let root = tempfile::tempdir().expect("scratch");
    let there = root.path().join("there.wwt");
    std::fs::write(&there, b"another's").expect("a file there");
    let bytes = |options: StoreOptions, fails: bool| {
        let store = Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory");
        bulk(&store, 1);
        if fails {
            store.spill(&there).expect_err("a file is there");
        }
        bulk(&store, 2);
        bulk(&store, 3);
        let mut to = Vec::new();
        store.write_file_bytes(&mut to).expect("its bytes");
        (store.memory_held().expect("in memory").expect("held").pieces, to)
    };
    let as_before = bytes(options(None, SMALL), false);
    assert!(as_before.0 >= 6, "{} pieces", as_before.0);
    for (options, fails) in [
        (options(Some(SMALL), 0), false),
        (options(Some(SMALL), LARGE), false),
        (options(Some(SMALL), 0), true),
    ] {
        let now = bytes(options, fails);
        assert_eq!(now.0, as_before.0);
        assert!(now.1 == as_before.1, "the same bytes");
    }
}

/// What cuts a piece in memory: the size given for it, else the file's, else the bound's, which neither goes past.
#[test]
fn each_limit_of_a_piece_in_memory() {
    let bound = MemoryBound::keeping(4 << 20, 4 << 20);
    let pieces = |options: StoreOptions| {
        let store = Store::memory(options, bound).expect("memory");
        for seed in 1..8 {
            bulk(&store, seed);
        }
        store.memory_held().expect("in memory").expect("held").pieces
    };
    let [of_small, of_large, of_bound] = [SMALL, 384 << 10, 512 << 10].map(|cut| pieces(options(Some(cut), 0)));
    assert!(of_small > of_large && of_large > of_bound, "{of_small}, {of_large}, {of_bound}");
    // none given: the file's, where that has one, else the bound's
    assert_eq!(pieces(options(None, SMALL)), of_small);
    assert_eq!(pieces(options(None, 0)), of_bound);
    assert_eq!(pieces(options(None, LARGE)), of_bound, "the file's, above the bound's");
    // given: whatever the file's, and never above the bound's
    assert_eq!(pieces(options(Some(SMALL), LARGE)), of_small);
    assert_eq!(pieces(options(Some(384 << 10), SMALL)), of_large);
    assert_eq!(pieces(options(Some(LARGE), 0)), of_bound);
    assert_eq!(pieces(options(Some(LARGE), SMALL)), of_bound);
}

/// A reader opened before the spill reads on over it, in the pieces of before and in the long one after.
#[test]
fn a_reader_held_over_the_spill_reads_on() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = store(0);
    let runs = write(&store, 1..3);
    let mut live = crate::spill::begin_as(&store, 77);
    crate::spill::push(&mut live, 0..2_000).expect("push");
    live.seal_all().expect("seal");
    let closed = store.read_run(runs[0].0).expect("reader");
    let mut growing = store.read_run(live.id()).expect("reader");
    let starts = |r: &eventfull_store::RunReader| {
        let id = crate::prune::id(&crate::prune::notes());
        r.chain_of(id).items(id, None).expect("items").items.iter().map(|i| i.start).collect::<Vec<_>>()
    };
    assert_eq!(starts(&growing), crate::spill::expected(2_000));
    store.spill(&path).expect("spill");
    let at_spill = sizes(&store, &path).len();
    crate::spill::push(&mut live, 2_000..12_000).expect("push");
    live.seal_all().expect("seal");
    write(&store, 3..5);
    assert_eq!(sizes(&store, &path).len(), at_spill);
    // nothing kept: each read goes to the file
    store.cache().set_budget(0);
    store.cache().set_times_budget(0);
    let id = crate::prune::id(&crate::prune::notes());
    assert_eq!(closed.chain_of(id).items(id, None).expect("items").items, runs[0].1);
    store.refresh_held(&mut growing);
    assert_eq!(starts(&growing), crate::spill::expected(12_000));
}

const ROLE: &str = "EVENTFULL_TEST_SPILL_CUTS";

/// Writes two runs, spills, then writes four into the long piece.
#[test]
#[ignore = "the child of a two-process test; does nothing when run alone"]
fn killed_child() {
    use std::io::{BufRead as _, Write as _};
    let Some(path) = std::env::var_os(ROLE) else { return };
    let store = store(0);
    write(&store, 1..3);
    store.spill(Path::new(&path)).expect("spill");
    write(&store, 3..7);
    store.project().flush().expect("flush");
    writeln!(std::io::stdout(), "ready").expect("stdout");
    std::io::stdin().lock().read_line(&mut String::new()).expect("stdin");
}

/// A process killed after it wrote on in the long piece leaves every run in its file. Cut anywhere in that piece, the file opens
/// with the runs of before the spill, and is written on.
#[test]
fn a_killed_process_leaves_its_long_piece() {
    let runs = write(&store(0), 1..7);
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let (mut child, _stdin, _lines) = crate::procs::spawn_child("spill_cuts::killed_child", (ROLE, &path));
    child.kill().expect("killed");
    child.wait().expect("gone");
    let left = std::fs::read(&path).expect("the file");
    let last = piece_spans(&path).pop().expect("a piece");
    assert!(last.len() > 4 * 256_000, "the last piece holds the runs after the spill: {last:?}");
    let store = open(&path);
    assert_reads(&store, &runs);
    store.close().expect("close");
    assert_whole(&path);

    let blocks: Vec<usize> = boundaries(&left[last.clone()]).into_iter().map(|b| last.start + b).collect();
    assert!(blocks.len() > 8, "{} blocks", blocks.len());
    for at in blocks.iter().step_by(blocks.len() / 8).flat_map(|b| [*b, b + 7]).filter(|at| *at <= left.len()) {
        let scratch = tempfile::tempdir().expect("scratch");
        lay_out(scratch.path(), &left[..at], None, &std::collections::BTreeMap::new(), &[]);
        let store = open(&project_path(scratch.path()));
        assert_reads(&store, &runs[..2]);
        let more = write(&store, 20..21);
        store.close().expect("close");
        assert_reads(&open(&project_path(scratch.path())), &more);
    }
}
