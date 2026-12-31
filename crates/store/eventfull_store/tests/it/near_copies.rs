//! The second copy of each definition in a store that began in memory (CORE-198): once it spilled its long pieces hold both, as
//! those of a file store, so no lost sector costs a definition. In memory each piece holds them once.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::check::{Verdict, check};
use eventfull_store::{CloseAs, EventItem, MemoryBound, ProjectOptions, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{Block, DefinitionKind, Medium, OpenOptions, RecordTrack, Slot, TapeReader};

use crate::common::{self, piece_spans, project_path};
use crate::common_paths::open;
use crate::compact::{bulk, notes};
use crate::recover::boundaries;
use crate::spill::{begin_as, expected, push, starts_of};

/// What a disk loses at once.
const SECTOR: usize = 4 << 10;
/// The least size of a piece called long here.
const LONG: usize = 200 << 10;

/// A store kept whole in memory, cut at `cut` bytes there and never in its file.
fn memory(cut: u64) -> Store {
    memory_of(cut, 0)
}

/// As [memory], cut at `file` bytes in its file.
fn memory_of(cut: u64, file: u64) -> Store {
    let mut project = ProjectOptions::deterministic();
    (project.memory_cut_bytes, project.cut.bytes) = (Some(Bytes::new(cut)), Bytes::new(file));
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    Store::memory(options, MemoryBound::keeping(1 << 30, 1 << 29)).expect("memory")
}

/// The slots of the definitions the piece `bytes` gives a reader. Those of kind [DefinitionKind::Item] are left out: ww_tape writes them once
/// in every file, for its writer does not hold them.
///
/// Where the end of the piece does not read, its index with it, the blocks are walked from its start.
fn definitions(bytes: &[u8]) -> BTreeSet<Slot> {
    let of = |medium| {
        let options = OpenOptions { medium, ..OpenOptions::default() };
        TapeReader::open_with(bytes, options).and_then(|t| t.definitions_at(0, u64::MAX))
    };
    let at = of(Medium::File).or_else(|_| of(Medium::Raw)).expect("the piece opens");
    at.items.into_keys().filter(is_copied).collect()
}

/// Whether a writer of a file copies the definition in `slot`.
fn is_copied(slot: &Slot) -> bool {
    !matches!(slot, Slot::Own { kind: DefinitionKind::Item, .. })
}

/// Each record of a definition in `bytes`: its slot, its item, and where its block lies.
fn records(bytes: &[u8]) -> Vec<(Slot, Vec<u8>, Range<usize>)> {
    let ends = boundaries(bytes);
    assert_eq!(ends.last(), Some(&bytes.len()), "blocks to the end");
    let (mut out, mut buf) = (Vec::new(), Vec::new());
    for at in ends.iter().zip(&ends[1..]).map(|(a, b)| *a..*b) {
        let block = Block::read(&bytes[at.clone()]).expect("a block");
        if !block.is_repeat() {
            continue;
        }
        for record in block.decode(&mut buf).expect("a body").records() {
            let record = record.expect("a record");
            if record.track == RecordTrack::Definitions
                && let Some(slot) = Slot::of(record.track, record.item, false)
            {
                out.push((slot, record.item.to_vec(), at.clone()));
            }
        }
    }
    out
}

/// The definitions that one sector lost costs a long piece of the closed file at `path`, by the place of the piece in it.
fn lost_by_a_sector(path: &Path) -> BTreeMap<usize, BTreeSet<Slot>> {
    let file = std::fs::read(path).expect("the file");
    let mut lost = BTreeMap::new();
    let long: Vec<_> = piece_spans(path).into_iter().enumerate().filter(|(_, p)| p.len() >= LONG).collect();
    assert!(!long.is_empty(), "a long piece");
    for (n, piece) in long {
        let whole = definitions(&file[piece.clone()]);
        assert!(whole.len() > 5, "{} definitions", whole.len());
        let held: Vec<_> = records(&file[piece.clone()])
            .into_iter()
            .map(|(slot, item, at)| (slot, item, piece.start + at.start..piece.start + at.end))
            .collect();
        // a sector without a definition costs none
        let sectors: BTreeSet<usize> = held.iter().flat_map(|(.., at)| at.start / SECTOR..at.end.div_ceil(SECTOR)).collect();
        for sector in sectors {
            let sector = sector * SECTOR..((sector + 1) * SECTOR).min(file.len());
            let mut hurt = file.clone();
            hurt[sector.clone()].fill(0);
            let left = definitions(&hurt[piece.clone()]);
            let gone: BTreeSet<Slot> = whole.difference(&left).copied().collect();
            if !gone.is_empty() {
                lost.entry(n).or_insert_with(BTreeSet::new).extend(gone);
            }
        }
    }
    lost
}

/// Two closed runs and one being written, then `at_spill`, then the open run written on and two more: the runs, and the open one.
fn written(store: &Store, at_spill: impl FnOnce()) -> ([RunId; 4], RunId) {
    let [a, b] = [1, 2].map(|seed| bulk(store, seed));
    let mut w = begin_as(store, 7);
    push(&mut w, 0..500).expect("push");
    w.seal_all().expect("sealed");
    at_spill();
    push(&mut w, 500..3_000).expect("push");
    let c = bulk(store, 3);
    let live = w.id();
    w.close(CloseAs::Closed).expect("close");
    ([a, b, c, bulk(store, 4)], live)
}

/// The closed file at `path` is whole, and its runs read as they did.
fn assert_reads(path: &Path, whole: &[(RunId, Vec<EventItem>)], live: RunId) {
    let found = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(found.verdict(), Verdict::Whole, "{found:?}");
    let store = open(path);
    for (run, items) in whole {
        assert_eq!(&notes(&store, *run), items);
    }
    assert_eq!(starts_of(&store, live), expected(3_000));
}

/// A file store, cut where the others spill, loses no definition to a lost sector: what the stores spilled are measured by.
#[test]
fn a_file_store_loses_no_definition_to_a_sector() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("a file store");
    written(&store, || store.cut().expect("cut"));
    store.close().expect("close");
    assert_eq!(lost_by_a_sector(&path), BTreeMap::new());
}

/// The long piece a spill leaves loses no definition to a lost sector, begun in memory as it was.
#[test]
fn a_spilled_store_loses_no_definition_to_a_sector() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = memory(96 << 10);
    let mut at_spill = 0;
    let (runs, live) = written(&store, || {
        store.spill(&path).expect("spill");
        at_spill = piece_spans(&path).len();
    });
    store.project().flush().expect("flush");
    assert_eq!(piece_spans(&path).len(), at_spill, "one piece from the spill on");
    let whole = runs.map(|r| (r, notes(&store, r)));
    store.close().expect("close");
    // the pieces ended in memory stay as they were
    assert_eq!(lost_by_a_sector(&path).split_off(&(at_spill - 1)), BTreeMap::new());
    assert_reads(&path, &whole, live);
}

/// What a sector costs the long pieces of `store`, of the file at `path`: written, `at_spill` meanwhile, compacted, runs `more` written, closed.
fn lost_after_compact(path: &Path, store: &Store, at_spill: impl FnOnce(&Store), more: Range<u64>) -> BTreeMap<usize, BTreeSet<Slot>> {
    let ([a, b, c, d], live) = written(store, || at_spill(store));
    let whole = [b, c, d].map(|r| (r, notes(store, r)));
    store.compact_runs(&[a]).expect("compacted");
    more.for_each(|seed| _ = bulk(store, seed));
    store.close().expect("close");
    assert_reads(path, &whole, live);
    lost_by_a_sector(path)
}

/// A compact of a spilled store joins its pieces into long ones that lose to a sector what those of a file store lose, right after it
/// and written on: nothing.
#[test]
fn a_compact_of_a_spilled_store_loses_no_more_to_a_sector_than_a_file_store() {
    for (file, more) in [(0, 0..0), (0, 5..7), (600 << 10, 0..0), (600 << 10, 5..7)] {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("twin.wwt");
        let mut project = ProjectOptions::deterministic();
        project.cut.bytes = Bytes::new(file);
        let store = Store::open(&path, StoreOptions { project, ..StoreOptions::deterministic() }).expect("a file store");
        let twin = lost_after_compact(&path, &store, |s| s.cut().expect("cut"), more.clone());
        assert!(twin.is_empty(), "cut at {file}, then runs {more:?}: {twin:?}");
        for cut in [64 << 20, 96 << 10] {
            let path = root.path().join(format!("spilled-{cut}.wwt"));
            let lost = lost_after_compact(&path, &memory_of(cut, file), |s| s.spill(&path).expect("spill"), more.clone());
            assert_eq!(lost, twin, "cut at {cut}, then at {file}, then runs {more:?}");
        }
    }
}

/// Bytes the blocks of the layouts tried lie apart by, and how many layouts: over a sector together.
const PAD_STEP: usize = 599;
const PADS: usize = 8;

/// As [a_compact_of_a_spilled_store_loses_no_more_to_a_sector_than_a_file_store], wherever the definitions lie in their sectors.
#[test]
fn a_compact_loses_no_definition_to_a_sector_in_any_layout() {
    for pad in (0..PADS).map(|n| n * PAD_STEP) {
        let root = tempfile::tempdir().expect("scratch");
        let begun = |store: &Store| {
            let mut first = store.begin_run(&common::padded_record(9, pad), RunOptions::deterministic()).expect("begin");
            first.close(CloseAs::Closed).expect("close");
        };
        let path = root.path().join("twin.wwt");
        let store = Store::open(&path, StoreOptions::deterministic()).expect("a file store");
        begun(&store);
        assert_eq!(
            lost_after_compact(&path, &store, |s| s.cut().expect("cut"), 5..6),
            BTreeMap::new(),
            "a file, {pad} bytes more"
        );
        let path = root.path().join("spilled.wwt");
        let store = memory(64 << 20);
        begun(&store);
        let lost = lost_after_compact(&path, &store, |s| s.spill(&path).expect("spill"), 5..6);
        assert_eq!(lost, BTreeMap::new(), "spilled, {pad} bytes more");
    }
}

/// A piece ended in memory that a compact keeps by itself, as the file is cut at a size, holds its definitions once. Its bundle lost, its
/// runs read on by the bundle of the next piece.
#[test]
fn a_bundle_lost_in_a_piece_from_memory_is_read_from_the_next_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = memory_of(64 << 20, 300 << 10);
    let ([a, b, c, d], live) = written(&store, || store.spill(&path).expect("spill"));
    let whole = [b, c, d].map(|r| (r, notes(&store, r)));
    store.compact_runs(&[a]).expect("compacted");
    store.close().expect("close");
    let mut file = std::fs::read(&path).expect("the file");
    let first = piece_spans(&path).swap_remove(0);
    let held = records(&file[first.clone()]);
    let is_bundle = |slot: &Slot| matches!(slot, Slot::Own { kind: DefinitionKind::Bundle, .. });
    let bundles: Vec<_> = held.iter().filter(|(slot, ..)| is_bundle(slot)).collect();
    let [(slot, _, at)] = bundles[..] else {
        panic!("{} records of the bundle", bundles.len())
    };
    // a sector within its block
    let sector = (first.start + at.start).div_ceil(SECTOR) * SECTOR;
    file[sector..sector + SECTOR].fill(0);
    assert!(!definitions(&file[first]).contains(slot), "the piece alone has lost it");
    std::fs::write(&path, &file).expect("damaged");
    let store = open(&path);
    for (run, items) in &whole {
        assert_eq!(&notes(&store, *run), items);
    }
    assert_eq!(starts_of(&store, live), expected(3_000));
}

/// The copies are of the definitions, however much data follows: the spilled piece holds as many records of each as a file
/// store's, and as many bytes with eight times the data.
#[test]
fn the_copies_do_not_grow_with_the_data() {
    let bytes = |items: i64, spills: bool| {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = if spills {
            memory(64 << 20)
        } else {
            Store::open(&path, StoreOptions::deterministic()).expect("a file store")
        };
        let mut o = RunOptions::deterministic();
        o.chunk_items = 256;
        let mut w = common::W::new(store.begin_run(&common::run_record(1), o).expect("begin"));
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        w.add_events_track(&crate::prune::notes()).expect("notes");
        w.push(2, Tick(0), Tick(0), 0, &[1; 64]).expect("push");
        w.seal_all().expect("sealed");
        if spills {
            store.spill(&path).expect("spill");
        } else {
            store.cut().expect("cut");
        }
        let mut x = 1_u64;
        for i in 1..items {
            let payload: [u8; 64] = std::array::from_fn(|_| {
                x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                x.to_be_bytes()[0]
            });
            w.push(2, Tick(i), Tick(i), 0, &payload).expect("push");
        }
        w.seal_all().expect("sealed");
        store.project().flush().expect("flush");
        let file = std::fs::read(&path).expect("the file");
        let last = piece_spans(&path).pop().expect("a piece");
        let held = records(&file[last.clone()]);
        (last.len(), held.iter().map(|(_, item, _)| item.len()).sum::<usize>())
    };
    let [short, long] = [8_000, 64_000].map(|items| bytes(items, true));
    assert!(long.0 - long.1 > 6 * (short.0 - short.1), "the data grew: {short:?}, {long:?}");
    let [of_file, of_long_file] = [8_000, 64_000].map(|items| bytes(items, false));
    assert_eq!((short.1, long.1), (of_file.1, of_long_file.1), "as a file store's");
    assert!(long.1 < short.1 * 2, "{short:?}, {long:?}");
}

/// A store that never spills holds each definition once in a piece, also after a spill that failed.
#[test]
fn a_piece_in_memory_holds_each_definition_once() {
    let root = tempfile::tempdir().expect("scratch");
    let there = project_path(root.path());
    std::fs::write(&there, b"another's").expect("a file there");
    let store = memory(128 << 10);
    bulk(&store, 1);
    store.spill(&there).expect_err("a file is there");
    bulk(&store, 2);
    let path = root.path().join("bytes.wwt");
    let mut file = Vec::new();
    store.write_file_bytes(&mut file).expect("its bytes");
    std::fs::write(&path, &file).expect("written");
    let pieces = piece_spans(&path);
    assert!(pieces.len() > 1, "{} pieces", pieces.len());
    for piece in pieces {
        let held = records(&file[piece]);
        for (slot, item, _) in &held {
            let records = held.iter().filter(|(s, i, _)| (s, i) == (slot, item)).count();
            assert_eq!(records, 1, "{slot:?}");
        }
    }
}
