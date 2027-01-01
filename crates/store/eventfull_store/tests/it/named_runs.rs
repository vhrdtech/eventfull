//! What removes data and what brings it back: a run that a path names keeps its data through a compact, a prune, a memory
//! bound, an undo and a redo in any order; and a grid tile whose head differs from the index is refused.

use std::path::Path;

use eventfull_core::{EntryRef, EventsDef, PathValueOwned, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    ChunkRef, CloseAs, EventsChain, EventsOptions, GridValues, MEMORY_BYTES_MIN, MemoryBound, ReadMode, RunOptions, Store, StoreOptions,
};
use eventfull_time::{Clock, ClockKey, Tick};
use ww_tape::{ChunkHead, TrackDefOwned};

use crate::alloc;
use crate::common::{self, HOST, project_path};
use crate::common_paths::{SETTING, TABLE, moved, open, put, remove, value};
use crate::grid_tracks::{frequency, grid};
use crate::live::options;

/// The clock that counts a table's rows.
const ROWS: ClockKey = ClockKey(0x0de5);
/// Rows of each table.
const ROWS_LEN: u8 = 8;

fn column() -> TrackDefOwned {
    common::track(1, 1, "table.gain", "a", EventsDef::INSTANTS)
}

fn column_id() -> TrackId {
    track_def_id(&column())
}

/// A closed run of the rows of a table told apart by `n`, its column in `chain`.
fn table(store: &Store, n: u8, chain: EventsChain) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(n.into()), options(4, 0)).expect("begin"));
    w.add_clock(&Clock::places(ROWS, "rows".into())).expect("the rows");
    let mut cells = w.add_events_track_with(&column(), EventsOptions { window: None, chain }).expect("a column");
    for row in 0..ROWS_LEN {
        cells.push(Tick(row.into()), Tick(row.into()), 0, &[n, row]).expect("a cell");
    }
    drop(cells);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// The value `n` that names run `run`.
fn of_run(n: u8, run: RunId) -> PathValueOwned {
    PathValueOwned { runs: vec![run], ..value(n) }
}

/// Whether every row of the table in run `run` reads.
fn is_whole(store: &Store, run: RunId) -> bool {
    let Ok(r) = store.read_run(run) else { return false };
    let read = r.chain_of(column_id()).items(column_id(), None);
    read.is_ok_and(|read| read.stopped.is_none() && read.items.len() == usize::from(ROWS_LEN))
}

/// The runs that a path or an older version of one names and whose rows don't all read.
fn lost(store: &Store) -> Vec<RunId> {
    let versions = [TABLE, SETTING].into_iter().flat_map(|p| store.path_versions(p));
    let mut runs: Vec<RunId> = versions.filter_map(|v| v.value).flat_map(|v| v.runs).collect();
    runs.retain(|run| !is_whole(store, *run));
    runs
}

/// A table put at [TABLE] and taken back: its run, and the undo.
fn put_and_undone(store: &Store, chain: EventsChain) -> (RunId, EntryRef) {
    let run = table(store, 1, chain);
    store.edit_paths(vec![put(TABLE, of_run(1, run))]).expect("put");
    let undo = store.undo().expect("undone");
    assert_eq!(store.path_value(TABLE), None);
    (run, undo)
}

/// The path comes back over a run without a byte.
#[test]
fn a_redo_does_not_bring_back_a_table_a_compact_removed() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let (run, undo) = put_and_undone(&store, EventsChain::Shared);
    store.delete_run(run).expect("hidden");
    assert_eq!(store.compact().expect("compact").runs, [run]);
    let redone = store.redo_entry(undo);
    assert_eq!((lost(&store), store.path_value(TABLE)), (Vec::new(), None), "{redone:?}");
    assert!(redone.is_err(), "the redo tells why");
}

#[test]
fn a_put_of_a_table_a_compact_removed_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let run = table(&store, 1, EventsChain::Shared);
    store.delete_run(run).expect("hidden");
    assert_eq!(store.compact().expect("compact").runs, [run]);
    let put = store.edit_paths(vec![put(TABLE, of_run(1, run))]);
    assert_eq!(lost(&store), Vec::new(), "{put:?}");
    assert!(put.is_err(), "the put tells why");
}

crate::common::on_both_layouts! {
fn a_redo_does_not_bring_back_a_table_a_prune_emptied() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let (run, undo) = put_and_undone(&store, crate::common::own_events());
    store.prune_track(run, column_id()).expect("no version names it");
    let redone = store.redo_entry(undo);
    assert_eq!((lost(&store), store.path_value(TABLE)), (Vec::new(), None), "{redone:?}");
    assert!(redone.is_err(), "the redo tells why");
}
}

crate::common::on_both_layouts! {
/// A path names no table that is emptied already, so taking such a path away never stands between an actor and their
/// earlier edits.
fn a_put_of_a_table_a_prune_emptied_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(&project_path(root.path()));
    let (run, _) = put_and_undone(&store, crate::common::own_events());
    store.prune_track(run, column_id()).expect("no version names it");
    let put = store.edit_paths(vec![put(TABLE, of_run(1, run))]);
    assert_eq!((lost(&store), store.path_value(TABLE)), (Vec::new(), None), "{put:?}");
    assert!(put.is_err(), "the put tells why");
}
}

#[test]
fn a_redo_does_not_bring_back_a_table_a_memory_bound_dropped() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let (run, undo) = put_and_undone(&store, EventsChain::Shared);
    let mut w = common::W::new(store.begin_run(&common::run_record(2), options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&column()).expect("a track");
    let mut tick = 0;
    while store.evicted(run, column_id()).is_empty() {
        assert!(tick < 100_000, "the bound drops the table");
        w.push(1, Tick(tick), Tick(tick), 0, &[7; 1024]).expect("an item");
        tick += 1;
    }
    let redone = store.redo_entry(undo);
    assert_eq!((lost(&store), store.path_value(TABLE)), (Vec::new(), None), "{redone:?}");
    assert!(redone.is_err(), "the redo tells why");
    w.close(CloseAs::Closed).expect("close");
}

/// Every order of three steps after a table is put: what a path or a version names reads, whatever each step answers.
#[test]
fn no_order_of_edits_undos_and_compacts_loses_a_named_table() {
    /// The steps that change something right after the put: only they go first.
    const FIRST_STEPS: usize = 5;
    type Step = (&'static str, fn(&Store, [RunId; 2]));
    /// Whether a step is refused is not asked: only what is left.
    fn tried<T, E>(_: Result<T, E>) {}
    let steps: [Step; 8] = [
        ("put over", |s, [_, other]| tried(s.edit_paths(vec![put(TABLE, of_run(2, other))]))),
        ("remove", |s, _| tried(s.edit_paths(vec![remove(TABLE)]))),
        ("move", |s, [run, _]| tried(s.edit_paths(moved(TABLE, SETTING, of_run(1, run)).into()))),
        ("undo", |s, _| tried(s.undo())),
        ("delete", |s, runs| runs.into_iter().for_each(|run| tried(s.delete_run(run)))),
        ("redo", |s, _| tried(s.redo())),
        ("restore", |s, runs| runs.into_iter().for_each(|run| tried(s.restore_run(run)))),
        ("compact", |s, _| tried(s.compact())),
    ];
    for order in 0..FIRST_STEPS * steps.len().pow(2) {
        let picked = [order / 64, order / 8 % 8, order % 8].map(|i| steps[i]);
        let names = picked.map(|(name, _)| name);
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = open(&path);
        let runs = [table(&store, 1, EventsChain::Shared), table(&store, 2, EventsChain::Shared)];
        store.edit_paths(vec![put(TABLE, of_run(1, runs[0]))]).expect("put");
        for (_, step) in picked {
            step(&store, runs);
        }
        for run in runs {
            tried(store.delete_run(run));
        }
        tried(store.compact());
        assert_eq!(lost(&store), Vec::new(), "{names:?}");
        drop(store);
        assert_eq!(lost(&open(&path)), Vec::new(), "{names:?}, opened again");
    }
}

/// Chunk `c` of the file at `path` written again with the head `change` makes of its own, its checksums good.
fn change_head(path: &Path, c: &ChunkRef, change: impl FnOnce(&mut ChunkHead)) {
    let mut bytes = std::fs::read(path).expect("the file");
    let place = c.offset as usize..c.offset as usize + c.len as usize;
    let old = bytes[place.clone()].to_vec();
    let block = ww_tape::Block::read(&old).expect("a good block");
    let chunk = block.chunk().expect("a chunk");
    let columns: Vec<_> = chunk
        .columns()
        .map(|c| {
            let spec = ww_tape::chunk::ColumnSpec { kind: c.kind, codec: c.codec, param: c.param, len: c.bytes.len() };
            (spec, c.bytes)
        })
        .collect();
    let mut head = chunk.head();
    change(&mut head);
    let specs: Vec<_> = columns.iter().map(|(spec, _)| *spec).collect();
    let padding = old.len() - ww_tape::chunk::chunk_len(&head, &specs, 0);
    let mut new = vec![0; old.len()];
    ww_tape::chunk::write_chunk(&mut new, ww_tape::BlockId::new(block.session, block.seq), &head, &columns, padding).expect("written");
    bytes[place].copy_from_slice(&new);
    std::fs::write(path, bytes).expect("write");
}

/// The head of a tile says how many time steps it has. Memory is taken for them before its column, of a few bytes, is
/// looked at.
#[test]
fn a_tile_that_claims_many_steps_takes_no_memory_for_them() {
    /// Steps claimed: 128 MiB of cells. A head can claim 1024 times as many.
    const CLAIMED: u32 = 1 << 23;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::InProject::create(root.path(), &common::run_record(90), RunOptions::deterministic()).expect("create");
    let run = w.id();
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = grid(1, frequency());
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    g.push(&[1.0; 10]).expect("a step");
    drop(g);
    w.close(CloseAs::Closed).expect("close");
    let id = track_def_id(&def);
    let path = project_path(root.path());
    let second = {
        let r = common::read_run(root.path(), run);
        let index = r.grid_index(id).expect("the index");
        let (_, chunk) = index.cell_chunks().nth(1).expect("a second tile");
        *chunk
    };
    change_head(&path, &second, |head| head.count = CLAIMED);

    let r = common::read_run_as(root.path(), run, ReadMode::Prefix);
    let before = alloc::counts().1;
    let (mut cells, mut unread) = (0, true);
    if let Ok(index) = r.grid_index(id) {
        let visit = r.grid_cells::<f32>(&index, 0..1, std::slice::from_ref(&(0..10)), 0, |tile| {
            if let GridValues::Cells(values) = tile.values {
                cells += values.len();
            }
        });
        unread = visit.is_ok_and(|v| v.first_unread.is_some());
    }
    let taken = alloc::counts().1 - before;
    assert!(unread, "the tile is damaged");
    assert!(cells <= 10, "{cells} cells of 10");
    assert!(taken < 16 << 20, "{taken} bytes for a tile of 4 cells");
}
