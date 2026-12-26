//! Tables and grids written (DATA-1): what [TableWriter] and [write_grid] put into a store reads back through [open], also
//! after an open of the project, a kill and a writer that went.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{
    Actor, ActorId, ClockKey, Element, PathContentOwned, PathEditOwned, PathValueOwned, ProducerOwned, PutPathOwned, RemovePathOwned,
    RunId, RunRecordOwned,
};
use eventfull_dataset::stored::{DatasetOwned, NOTE_BYTES_MAX};
use eventfull_dataset::{
    Axis, CellBox, CellCount, Column, ColumnIndex, ColumnKind, Columns, Condition, Conditions, DatasetError, Date, GRID_CELLS_MAX,
    GridSource, NewGrid, NewTable, OpenDataset, Page, Parts, Quantity, ReadPart, RowCount, RowIndex, StoredCells, StoredRows,
    TEXT_BYTES_MAX, TableDraft, TableSource, TableState, TableWriter, Unit, Values, WholeTable, WriteError, list_tables, open,
    open_version, unlisted_runs, write_grid,
};
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{Clock, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_version::{FullVersionOwned, VersionOwned};

const PATH: &str = "data/bench/sweep";
/// A clock of a recording, for columns of times.
const DEVICE: ClockKey = ClockKey(0xde);
const NAN: f64 = f64::NAN;
/// The actor of a deterministic project's own entries: [Store::undo] takes back what it wrote.
const BY: Actor = Actor { id: ActorId(0), session: 0 };

fn store(root: &Path) -> Store {
    Store::open(&root.join("p.wwt"), StoreOptions::deterministic()).expect("open")
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "test".into(),
            version: FullVersionOwned::new("eventfull_dataset".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn conditions() -> Conditions {
    Conditions::new(vec![Condition::number("temperature", 85.0, "°C")]).expect("conditions")
}

/// The table `columns` to write at `path`.
fn new_table(path: &str, columns: Vec<Column>) -> NewTable {
    NewTable {
        path: path.into(),
        replace: true,
        columns: Columns::new(columns).expect("columns"),
        conditions: conditions(),
        note: "after the repair".into(),
        by: BY,
        record: record(),
    }
}

fn create(store: &Store, path: &str, columns: Vec<Column>) -> TableWriter {
    TableWriter::create(store, new_table(path, columns)).expect("a table")
}

fn stored_as(name: &str, stored: Element) -> Column {
    Column { kind: ColumnKind::Number { stored }, ..Column::number(name, "") }
}

fn gain() -> Vec<Column> {
    vec![Column::number("gain", "dB")]
}

fn numbers(cells: &[f64]) -> Values {
    Values::Numbers(cells.to_vec())
}

fn texts(cells: &[Option<&str>]) -> Values {
    Values::Texts(cells.iter().map(|t| t.map(Arc::from)).collect())
}

fn table(store: &Store, path: &str) -> StoredRows {
    match open(store, path).expect("opens") {
        OpenDataset::Table(rows) => *rows,
        OpenDataset::Grid(_) => panic!("a grid"),
    }
}

fn grid(store: &Store, path: &str) -> Vec<StoredCells> {
    match open(store, path).expect("opens") {
        OpenDataset::Grid(quantities) => quantities,
        OpenDataset::Table(_) => panic!("a table"),
    }
}

/// Every row of `table`.
fn page(table: &StoredRows) -> Page {
    table.rows(&table.columns().places(), table.all_rows()).expect("rows")
}

/// The cells of column `at`, as text: NaN is like NaN there, and unlike every number.
fn shown(page: &Page, at: u32) -> String {
    format!("{:?}", page.column(ColumnIndex::new(at)).expect("the column"))
}

/// The rows the value at `path` says it has.
fn stated(store: &Store, path: &str) -> Option<u64> {
    match described(&store.path_value(path).expect("a value")) {
        DatasetOwned::Table(t) => t.rows,
        other => panic!("no table: {other:?}"),
    }
}

fn described(value: &PathValueOwned) -> DatasetOwned {
    let eventfull_core::PathContentOwned::Typed(item) = &value.content else {
        panic!("no typed value: {value:?}")
    };
    DatasetOwned::from_item(item).expect("a dataset")
}

fn runs(store: &Store) -> BTreeSet<RunId> {
    store.project().state().runs.keys().copied().collect()
}

/// A closed run that defines `clock` and nothing else.
fn define(store: &Store, clock: &Clock, nonce: u64) -> RunId {
    let mut run = store.begin_run(&record(), RunOptions { nonce, ..RunOptions::deterministic() }).expect("a run");
    let clock = run.add_clock(clock).expect("a clock");
    // the file keeps a clock with a track on it
    let acts = crate::read::track(1, clock, "acts", ww_tape::ItemsOwned::RawBytes);
    run.add_events_track(&acts).expect("a track");
    run.close(CloseAs::Closed).expect("closed");
    run.id()
}

pub(crate) fn device() -> Clock {
    Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "device".into()).expect("a clock")
}

/// Every type numbers are stored as, with the least and the greatest that fits, and cells missing at the start, in the
/// middle and at the end. The numbers of 64 bits are the ones nearest to their type's ends that an `f64` holds.
#[test]
fn every_number_type_keeps_its_numbers_and_its_missing_cells() {
    let two = |e: i32| 2f64.powi(e);
    let ends = [
        (Element::I8, -128.0, 127.0),
        (Element::I16, -32_768.0, 32_767.0),
        (Element::I32, -two(31), two(31) - 1.0),
        (Element::I64, -two(63), two(63) - 1024.0),
        (Element::U8, 0.0, 255.0),
        (Element::U16, 0.0, 65_535.0),
        (Element::U32, 0.0, two(32) - 1.0),
        (Element::U64, 0.0, two(64) - 2048.0),
        (Element::F32, -f64::from(f32::MAX), f64::from(f32::MIN_POSITIVE)),
        (Element::F64, f64::MIN, f64::INFINITY),
    ];
    let cells = |least: f64, most: f64| [NAN, least, most, NAN, NAN, 1.0, NAN];
    let root = tempfile::tempdir().expect("scratch");
    {
        let store = store(root.path());
        let columns = ends.iter().map(|(element, ..)| stored_as(&format!("{element:?}"), *element)).collect();
        let mut writer = create(&store, PATH, columns);
        let block = |rows: Range<usize>| ends.iter().map(|(_, least, most)| numbers(&cells(*least, *most)[rows.clone()])).collect();
        // the second block begins with a missing cell, over the last number of the first
        assert_eq!(writer.append(block(0..3)), Ok(RowCount::new(3)));
        assert_eq!(writer.append(block(3..7)), Ok(RowCount::new(7)));
        writer.finish().expect("whole");
    }
    let store = store(root.path());
    let table = table(&store, PATH);
    assert_eq!((table.row_count(), table.state()), (RowCount::new(7), TableState::Finished));
    let page = page(&table);
    for (at, (element, least, most)) in (0..).zip(&ends) {
        let kind = &table.columns().get(ColumnIndex::new(at)).expect("the column").kind;
        assert_eq!(kind, &ColumnKind::Number { stored: *element });
        assert_eq!(shown(&page, at), format!("{:?}", numbers(&cells(*least, *most))), "{element:?}");
    }
}

/// Texts, choices, dates and times, a missing cell in each, and what the table says of itself.
#[test]
fn texts_choices_dates_and_times_keep_their_missing_cells() {
    let root = tempfile::tempdir().expect("scratch");
    let choices: Arc<[Arc<str>]> = Arc::from([Arc::from("pass"), Arc::from("fail")]);
    let columns = vec![
        Column::label("board"),
        Column::new("verdict", ColumnKind::Choice(choices)),
        Column::new("tested", ColumnKind::Date),
        Column::new("moment", ColumnKind::Time(DEVICE)),
        Column::number("gain", "dB"),
    ];
    let cells = vec![
        texts(&[Some("B1"), Some(""), None, Some("µ")]),
        texts(&[Some("fail"), None, Some("pass"), Some("fail")]),
        Values::Dates(vec![
            None,
            Some(Date::from_raw(-1)),
            Some(Date::from_raw(1_700_000_000_000_000_000)),
            None,
        ]),
        Values::Times(vec![Some(Tick(5)), Some(Tick(-5)), None, Some(Tick(i64::MAX))]),
        numbers(&[0.5, -3.0, 2.0, 1.0]),
    ];
    {
        let store = store(root.path());
        define(&store, &device(), 900);
        let mut writer = create(&store, PATH, columns.clone());
        writer.append(cells.clone()).expect("rows");
        writer.finish().expect("whole");
    }
    let store = store(root.path());
    let table = table(&store, PATH);
    assert_eq!(table.columns(), &Columns::new(columns).expect("columns"), "names, kinds, units and roles");
    assert_eq!(table.conditions(), &conditions());
    assert_eq!(table.description().note, "after the repair");
    let page = page(&table);
    for (at, cells) in (0..).zip(&cells) {
        assert_eq!(page.column(ColumnIndex::new(at)), Some(cells));
    }
}

/// The same rows one at a time, and in blocks of any length, are the same table.
#[test]
fn rows_and_blocks_give_the_same_table() {
    const LEN: usize = 700;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let columns = || {
        vec![
            Column::number("gain", "dB"),
            stored_as("count", Element::U16),
            Column::label("board"),
        ]
    };
    let gain: Vec<f64> = (0..LEN).map(|i| if i % 7 == 3 { NAN } else { i as f64 / 8.0 }).collect();
    let count: Vec<f64> = (0..LEN).map(|i| if i % 5 < 2 { NAN } else { i as f64 }).collect();
    let names: Vec<Option<Arc<str>>> = (0..LEN).map(|i| (i % 3 > 0).then(|| Arc::from(format!("B{i}")))).collect();
    let block = |rows: Range<usize>| {
        vec![
            numbers(&gain[rows.clone()]),
            numbers(&count[rows.clone()]),
            Values::Texts(names[rows].to_vec()),
        ]
    };
    for (path, len) in [("data/rows", 1), ("data/blocks", 64), ("data/whole", LEN)] {
        let mut writer = create(&store, path, columns());
        for from in (0..LEN).step_by(len) {
            let to = (from + len).min(LEN);
            assert_eq!(writer.append(block(from..to)), Ok(RowCount::new(to as u64)));
        }
        // no rows are no change
        assert_eq!(writer.append(block(0..0)), Ok(RowCount::new(LEN as u64)));
        assert_eq!(writer.rows(), RowCount::new(LEN as u64));
        writer.finish().expect("whole");
        let page = page(&table(&store, path));
        assert_eq!(page.len(), LEN);
        for (at, cells) in (0..).zip(block(0..LEN)) {
            assert_eq!(shown(&page, at), format!("{cells:?}"), "{path}");
        }
    }
}

/// A block with a cell that does not fit is refused whole: the rows before and after it are the table.
#[test]
fn a_block_that_does_not_fit_leaves_no_cell() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let choices: Arc<[Arc<str>]> = Arc::from([Arc::from("pass")]);
    let columns = vec![
        Column::number("gain", "dB"),
        stored_as("count", Element::U8),
        stored_as("level", Element::F32),
        Column::new("verdict", ColumnKind::Choice(choices)),
        Column::label("board"),
    ];
    let row = |gain: &[f64], count: &[f64], level: &[f64], verdict: &str, board: &str| {
        let each = |text: &str| Values::Texts(vec![Some(Arc::from(text)); 2]);
        vec![numbers(gain), numbers(count), numbers(level), each(verdict), each(board)]
    };
    let good = || row(&[1.0, 2.0], &[3.0, NAN], &[0.5, 0.25], "pass", "B1");
    let mut writer = create(&store, PATH, columns);
    writer.append(good()).expect("rows");

    let refused = |e: Result<RowCount, DatasetError>| match e {
        Err(DatasetError::Write(WriteError::Cell { column, row, .. })) => (column, row.get()),
        other => panic!("no refused cell: {other:?}"),
    };
    let lengths = writer.append(row(&[1.0], &[3.0, 4.0], &[0.5, 0.5], "pass", "B1"));
    assert!(matches!(lengths, Err(DatasetError::Lengths { .. })), "{lengths:?}");
    assert!(writer.append(vec![numbers(&[1.0])]).is_err(), "too few columns");
    let mut kinds = good();
    kinds.swap(0, 4);
    assert!(writer.append(kinds).is_err(), "texts as numbers");
    assert!(
        writer.append(row(&[1.0, 2.0], &[3.0, 4.0], &[0.5, 0.5], "maybe", "B1")).is_err(),
        "no choice of the list"
    );
    for count in [256.0, -1.0, 0.5, f64::INFINITY] {
        let e = writer.append(row(&[1.0, 2.0], &[3.0, count], &[0.5, 0.5], "pass", "B1"));
        assert_eq!(refused(e), ("count".to_owned(), 3), "{count}");
    }
    assert_eq!(
        refused(writer.append(row(&[1.0, 2.0], &[3.0, 4.0], &[1e300, 0.5], "pass", "B1"))),
        ("level".to_owned(), 2)
    );
    let long = "x".repeat(TEXT_BYTES_MAX + 1);
    assert_eq!(
        refused(writer.append(row(&[1.0, 2.0], &[3.0, 4.0], &[0.5, 0.5], "pass", &long))),
        ("board".to_owned(), 2)
    );

    assert_eq!(writer.append(good()), Ok(RowCount::new(4)));
    writer.finish().expect("whole");
    let page = page(&table(&store, PATH));
    assert_eq!(shown(&page, 0), format!("{:?}", numbers(&[1.0, 2.0, 1.0, 2.0])));
    assert_eq!(shown(&page, 1), format!("{:?}", numbers(&[3.0, NAN, 3.0, NAN])));
    assert_eq!(page.column(ColumnIndex::new(4)), Some(&texts(&[Some("B1"); 4])));
}

/// The project cut at every block, as a kill leaves it: it opens, the rows flushed before are there, and each row that is
/// counted has all its cells.
#[test]
fn a_kill_leaves_the_rows_until_then() {
    const FLUSHED: [usize; 2] = [100, 250];
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(
        &store,
        PATH,
        vec![
            Column::label("board"),
            Column::number("gain", "dB"),
            stored_as("count", Element::I32),
        ],
    );
    let name = |i: usize| Some(Arc::from(format!("B{i}")));
    let block = |rows: Range<usize>| {
        let gain: Vec<f64> = rows.clone().map(|i| i as f64 / 4.0).collect();
        let count: Vec<f64> = rows.clone().map(|i| i as f64).collect();
        vec![
            Values::Texts(rows.map(name).collect()),
            Values::Numbers(gain),
            Values::Numbers(count),
        ]
    };
    let file = root.path().join("p.wwt");
    // the bytes of the file once so many rows were said to be durable
    let mut durable = vec![(std::fs::read(&file).expect("the file").len(), 0)];
    let mut rows = 0;
    for to in FLUSHED {
        writer.append(block(rows..to)).expect("rows");
        writer.flush().expect("on disk");
        durable.push((std::fs::read(&file).expect("the file").len(), to));
        rows = to;
    }
    // in memory only
    writer.append(block(rows..rows + 5)).expect("rows");
    let bytes = std::fs::read(&file).expect("the file");
    drop(writer);

    let mut seen = BTreeSet::new();
    let mut end = 0;
    while let Some(len) = bytes.get(end..).and_then(|b| ww_tape::block_len(b).ok()) {
        end += len;
        let Some(kept) = bytes.get(..end) else { break };
        let promised = durable.iter().filter(|(bytes, _)| *bytes <= end).map(|(_, rows)| *rows).max();
        let cut = tempfile::tempdir().expect("scratch");
        std::fs::write(cut.path().join("p.wwt"), kept).expect("cut");
        let Ok(store) = Store::open(&cut.path().join("p.wwt"), StoreOptions::deterministic()) else {
            assert_eq!(promised, None, "a project that was there opens: cut at {end}");
            continue;
        };
        if store.path_value(PATH).is_none() {
            assert_eq!(promised, None, "a table that was there is listed: cut at {end}");
            continue;
        }
        let table = table(&store, PATH);
        assert_eq!(table.state(), TableState::EndedEarly, "cut at {end}");
        assert_eq!(stated(&store, PATH), None);
        let rows = table.row_count().get() as usize;
        assert!(rows >= promised.unwrap_or(0), "{rows} rows, {promised:?} were said durable: cut at {end}");
        let page = page(&table);
        for (at, cells) in (0..).zip(block(0..rows)) {
            assert_eq!(shown(&page, at), format!("{cells:?}"), "cut at {end}");
        }
        seen.insert(rows);
    }
    assert!(
        seen.is_superset(&BTreeSet::from([0, 100, 250])),
        "cut before, between and after the flushes: {seen:?}"
    );
}

/// A long block without a flush, with texts missing here and there: chunks of texts and of numbers fill at other rows, and
/// yet no row is there without its text, wherever the file is cut, while it is written and while it is finished.
#[test]
fn a_kill_between_two_chunks_leaves_no_row_without_its_text() {
    /// More than a chunk of `f64` holds
    const LEN: usize = 140_000;
    /// The rows looked at before the last: more than a chunk of texts holds
    const TAIL: usize = 5000;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let text = |i: usize| (i % 1000 != 7).then(|| Arc::<str>::from("B"));
    let mut writer = create(&store, PATH, vec![Column::number("gain", "dB"), Column::label("board")]);
    let gain = (0..LEN).map(|i| i as f64).collect();
    let rows = writer.append(vec![Values::Numbers(gain), Values::Texts((0..LEN).map(text).collect())]);
    assert_eq!(rows, Ok(RowCount::new(LEN as u64)));
    writer.finish().expect("whole");
    let bytes = std::fs::read(root.path().join("p.wwt")).expect("the file");

    let mut seen = BTreeSet::new();
    let mut end = 0;
    while let Some(len) = bytes.get(end..).and_then(|b| ww_tape::block_len(b).ok()) {
        end += len;
        let Some(kept) = bytes.get(..end) else { break };
        let cut = tempfile::tempdir().expect("scratch");
        std::fs::write(cut.path().join("p.wwt"), kept).expect("cut");
        let Ok(store) = Store::open(&cut.path().join("p.wwt"), StoreOptions::deterministic()) else {
            continue;
        };
        if store.path_value(PATH).is_none() {
            continue;
        }
        let table = table(&store, PATH);
        let rows = table.row_count().get() as usize;
        let from = rows.saturating_sub(TAIL);
        let page = table
            .rows(&table.columns().places(), RowIndex::new(from as u64)..RowIndex::new(rows as u64))
            .expect("rows");
        let texts = Values::Texts((from..rows).map(text).collect());
        assert!(
            page.column(ColumnIndex::new(1)) == Some(&texts),
            "a row without its text among {rows}: cut at {end}"
        );
        seen.insert(rows);
    }
    assert!(
        seen.contains(&LEN) && seen.iter().any(|rows| (1..LEN).contains(rows)),
        "cut between two chunks: {seen:?}"
    );
}

/// Rows at the end that no cell stands for have a limit in a table without numbers: what is finished opens again.
#[test]
fn a_table_of_missing_cells_has_a_limit() {
    const MAX: usize = 1 << 20;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, vec![Column::label("board")]);
    writer.append(vec![texts(&[Some("B1"), None])]).expect("rows");
    let refused = writer.append(vec![Values::Texts(vec![None; MAX])]);
    let (rows, max) = (RowCount::new(MAX as u64 + 1), RowCount::new(MAX as u64));
    assert_eq!(refused, Err(DatasetError::Write(WriteError::NoCells { rows, max })));
    writer.append(vec![Values::Texts(vec![None; MAX - 1])]).expect("as many as there may be");
    writer.finish().expect("whole");
    let table = table(&store, PATH);
    assert_eq!((table.row_count(), table.state()), (RowCount::new(MAX as u64 + 1), TableState::Finished));
}

/// The table is listed from its creation on, grows, and is whole once it is finished.
#[test]
fn a_table_is_listed_while_it_is_written() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    let run = writer.run();
    assert_eq!(stated(&store, PATH), None);
    assert_eq!(store.path_value(PATH).expect("a value").runs, [run]);
    let growing = table(&store, PATH);
    assert_eq!((growing.row_count(), growing.state()), (RowCount::new(0), TableState::Growing));
    writer.append(vec![numbers(&[1.0, 2.0])]).expect("rows");
    assert_eq!(growing.refresh(&store), Ok(TableState::Growing));
    assert_eq!(shown(&page(&growing), 0), format!("{:?}", numbers(&[1.0, 2.0])));

    let entry = writer.finish().expect("whole");
    assert_eq!(store.path_versions(PATH).last().map(|v| v.by.at), Some(entry));
    assert_eq!(stated(&store, PATH), Some(2));
    assert_eq!(growing.refresh(&store), Ok(TableState::Finished));
    let state = store.project().state();
    assert!(state.runs[&run].is_closed() && !state.runs[&run].ended_aborted());
}

/// A writer that goes leaves its rows, and the table says that it ended early: in this process at once, and after an
/// open.
#[test]
fn a_writer_that_goes_leaves_a_table_that_ended_early() {
    let root = tempfile::tempdir().expect("scratch");
    {
        let store = store(root.path());
        let mut writer = create(&store, PATH, gain());
        writer.append(vec![numbers(&[1.0, NAN, 3.0])]).expect("rows");
        let run = writer.run();
        drop(writer);
        let left = table(&store, PATH);
        assert_eq!((left.row_count(), left.state()), (RowCount::new(3), TableState::EndedEarly));
        assert!(store.project().state().runs[&run].ended_aborted());
    }
    let store = store(root.path());
    let left = table(&store, PATH);
    assert_eq!((left.row_count(), left.state()), (RowCount::new(3), TableState::EndedEarly));
    assert_eq!(shown(&page(&left), 0), format!("{:?}", numbers(&[1.0, NAN, 3.0])));
    assert_eq!(stated(&store, PATH), None);
}

/// One writer a path: a second is told so and leaves nothing, not even a run. The path is free once the first is done or
/// gone.
#[test]
fn a_second_writer_of_a_path_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut first = create(&store, PATH, gain());
    first.append(vec![numbers(&[1.0])]).expect("a row");
    let before = (runs(&store), store.path_versions(PATH).len());
    let writing = Err(DatasetError::Write(WriteError::Writing { path: PATH.into() }));
    assert_eq!(TableWriter::create(&store, new_table(PATH, gain())).map(|w| w.run()), writing);
    let asked = write_grid(&store, new_grid(PATH, small_axes()), |_, _| panic!("no cell is asked for"));
    assert_eq!(asked.map(|_| RunId { record: [0; 16], nonce: 0 }), writing);
    assert_eq!((runs(&store), store.path_versions(PATH).len()), before);
    // beside it: an equal record gives a run of its own
    let other = create(&store, "data/bench/other", gain());
    assert_ne!(other.run(), first.run());
    drop(other);

    first.finish().expect("the first is not disturbed");
    let mut second = create(&store, PATH, gain());
    second.append(vec![numbers(&[2.0, 3.0])]).expect("rows");
    drop(second);
    let third = create(&store, PATH, gain());
    third.finish().expect("whole");
    assert_eq!(table(&store, PATH).row_count(), RowCount::new(0));
}

/// The value at the path names the run of a time column's clock beside its own: neither is deleted under the table.
#[test]
fn a_table_keeps_the_run_of_its_clock() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let recording = define(&store, &device(), 900);
    let place = ClockKey(0x91);
    define(&store, &Clock::places(place, "steps".into()), 901);
    let times = |clock| {
        vec![
            Column::new("moment", ColumnKind::Time(clock)),
            Column::new("until", ColumnKind::Time(clock)),
        ]
    };
    let mut writer = create(&store, PATH, times(DEVICE));
    writer.append(vec![Values::Times(vec![Some(Tick(7))]), Values::Times(vec![None])]).expect("a row");
    let run = writer.run();
    writer.finish().expect("whole");
    assert_eq!(store.path_value(PATH).expect("a value").runs, [run, recording]);
    for kept in [run, recording] {
        store.delete_run(kept).expect_err("a path names it");
    }

    let before = runs(&store);
    // one that no run defines, and one that counts places
    for clock in [ClockKey(0x77), place] {
        let e = TableWriter::create(&store, new_table("data/other", times(clock))).map(|w| w.run());
        let Err(DatasetError::Write(WriteError::Clock { column, .. })) = e else {
            panic!("{e:?}")
        };
        assert_eq!(column, "moment");
    }
    assert_eq!(runs(&store), before);
}

/// Creating and finishing are two steps for undo.
#[test]
fn an_undo_takes_back_the_finish_and_then_the_table() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0])]).expect("a row");
    writer.finish().expect("whole");
    store.undo().expect("undone");
    assert_eq!(stated(&store, PATH), None);
    assert_eq!(table(&store, PATH).state(), TableState::EndedEarly);
    store.undo().expect("undone");
    assert_eq!(store.path_value(PATH), None);
}

/// A table moved while it is written is finished where it is now; one that was removed is not put back.
#[test]
fn a_table_is_finished_where_it_was_moved_to() {
    const MOVED: &str = "data/bench/moved";
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0])]).expect("a row");
    let value = store.path_value(PATH).expect("a value");
    let remove = |path: &str| PathEditOwned::Remove(RemovePathOwned { path: path.into() });
    let put = PutPathOwned { path: MOVED.into(), value, moved_from: Some(PATH.into()) };
    store.edit_paths(vec![remove(PATH), PathEditOwned::Put(put)]).expect("moved");
    writer.finish().expect("whole");
    assert_eq!(store.path_value(PATH), None);
    assert_eq!(stated(&store, MOVED), Some(1));

    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0])]).expect("a row");
    let run = writer.run();
    store.edit_paths(vec![remove(PATH)]).expect("removed");
    let gone = Err(DatasetError::Write(WriteError::Gone { path: PATH.into() }));
    assert_eq!(writer.finish().map(|_| ()), gone);
    assert_eq!(store.path_value(PATH), None);
    assert!(store.project().state().runs[&run].is_closed(), "its rows are kept");
}

/// What a person changed while the table was written is there after it is whole.
#[test]
fn a_note_changed_while_a_table_is_written_stays() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0])]).expect("a row");
    let mut value = store.path_value(PATH).expect("a value");
    let PathContentOwned::Typed(item) = &mut value.content else {
        panic!("a dataset")
    };
    let DatasetOwned::Table(mut table) = DatasetOwned::from_item(item).expect("read") else {
        panic!("a table")
    };
    table.note = "the probe was loose".into();
    *item = DatasetOwned::Table(table).to_item().expect("written");
    store
        .edit_paths(vec![PathEditOwned::Put(PutPathOwned { path: PATH.into(), value, moved_from: None })])
        .expect("noted");
    writer.finish().expect("whole");
    let OpenDataset::Table(rows) = open(&store, PATH).expect("opens") else {
        panic!("a table")
    };
    assert_eq!((rows.description().note.as_str(), rows.description().rows), ("the probe was loose", Some(1)));
}

#[test]
fn a_path_in_use_is_refused_without_replace_and_nothing_changes() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    create(&store, PATH, gain()).finish().expect("whole");
    let (before, runs_before) = (store.path_value(PATH), runs(&store).len());
    let taken = DatasetError::Write(WriteError::Taken { path: PATH.into() });
    let new = NewTable { replace: false, ..new_table(PATH, gain()) };
    assert_eq!(TableWriter::create(&store, new).map(|w| w.run()), Err(taken.clone()));
    let new = NewGrid { replace: false, ..new_grid(PATH, small_axes()) };
    assert_eq!(write_grid(&store, new, |_, _| panic!("no cell is asked for")), Err(taken));
    assert_eq!((store.path_value(PATH), runs(&store).len()), (before, runs_before));
}

fn draft(store: &Store, path: &str, cells: &[f64]) -> WholeTable {
    let mut draft = TableDraft::begin(store, NewTable { replace: false, ..new_table(path, gain()) }).expect("a draft");
    draft.append(vec![numbers(cells)]).expect("rows");
    assert_eq!(store.path_value(path), None, "it is listed nowhere");
    draft.whole("read whole".into()).expect("whole")
}

fn is_hidden(store: &Store, run: RunId) -> bool {
    store.project().state().runs[&run].hidden
}

#[test]
fn drafts_are_listed_together_by_one_entry_or_hidden() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let (a, b) = (draft(&store, "data/a", &[1.0, 2.0]), draft(&store, "data/b", &[3.0]));
    let run = a.run();
    assert!(list_tables(vec![a, b]).expect("listed").is_some());
    assert_eq!((stated(&store, "data/a"), stated(&store, "data/b")), (Some(2), Some(1)));
    assert!(!is_hidden(&store, run));

    // one path that is taken by now keeps the other off the list too
    let (c, d) = (draft(&store, "data/c", &[1.0]), draft(&store, "data/d", &[1.0]));
    let hidden = [c.run(), d.run()];
    create(&store, "data/d", gain()).finish().expect("whole");
    let taken = DatasetError::Write(WriteError::Taken { path: "data/d".into() });
    assert_eq!(list_tables(vec![c, d]), Err(taken));
    assert_eq!(store.path_value("data/c"), None);
    assert!(hidden.iter().all(|run| is_hidden(&store, *run)));

    // two of one path, a draft that was given up, and none at all
    let (e, f) = (draft(&store, "data/e", &[1.0]), draft(&store, "data/e", &[1.0]));
    assert!(list_tables(vec![e, f]).is_err());
    let given_up = TableDraft::begin(&store, new_table("data/g", gain())).expect("a draft");
    let run = given_up.run();
    drop(given_up);
    assert!(is_hidden(&store, run));
    assert_eq!(store.path_value("data/g"), None);
    assert_eq!(list_tables(Vec::new()), Ok(None));
}

/// What a kill left before its import was listed is told at the next open: the file is cut before the entry that lists it.
#[test]
fn a_draft_that_a_kill_left_is_told_at_the_next_open() {
    let root = tempfile::tempdir().expect("scratch");
    let (listed, left) = {
        let store = store(root.path());
        let mut writer = create(&store, PATH, gain());
        writer.append(vec![numbers(&[1.0])]).expect("rows");
        let listed = writer.run();
        writer.finish().expect("whole");
        let mut draft = TableDraft::begin(&store, new_table("data/a", gain())).expect("a draft");
        draft.append(vec![numbers(&[1.0, 2.0])]).expect("rows");
        let left = draft.run();
        assert_eq!(unlisted_runs(&store), Ok(Vec::new()), "it is written");
        let whole = draft.whole(String::new()).expect("whole");
        // the file as a kill leaves it here
        std::fs::copy(root.path().join("p.wwt"), root.path().join("killed.wwt")).expect("copied");
        assert_eq!(unlisted_runs(&store), Ok(Vec::new()), "it is held here still");
        drop(whole);
        assert_eq!(unlisted_runs(&store), Ok(Vec::new()), "one given up is hidden");
        (listed, left)
    };
    let store = Store::open(&root.path().join("killed.wwt"), StoreOptions::deterministic()).expect("open");
    assert_eq!(unlisted_runs(&store), Ok(vec![left]));
    assert!(!is_hidden(&store, listed));
    store.delete_run(left).expect("hidden");
    assert_eq!(unlisted_runs(&store), Ok(Vec::new()));
}

/// What a draft that is given up leaves is no edit of a person: their undo takes back their own.
#[test]
fn an_undo_after_a_draft_was_given_up_takes_back_the_edit_before() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0])]).expect("rows");
    writer.finish().expect("whole");
    let given_up = draft(&store, "data/a", &[1.0]);
    let run = given_up.run();
    drop(given_up);
    store.undo().expect("undone");
    assert!(is_hidden(&store, run), "it stays hidden");
    assert_eq!(stated(&store, PATH), None, "the finish is taken back");
}

/// A table put in the place of another leaves it one undo away, and among the older versions of the path.
#[test]
fn a_replaced_table_comes_back_by_one_undo() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, gain());
    writer.append(vec![numbers(&[1.0, 2.0])]).expect("rows");
    writer.finish().expect("whole");
    let before = store.path_value(PATH);
    let mut draft = TableDraft::begin(&store, NewTable { replace: true, ..new_table(PATH, gain()) }).expect("a draft");
    draft.append(vec![numbers(&[7.0])]).expect("rows");
    list_tables(vec![draft.whole(String::new()).expect("whole")]).expect("listed");
    assert_eq!(stated(&store, PATH), Some(1));

    let older = store.path_versions(PATH);
    let kept = older.iter().find(|v| v.value == before).expect("among the older versions");
    match open_version(&store, kept.value.as_ref().expect("a value")).expect("it reads") {
        OpenDataset::Table(table) => assert_eq!(table.row_count(), RowCount::new(2)),
        OpenDataset::Grid(_) => panic!("a grid"),
    }
    store.undo().expect("one undo");
    assert_eq!(store.path_value(PATH), before);
    assert_eq!(table(&store, PATH).row_count(), RowCount::new(2));
}

/// What a project does not take is refused before a run is begun.
#[test]
fn a_table_that_no_project_keeps_leaves_no_run() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let refused = |new: NewTable| match TableWriter::create(&store, new).map(|w| w.run()) {
        Err(DatasetError::Write(e)) => e,
        other => panic!("not refused: {other:?}"),
    };
    for path in ["files/sweep", "data", "data//sweep", "sweep", ""] {
        assert!(matches!(refused(new_table(path, gain())), WriteError::Path { .. }), "{path:?}");
    }
    let note = "x".repeat(NOTE_BYTES_MAX + 1);
    assert!(matches!(refused(NewTable { note, ..new_table(PATH, gain()) }), WriteError::TooLong { .. }));
    // a list of choices longer than a path's value
    let choices: Arc<[Arc<str>]> = (0..1 << 15).map(|i| Arc::from(format!("choice {i}"))).collect();
    let wide = vec![Column::new("verdict", ColumnKind::Choice(choices))];
    assert!(matches!(refused(new_table(PATH, wide)), WriteError::TooLong { .. }));
    assert!(runs(&store).is_empty());
    assert_eq!(store.path_value(PATH), None);
}

fn quantity(name: &str, unit: &str, parts: Parts) -> (Quantity, Parts) {
    (Quantity { name: name.into(), unit: Unit::from(unit) }, parts)
}

fn new_grid(path: &str, axes: Vec<Axis>) -> NewGrid {
    NewGrid {
        path: path.into(),
        replace: true,
        axes,
        quantities: vec![quantity("efficiency", "%", Parts::One), quantity("gain", "", Parts::Complex)],
        conditions: conditions(),
        note: String::new(),
        by: BY,
        record: record(),
    }
}

fn small_axes() -> Vec<Axis> {
    vec![
        Axis::regular("input", "V", 1.0, 1.0, 2).expect("an axis"),
        Axis::regular("load", "A", 0.0, 0.5, 3).expect("an axis"),
    ]
}

/// The number of a cell of a test's grid, told apart by its place; some are missing.
fn number(at: &[u32]) -> f64 {
    let n = at.iter().fold(0u64, |n, place| n * 1000 + u64::from(*place));
    if n % 11 == 5 { NAN } else { n as f64 }
}

/// The places of the cells of `cells`, the last axis fastest.
fn places(cells: &CellBox, axes: usize) -> Vec<Vec<u32>> {
    let mut all = vec![Vec::new()];
    for axis in 0..axes {
        let range = cells.at(axis).expect("a range of each axis");
        let longer = all
            .iter()
            .flat_map(|at: &Vec<u32>| (range.start.get()..range.end.get()).map(|place| at.iter().copied().chain([place]).collect()));
        all = longer.collect();
    }
    all
}

/// A grid of more cells than a tile: written box by box, each cell asked for once, and read back from the file.
#[test]
fn a_grid_is_written_by_tiles_and_reads_back() {
    /// What memory holds of the grid at once
    const BOX_CELLS_MAX: u64 = 1 << 16;
    let root = tempfile::tempdir().expect("scratch");
    let axes = vec![
        Axis::regular("input", "V", 0.3, 0.1, 5).expect("an axis"),
        Axis::regular("load", "A", -1.0, 0.25, 130).expect("an axis"),
        Axis::regular("frequency", "Hz", 1e9, 1e6, 301).expect("an axis"),
    ];
    let count = CellBox::all(&axes).count().get();
    assert!(count > 2 * BOX_CELLS_MAX);
    {
        let store = store(root.path());
        let mut asked = [BTreeSet::new(), BTreeSet::new()];
        let written = write_grid(&store, new_grid(PATH, axes.clone()), |quantity, cells| {
            assert!(cells.count().get() <= BOX_CELLS_MAX);
            let places = places(cells, 3);
            for at in &places {
                assert!(asked[quantity].insert(at.clone()), "{at:?} twice");
            }
            Ok(match quantity {
                0 => places.iter().map(|at| number(at)).collect(),
                _ => places.iter().flat_map(|at| [number(at), -number(at)]).collect(),
            })
        });
        let entry = written.expect("written");
        assert_eq!(asked.map(|places| places.len() as u64), [count; 2]);
        assert_eq!(store.path_versions(PATH).iter().map(|v| v.by.at).collect::<Vec<_>>(), [entry], "one entry");
    }
    let store = store(root.path());
    let quantities = grid(&store, PATH);
    let [efficiency, gain] = &quantities[..] else {
        panic!("two quantities")
    };
    assert_eq!((efficiency.quantity().name.as_str(), efficiency.quantity().unit.symbol()), ("efficiency", "%"));
    assert_eq!((efficiency.parts(), gain.parts()), (Parts::One, Parts::Complex));
    assert_eq!(efficiency.conditions(), &conditions());
    assert_eq!(efficiency.axes(), axes, "each place to the last bit");
    for cells in [CellBox::all(&axes), CellBox::new(vec![1..4, 60..70, 250..301])] {
        let expected: Vec<f64> = places(&cells, 3).iter().map(|at| number(at)).collect();
        let minus: Vec<f64> = expected.iter().map(|v| -v).collect();
        let alike = |read: Vec<f64>, want: &[f64]| {
            read.len() == want.len() && read.iter().zip(want).all(|(a, b)| a == b || (a.is_nan() && b.is_nan()))
        };
        assert!(alike(efficiency.cells(&cells, ReadPart::First).expect("cells"), &expected));
        assert!(alike(gain.cells(&cells, ReadPart::First).expect("cells"), &expected));
        assert!(alike(gain.cells(&cells, ReadPart::Imaginary).expect("cells"), &minus));
    }
}

/// Listed places are kept to the last bit where one scale holds them, and to a billionth over many decades.
#[test]
fn the_places_of_an_axis_are_kept() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let written = |places: &[f64]| {
        let axes = vec![Axis::listed("load", "A", places).expect("an axis")];
        let new = NewGrid {
            quantities: vec![quantity("loss", "W", Parts::One)],
            ..new_grid(PATH, axes)
        };
        write_grid(&store, new, |_, cells| Ok(vec![1.0; cells.count().get() as usize])).expect("written");
        let quantities = grid(&store, PATH);
        let axis = &quantities[0].axes()[0];
        (0..axis.count()).map(|at| axis.at(at.into()).expect("a place")).collect::<Vec<_>>()
    };
    let exact: [&[f64]; 5] = [
        &[0.1, 0.2, 0.3, 0.7],
        &[5.0, 1.5, -2.25],
        &[1e-9, 2.2e-6, 0.047],
        &[2f64.powi(-40), 2f64.powi(-39), 3.0 * 2f64.powi(-39)],
        &[1e15, 2e15],
    ];
    for places in exact {
        assert_eq!(written(places), places);
    }
    let decades: Vec<f64> = (0..90).map(|i| 10f64.powf(f64::from(i) / 10.0)).collect();
    for (read, place) in written(&decades).iter().zip(&decades) {
        assert!((read - place).abs() <= place * 1e-9, "{read} for {place}");
    }
}

/// A grid that is not written leaves the path as it was, with an error that says why.
#[test]
fn a_grid_that_fails_leaves_the_path_as_it_was() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let whole = |_: usize, cells: &CellBox| Ok(vec![1.0; 2 * cells.count().get() as usize]);
    let complex = |axes| NewGrid {
        quantities: vec![quantity("gain", "", Parts::Complex)],
        ..new_grid(PATH, axes)
    };
    write_grid(&store, complex(small_axes()), whole).expect("written");
    let before = store.path_value(PATH);

    let stopped = DatasetError::Damaged("the source stopped".into());
    let e = write_grid(&store, new_grid(PATH, small_axes()), |quantity, cells| match quantity {
        0 => Ok(vec![1.0; cells.count().get() as usize]),
        _ => Err(stopped.clone()),
    });
    assert_eq!(e, Err(stopped.clone()), "the error of the cells as it is");
    let state = store.project().state();
    assert!(state.runs.values().all(|run| run.is_closed()), "its run is no open one");
    // one number a cell where there are two
    write_grid(&store, complex(small_axes()), |_, cells| Ok(vec![1.0; cells.count().get() as usize])).expect_err("too few numbers");

    let begun = runs(&store);
    let refused = |new: NewGrid| write_grid(&store, new, |_, _| panic!("no cell is asked for")).expect_err("refused");
    let axis = |name: &str, count| Axis::regular(name, "", 0.0, 1.0, count).expect("an axis");
    assert!(matches!(refused(complex(Vec::new())), DatasetError::TooWide { has: 0, .. }));
    assert_eq!(refused(complex(vec![axis("x", 2), axis("x", 3)])), DatasetError::Twice("x".into()));
    let max = GRID_CELLS_MAX;
    assert_eq!(
        refused(complex(vec![axis("x", 1 << 16), axis("y", (1 << 16) + 1)])),
        DatasetError::TooMany { asked: CellCount::new((1 << 32) + (1 << 16)), max }
    );
    assert!(matches!(refused(complex(vec![axis(&"x".repeat(65), 2)])), DatasetError::Axis { .. }));
    let far = Axis::listed("x", "", &[1e-300, 1e300]).expect("an axis");
    assert!(matches!(refused(complex(vec![far])), DatasetError::Axis { .. }));
    let nothing = NewGrid { quantities: Vec::new(), ..complex(small_axes()) };
    assert_eq!(refused(nothing), DatasetError::Write(WriteError::NoQuantity));
    let twice = NewGrid {
        quantities: vec![quantity("a", "", Parts::One); 2],
        ..complex(small_axes())
    };
    assert_eq!(refused(twice), DatasetError::Twice("a".into()));
    assert_eq!(runs(&store), begun, "refused before a run is begun");
    assert_eq!(store.path_value(PATH), before);
}

/// The first row of a table is row 0, and a refused cell is told by its row in the table.
#[test]
fn rows_count_from_zero() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let mut writer = create(&store, PATH, vec![stored_as("count", Element::I8)]);
    let refused = writer.append(vec![numbers(&[1000.0])]);
    let Err(DatasetError::Write(WriteError::Cell { row, .. })) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(row, RowIndex::new(0));
}
