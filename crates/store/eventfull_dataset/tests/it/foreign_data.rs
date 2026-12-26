//! Tables and grids another writer made: each reads as it is, or is refused with its reason, in bounded memory.

use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    Actor, ActorId, ClockKey, PathContentOwned, PathEditOwned, PathValueOwned, ProducerOwned, PutPathOwned, RunId, RunRecordOwned, TrackId,
};
use eventfull_dataset::stored::{DatasetOwned, StoredTableOwned};
use eventfull_dataset::{
    Axis, CellBox, Column, ColumnIndex, ColumnKind, Columns, Conditions, DatasetError, GridSource, NewGrid, NewTable, OpenDataset, Parts,
    Quantity, ReadPart, RowIndex, StoredCells, StoredRows, TableDraft, TableSource, TableState, TableWriter, Unit, Values, list_tables,
    open, scan, write_grid,
};
use eventfull_store::describe::track_def_id;
use eventfull_store::{ChunkRef, CloseAs, MEMORY_BYTES_MIN, MemoryBound, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, Tick};
use ww_tape::{ChunkHead, ItemsOwned};
use ww_version::{FullVersionOwned, VersionOwned};

const PATH: &str = "data/bench/sweep";
const ROWS: ClockKey = ClockKey(0x20);
/// The actor of a deterministic project's own entries.
const BY: Actor = Actor { id: ActorId(0), session: 0 };
const FIRST: ColumnIndex = ColumnIndex::new(0);

fn store(root: &Path) -> Store {
    Store::open(&root.join("p.wwt"), StoreOptions::deterministic()).expect("open")
}

fn record(what: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_dataset".into(), VersionOwned::new(0, 1, 0)),
            git_sha: what.into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn create(store: &Store, path: &str, columns: Vec<Column>) -> TableWriter {
    let new = NewTable {
        path: path.into(),
        replace: false,
        columns: Columns::new(columns).expect("columns"),
        conditions: Conditions::default(),
        note: String::new(),
        by: BY,
        record: record(path),
    };
    TableWriter::create(store, new).expect("a table")
}

fn put(store: &Store, path: &str, value: PathValueOwned) {
    let put = PutPathOwned { path: path.into(), value, moved_from: None };
    store.edit_paths(vec![PathEditOwned::Put(put)]).expect("put");
}

fn table(store: &Store, path: &str) -> Result<StoredRows, DatasetError> {
    match open(store, path)? {
        OpenDataset::Table(rows) => Ok(*rows),
        OpenDataset::Grid(_) => panic!("a grid"),
    }
}

/// Every number of the first column of the table at `path`.
fn numbers(store: &Store, path: &str) -> Result<Vec<f64>, DatasetError> {
    let table = table(store, path)?;
    let page = table.rows(&[FIRST], table.all_rows())?;
    Ok(page.numbers(FIRST).expect("numbers").to_vec())
}

/// A closed run with a column of texts, an item at each of `ticks`, and what a path says of it with `rows` rows.
fn texts_at(store: &Store, ticks: &[i64], rows: Option<u64>) -> PathValueOwned {
    let mut run = store
        .begin_run(&record(&format!("{ticks:?} {rows:?}")), RunOptions::deterministic())
        .expect("a run");
    let clock = run.add_clock(&Clock::places(ROWS, "rows".into())).expect("the rows");
    let def = crate::read::track(1, clock, "board", ItemsOwned::RawBytes);
    let mut items = run.add_events_track(&def).expect("a track");
    for tick in ticks {
        items.push(Tick(*tick), Tick(*tick), 0, b"B1").expect("an item");
    }
    drop(items);
    let columns = Columns::new(vec![Column::label("board")]).expect("columns");
    let table = StoredTableOwned::new(run.id(), &columns, &[track_def_id(&def)], &Conditions::default()).expect("a table");
    run.close(CloseAs::Closed).expect("closed");
    let run = table.run;
    PathValueOwned {
        content: PathContentOwned::Typed(DatasetOwned::Table(StoredTableOwned { rows, ..table }).to_item().expect("written")),
        runs: vec![run],
        blobs: Vec::new(),
    }
}

/// Two items make a table of 2^62 rows: what looks at each of them never ends.
#[test]
fn a_cell_at_a_far_tick_makes_no_endless_table() {
    /// Parts of a scan that the two cells may take: more than the rows without a cell that a description may state.
    const PARTS_MAX: usize = 1024;
    const FAR: i64 = 1 << 62;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    for rows in [None, Some(FAR.unsigned_abs())] {
        put(&store, PATH, texts_at(&store, &[0, FAR], rows));
        let Ok(table) = table(&store, PATH) else { continue };
        let mut parts = 0;
        let scanned = scan(&table, &[FIRST], table.all_rows(), |_| {
            parts += 1;
            if parts > PARTS_MAX {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        assert!(parts <= PARTS_MAX, "{rows:?}: {} rows of 2 cells, {scanned:?}", table.row_count().get());
    }
}

/// One part of a scan holds the texts of all its rows at once, whatever they take.
#[test]
fn a_small_file_of_long_texts_fills_no_memory() {
    /// The most one read may hold; a part of a scan has 4096 rows, so 4 GiB of such texts.
    const HELD_MAX: usize = 64 << 20;
    const TEXTS: usize = 96;
    let root = tempfile::tempdir().expect("scratch");
    {
        let store = store(root.path());
        let mut writer = create(&store, PATH, vec![Column::label("board")]);
        let text: Arc<str> = Arc::from("a".repeat(1 << 20));
        for _ in 0..TEXTS {
            writer.append(vec![Values::Texts(vec![Some(Arc::clone(&text))])]).expect("a row");
        }
        writer.finish().expect("whole");
    }
    let file = std::fs::metadata(root.path().join("p.wwt")).expect("the file").len();
    let store = store(root.path());
    let table = table(&store, PATH).expect("opens");
    let mut most = 0;
    let scanned = scan(&table, &[FIRST], table.all_rows(), |page| {
        let Some(Values::Texts(texts)) = page.column(FIRST) else {
            panic!("texts")
        };
        most = most.max(texts.iter().flatten().map(|t| t.len()).sum());
        ControlFlow::Continue(())
    });
    assert!(most <= HELD_MAX, "{most} bytes held at once from a file of {file}: {scanned:?}");
}

fn grid_of(store: &Store, cells: u32) {
    let new = NewGrid {
        path: PATH.into(),
        replace: false,
        axes: vec![Axis::regular("load", "A", 0.0, 1.0, cells).expect("an axis")],
        quantities: vec![(Quantity { name: "gain".into(), unit: Unit::from("dB") }, Parts::One)],
        conditions: Conditions::default(),
        note: String::new(),
        by: BY,
        record: record("grid"),
    };
    let written = write_grid(store, new, |_, cells| {
        let places = cells.at(0).expect("an axis");
        Ok((places.start.get()..places.end.get()).map(f64::from).collect())
    });
    written.expect("written");
}

fn quantity(store: &Store) -> Result<StoredCells, DatasetError> {
    match open(store, PATH)? {
        OpenDataset::Grid(mut quantities) => Ok(quantities.remove(0)),
        OpenDataset::Table(_) => panic!("a table"),
    }
}

/// The first track that the value at [PATH] names.
fn track_at(store: &Store) -> TrackId {
    let PathContentOwned::Typed(item) = store.path_value(PATH).expect("a value").content else {
        panic!("typed")
    };
    match DatasetOwned::from_item(&item).expect("a dataset") {
        DatasetOwned::Table(t) => t.columns[0].track,
        DatasetOwned::Grid(g) => g.quantities[0].track,
        DatasetOwned::Unknown(_) => panic!("a newer dataset"),
    }
}

fn run_at(store: &Store) -> RunId {
    store.path_value(PATH).expect("a value").runs[0]
}

/// The chunks of the grid's tiles with their coordinates.
fn tiles(store: &Store) -> Vec<(ww_tape::TileCoords, ChunkRef)> {
    let run = store.read_run(run_at(store)).expect("the run");
    let track = track_at(store);
    let index = run.chain_of(track).grid_index(track).expect("the index");
    index.cell_chunks().map(|(tile, chunk)| (tile, *chunk)).collect()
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

/// Two chunks say that they are one tile and none is another: as many cells as asked, and some of them were never there.
#[test]
fn a_tile_told_twice_does_not_stand_for_one_that_is_missing() {
    const CELLS: u32 = 200_000;
    let root = tempfile::tempdir().expect("scratch");
    let tiles = {
        let store = store(root.path());
        grid_of(&store, CELLS);
        tiles(&store)
    };
    assert!(tiles.len() > 2, "tiles of one size: {tiles:?}");
    change_head(&root.path().join("p.wwt"), &tiles[1].1, |head| head.tile = tiles[0].0);
    let store = store(root.path());
    let read = quantity(&store).and_then(|q| q.cells(&CellBox::all(q.axes()), ReadPart::First));
    let Ok(cells) = read else { return };
    let missing = cells.iter().filter(|v| v.is_nan()).count();
    panic!("{missing} of {CELLS} cells were never there, and the read is whole");
}

/// The places of an axis rise or fall, or the grid is refused: a listed axis with these places is.
#[test]
fn a_regular_axis_whose_places_are_one_is_refused() {
    let listed = Axis::listed("load", "A", &[1e300, 1e300 + 1.0]);
    assert!(listed.is_err(), "{listed:?}");
    let regular = Axis::regular("load", "A", 1e300, 1.0, 2);
    assert!(regular.is_err(), "{regular:?}");
    // the first two and the last two differ here, those between do not
    let between = Axis::regular("load", "A", 9_007_199_254_740_992.0, 1.5, 5);
    assert!(between.is_err(), "{between:?}");
    assert!(Axis::regular("load", "A", 1e9, 1e-6, 1_000_000).is_ok());
    assert!(Axis::regular("load", "A", 1e300, 1.0, 1).is_ok(), "one place is unlike all others");
}

/// A table whose path does not name its run opens as any other, and the next compact takes its rows.
#[test]
fn a_table_whose_path_does_not_name_its_run_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let value = texts_at(&store, &[0, 1, 2], Some(3));
    let run = value.runs[0];
    let other = store.begin_run(&record("other"), RunOptions::deterministic()).expect("a run").id();
    let second = PathValueOwned { runs: vec![other, run], ..value.clone() };
    put(&store, PATH, second);
    assert!(matches!(table(&store, PATH), Err(DatasetError::Damaged(_))), "only the first run keeps its rows");
    put(&store, PATH, PathValueOwned { runs: Vec::new(), ..value });
    if table(&store, PATH).is_err() {
        return;
    }
    if store.delete_run(run).is_ok() {
        store.compact().expect("compact");
    }
    let table = table(&store, PATH).expect("the table that opened before still opens");
    assert_eq!(table.row_count().get(), 3);
}

/// Items pushed into another run of `store` until `enough`, or until the store refuses one: whether it was enough.
fn fill(store: &Store, enough: impl Fn(&Store) -> bool) -> bool {
    let options = RunOptions { chunk_items: 4, ..RunOptions::deterministic() };
    let mut other = store.begin_run(&record("other"), options).expect("a run");
    let clock = other.add_clock(&Clock::places(ROWS, "rows".into())).expect("a clock");
    let def = crate::read::track(1, clock, "other", ItemsOwned::RawBytes);
    let mut items = other.add_events_track(&def).expect("a track");
    for tick in 0..100_000 {
        if enough(store) {
            return true;
        }
        if items.push(Tick(tick), Tick(tick), 0, &[7; 1024]).is_err() {
            return false;
        }
    }
    false
}

/// The cells of a draft stay while other runs fill the bound: those are refused more, and the table is listed whole.
#[test]
fn a_draft_keeps_its_cells_until_it_is_listed() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let new = NewTable {
        path: PATH.into(),
        columns: Columns::new(vec![Column::label("board")]).expect("columns"),
        conditions: Conditions::new(Vec::new()).expect("none"),
        note: String::new(),
        replace: false,
        by: Actor { id: ActorId(1), session: 1 },
        record: record("draft"),
    };
    let mut draft = TableDraft::begin(&store, new).expect("a draft");
    let run = draft.run();
    let cells = Values::Texts(vec![Some("B1".into()); 1000]);
    draft.append(vec![cells.clone()]).expect("rows");
    let whole = draft.whole(String::new()).expect("whole");
    assert!(
        !fill(&store, |store| store.project().state().runs[&run].evicted.values().any(|e| !e.is_empty())),
        "nothing of it goes"
    );
    list_tables(vec![whole]).expect("listed");
    let table = table(&store, PATH).expect("opens");
    assert_eq!(table.rows(&[FIRST], table.all_rows()).expect("rows").column(FIRST), Some(&cells));
}

/// A recording gives a table its clock: it may lose data before the table is made, and after.
#[test]
fn a_memory_bound_drops_data_of_a_recording_whose_clock_a_table_has() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let options = RunOptions { chunk_items: 4, ..RunOptions::deterministic() };
    let mut recording = store.begin_run(&record("recording"), options).expect("a run");
    let clock = recording.add_clock(&Clock::places(ClockKey(0x31), "other".into())).expect("a clock");
    let device = crate::write::device();
    recording.add_clock(&device).expect("the clock of the table");
    let mut items = recording
        .add_events_track(&crate::read::track(1, clock, "a", ItemsOwned::RawBytes))
        .expect("a track");
    let run = recording.id();
    let mut tick = 0;
    let mut record_until_more_is_dropped = || {
        let dropped = || store.project().state().runs[&run].evicted.clone();
        let before = dropped();
        while dropped() == before {
            assert!(tick < 100_000, "the bound drops older data");
            items.push(Tick(tick), Tick(tick), 0, &[7; 1024]).expect("it goes on");
            tick += 1;
        }
    };
    record_until_more_is_dropped();
    let mut table = create(&store, PATH, vec![Column::new("moment", ColumnKind::Time(device.key()))]);
    table.append(vec![Values::Times(vec![Some(Tick(7))])]).expect("a row");
    table.finish().expect("whole");
    assert!(store.path_value(PATH).expect("a value").runs.contains(&run), "it names the recording");
    record_until_more_is_dropped();
}

/// The texts of one row take no more than any other read.
#[test]
fn one_row_of_many_long_texts_is_read_by_fewer_columns() {
    const COLUMNS: usize = 80;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let text: Arc<str> = Arc::from("a".repeat(1 << 20));
    let mut writer = create(&store, PATH, (0..COLUMNS).map(|n| Column::label(&format!("c{n}"))).collect());
    writer.append(vec![Values::Texts(vec![Some(text)]); COLUMNS]).expect("a row");
    writer.finish().expect("whole");
    let table = table(&store, PATH).expect("opens");
    let all = table.columns().places();
    assert!(matches!(table.rows(&all, table.all_rows()), Err(DatasetError::TooLong { .. })));
    assert!(matches!(
        scan(&table, &all, table.all_rows(), |_| ControlFlow::Continue(())),
        Err(DatasetError::TooLong { .. })
    ));
    assert!(table.rows(&all[..60], table.all_rows()).is_ok());
}

/// A table of `cells` in one column of a memory project, put, taken back, dropped by the bound and brought back: the cells
/// that a read gives of a table said to be whole; None where it is refused or not said to be whole.
fn brought_back(column: Column, cells: Values) -> Option<Values> {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut writer = create(&store, PATH, vec![column]);
    let run = writer.run();
    writer.append(vec![cells.clone()]).expect("rows");
    let track = track_at(&store);
    writer.finish().expect("whole");
    let read = |store: &Store| {
        let table = table(store, PATH).ok().filter(|t| t.state() == TableState::Finished)?;
        table.rows(&[FIRST], table.all_rows()).ok()?.column(FIRST).cloned()
    };
    assert_eq!(read(&store), Some(cells));
    let mut undone = Vec::new();
    while store.path_value(PATH).is_some() {
        undone.push(store.undo().expect("undone"));
    }

    assert!(fill(&store, |store| !store.evicted(run, track).is_empty()), "the bound drops the table");
    for undo in undone.into_iter().rev() {
        if store.redo_entry(undo).is_err() {
            break;
        }
    }
    read(&store)
}

#[test]
fn numbers_a_memory_bound_dropped_do_not_come_back_as_a_whole_table() {
    let cells = Values::Numbers((0..1000).map(f64::from).collect());
    assert_eq!(brought_back(Column::number("gain", "dB"), cells), None);
}

/// A text that is gone reads as one that was never written.
#[test]
fn texts_a_memory_bound_dropped_do_not_come_back_as_a_whole_table() {
    let cells = Values::Texts(vec![Some("B1".into()); 1000]);
    let read = brought_back(Column::label("board"), cells);
    let Some(Values::Texts(texts)) = read else { return };
    let gone = texts.iter().filter(|t| t.is_none()).count();
    panic!("{gone} of {} texts are gone, and the table is whole", texts.len());
}

/// A path that describes no dataset, one whose run is gone and one with a false count of rows: each is refused by itself.
#[test]
fn a_bad_table_stops_no_other() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, vec![Column::number("gain", "dB")]);
    writer.append(vec![Values::Numbers(vec![1.0, 2.0])]).expect("rows");
    writer.finish().expect("whole");
    put(&store, "data/bad/rows", texts_at(&store, &[0], Some(u64::MAX)));
    put(&store, "data/bad/early", texts_at(&store, &[-5, 0], Some(1)));
    let good = store.path_value(PATH).expect("a value");
    let PathContentOwned::Typed(mut item) = good.content.clone() else {
        panic!("typed")
    };
    item.value.truncate(item.value.len() / 2);
    put(&store, "data/bad/bytes", PathValueOwned { content: PathContentOwned::Typed(item), ..good });
    for path in ["data/bad/rows", "data/bad/bytes"] {
        assert!(open(&store, path).is_err(), "{path}");
    }
    let early = table(&store, "data/bad/early").and_then(|t| t.rows(&[FIRST], RowIndex::new(0)..RowIndex::new(1)));
    assert!(early.is_ok_and(|page| page.rows().len() == 1), "an item before the first row is no row");
    assert_eq!(numbers(&store, PATH).expect("reads"), [1.0, 2.0]);
}
