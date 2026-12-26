//! Tables and grids read out of a store, from runs written here with the store's own writers ([Writer], [write_grid]).

use std::collections::BTreeSet;
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use eventfull_core::{
    ClockKey, Element, ElementDesc, EventsDef, PathContentOwned, PathEditOwned, PathValueOwned, ProducerOwned, PutPathOwned, RunId,
    RunRecordOwned, TrackId,
};
use eventfull_dataset::stored::{DatasetOwned, StoredGridOwned, StoredKindOwned, StoredTableOwned};
use eventfull_dataset::{
    CellBox, Column, ColumnIndex, ColumnKind, Columns, Condition, Conditions, DatasetError, Date, GridSource, MISSING_FLAG, OpenDataset,
    Parts, PlaceIndex, Quantity, ReadPart, RowCount, RowIndex, StoredCells, StoredRows, TableSource, TableState, Unit, Values, open,
    open_version,
};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    CloseAs, EventsWriter, LiveClock, ReadTimes, RunOptions, SeriesChain, SeriesWriter, Store, StoreOptions, StoreWriter, count_read_times,
};
use eventfull_time::{Clock, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{AxisCoordsOwned, FixedAxisOwned, GridDefOwned, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

const PATH: &str = "data/bench/sweep";
/// The clock of the rows.
const ROWS: ClockKey = ClockKey(0x20);
/// The clock of the column of times.
const DEVICE: ClockKey = ClockKey(0xde);

/// The cells of a column as a test gives them.
#[derive(Clone)]
enum Cells {
    /// NaN is a missing cell
    F64(Vec<f64>),
    /// None is a missing cell
    I32(Vec<Option<i32>>),
    /// The bytes of each cell that is there
    Items(Vec<Option<Vec<u8>>>),
}

impl Cells {
    fn texts(texts: &[Option<&str>]) -> Self {
        Self::Items(texts.iter().map(|t| t.map(|t| t.as_bytes().to_vec())).collect())
    }

    fn ticks(ticks: &[Option<i64>]) -> Self {
        Self::Items(ticks.iter().map(|t| t.map(|t| t.to_le_bytes().to_vec())).collect())
    }

    fn places(places: &[Option<u32>]) -> Self {
        Self::Items(places.iter().map(|p| p.map(|p| p.to_le_bytes().to_vec())).collect())
    }

    fn len(&self) -> usize {
        match self {
            Self::F64(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::Items(v) => v.len(),
        }
    }
}

/// The track of one column.
enum Track {
    Series(SeriesWriter),
    Events(EventsWriter),
}

/// A table being written, as every table is stored: one run with a clock that counts places; a series track for a
/// column of numbers, a sample a row from tick 0; an events track for each other column, an item at the tick of its
/// row, none where the cell is missing. A missing number is NaN, or in a column of whole numbers a sample with
/// [MISSING_FLAG] over the last number that was there.
struct Writer {
    run: StoreWriter,
    tracks: Vec<Track>,
    columns: Vec<(Column, Cells)>,
    table: StoredTableOwned,
    rows: usize,
}

impl Writer {
    fn begin(store: &Store, columns: Vec<(Column, Cells)>) -> Self {
        Self::begin_on(store, columns, &Clock::places(ROWS, "rows".into()))
    }

    fn begin_on(store: &Store, columns: Vec<(Column, Cells)>, clock: &Clock) -> Self {
        // short chunks: a read is to take few of many
        let options = RunOptions {
            chunk_bytes: 1 << 15,
            chunk_items: 1 << 10,
            ..RunOptions::deterministic()
        };
        let mut run = store.begin_run(&record("table"), options).expect("a run");
        let clock = run.add_clock(clock).expect("the clock of the rows");
        let (mut tracks, mut ids) = (Vec::new(), Vec::new());
        for (number, (column, cells)) in (1..).zip(&columns) {
            let items = |element| ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None };
            let def = match (cells, &column.kind) {
                (Cells::F64(_), _) => series(number, clock, &column.name, Element::F64),
                (Cells::I32(_), _) => series(number, clock, &column.name, Element::I32),
                (Cells::Items(_), ColumnKind::Text) => track(number, clock, &column.name, ItemsOwned::RawBytes),
                (Cells::Items(_), ColumnKind::Choice(_)) => track(number, clock, &column.name, items(Element::U32)),
                (Cells::Items(_), _) => track(number, clock, &column.name, items(Element::I64)),
            };
            ids.push(track_def_id(&def));
            tracks.push(match cells {
                Cells::Items(_) => Track::Events(run.add_events_track(&def).expect("an events track")),
                _ => Track::Series(run.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("a series track")),
            });
        }
        let described = Columns::new(columns.iter().map(|(c, _)| c.clone()).collect()).expect("columns");
        let table = StoredTableOwned::new(run.id(), &described, &ids, &conditions()).expect("a table");
        Self { run, tracks, columns, table, rows: 0 }
    }

    /// Writes the rows up to `to`: the items of each, then the numbers.
    fn write_to(&mut self, to: usize) {
        let rows = self.rows..to;
        for (track, (_, cells)) in self.tracks.iter_mut().zip(&self.columns) {
            let (Track::Events(track), Cells::Items(items)) = (track, cells) else {
                continue;
            };
            for (row, item) in items.iter().enumerate().take(rows.end).skip(rows.start) {
                if let Some(bytes) = item {
                    let tick = Tick(i64::try_from(row).expect("few rows"));
                    track.push(tick, tick, 0, bytes).expect("an item");
                }
            }
        }
        for (track, (_, cells)) in self.tracks.iter_mut().zip(&self.columns) {
            let Track::Series(track) = track else { continue };
            match cells {
                Cells::F64(v) => track.push_samples(&v[rows.clone()]).expect("numbers"),
                Cells::I32(v) => {
                    let mut last = v[..rows.start].iter().rev().find_map(|v| *v).unwrap_or(0);
                    for part in v[rows.clone()].chunk_by(|a, b| a.is_some() == b.is_some()) {
                        let samples: Vec<i32> = part.iter().map(|v| v.unwrap_or(last)).collect();
                        let flags = if part[0].is_none() { MISSING_FLAG } else { 0 };
                        track.push_flagged(&samples, flags).expect("whole numbers");
                        last = samples[samples.len() - 1];
                    }
                }
                Cells::Items(_) => {}
            }
        }
        self.rows = to;
    }

    /// Writes every row and closes the run.
    fn finish(mut self) -> StoredTableOwned {
        let rows = self.columns.iter().map(|(_, cells)| cells.len()).max().unwrap_or(0);
        self.write_to(rows);
        self.close()
    }

    fn close(self) -> StoredTableOwned {
        let Self { mut run, tracks, table, .. } = self;
        drop(tracks);
        run.close(CloseAs::Closed).expect("closed");
        table
    }
}

/// The record of a run told apart by `what` it is of.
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

/// An events track `number` of `items`.
pub(crate) fn track(number: u32, clock: u32, label: &str, items: ItemsOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xda7a, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items,
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A track of numbers of type `element`, one a tick, with summaries.
fn series(number: u32, clock: u32, label: &str, element: Element) -> TrackDefOwned {
    let element = ElementDesc::of(element);
    TrackDefOwned {
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(1),
            period: Ratio64::ONE,
            scale: Magnitude::ONE,
            summaries: Some(SeriesSummarySpec { base_shift: 6, stats: SeriesStats::all(element), clip: None }),
            media: None,
            axes: Vec::new(),
        }),
        ..track(number, clock, label, ItemsOwned::Numbers { element, unit: None })
    }
}

fn conditions() -> Conditions {
    Conditions::new(vec![Condition::number("temperature", 85.0, "°C")]).expect("conditions")
}

fn store(root: &Path) -> Store {
    Store::open(&root.join("p.wwt"), StoreOptions::deterministic()).expect("open")
}

/// What a path holds for `dataset`.
fn value(dataset: &DatasetOwned) -> PathValueOwned {
    PathValueOwned {
        content: PathContentOwned::Typed(dataset.to_item().expect("written")),
        runs: dataset.run().into_iter().collect(),
        blobs: Vec::new(),
    }
}

fn table_value(table: &StoredTableOwned) -> PathValueOwned {
    value(&DatasetOwned::Table(table.clone()))
}

fn put(store: &Store, path: &str, value: PathValueOwned) {
    let put = PutPathOwned { path: path.into(), value, moved_from: None };
    store.edit_paths(vec![PathEditOwned::Put(put)]).expect("put");
}

fn table_at(store: &Store, path: &str) -> StoredRows {
    match open(store, path).expect("opens") {
        OpenDataset::Table(rows) => *rows,
        OpenDataset::Grid(_) => panic!("a grid"),
    }
}

/// The table that `table` describes, or why it does not open.
fn described(store: &Store, table: &StoredTableOwned) -> Result<StoredRows, DatasetError> {
    match open_version(store, &table_value(table))? {
        OpenDataset::Table(rows) => Ok(*rows),
        OpenDataset::Grid(_) => panic!("a grid"),
    }
}

fn at(column: u32) -> ColumnIndex {
    ColumnIndex::new(column)
}

fn span(rows: Range<u64>) -> Range<RowIndex> {
    RowIndex::new(rows.start)..RowIndex::new(rows.end)
}

/// Whether they are the same numbers, a missing one equal to a missing one.
fn same(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || (a.is_nan() && b.is_nan()))
}

/// A table with a column of each kind, a missing cell in each.
fn every_kind() -> Vec<(Column, Cells)> {
    let choices: Arc<[Arc<str>]> = Arc::from([Arc::from("pass"), Arc::from("fail")]);
    let count = Column {
        kind: ColumnKind::Number { stored: Element::I32 },
        ..Column::number("count", "")
    };
    vec![
        (Column::number("gain", "dB"), Cells::F64(vec![0.5, f64::NAN, -3.0, f64::INFINITY, 2.0])),
        (count, Cells::I32(vec![None, Some(-7), None, None, Some(9)])),
        (Column::label("board"), Cells::texts(&[Some("B1"), Some(""), None, Some("µ"), None])),
        (
            Column::new("tested", ColumnKind::Date),
            Cells::ticks(&[None, Some(-1), Some(1_700_000_000_000_000_000), None, Some(0)]),
        ),
        (
            Column::new("moment", ColumnKind::Time(DEVICE)),
            Cells::ticks(&[Some(5), None, Some(-5), Some(6), None]),
        ),
        (
            Column::new("verdict", ColumnKind::Choice(choices)),
            Cells::places(&[Some(1), Some(0), Some(2), None, Some(u32::MAX)]),
        ),
    ]
}

/// A run that defines the clock [DEVICE] and nothing else.
fn define_device(store: &Store) {
    let clock = Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "device".into());
    let mut run = store.begin_run(&record("device"), RunOptions::deterministic()).expect("a run");
    let clock = run.add_clock(&clock.expect("a clock")).expect("added");
    // the file keeps a clock with a track on it
    run.add_events_track(&track(1, clock, "acts", ItemsOwned::RawBytes)).expect("a track");
    run.close(CloseAs::Closed).expect("closed");
}

#[test]
fn a_cell_of_each_kind_reads_as_it_was_written() {
    let root = tempfile::tempdir().expect("scratch");
    {
        let store = store(root.path());
        define_device(&store);
        let table = Writer::begin(&store, every_kind()).finish();
        put(&store, PATH, table_value(&StoredTableOwned { rows: Some(5), ..table }));
    }
    // from the file alone
    let store = store(root.path());
    let table = table_at(&store, PATH);
    assert_eq!(
        (table.row_count(), table.state(), table.ended_early()),
        (RowCount::new(5), TableState::Finished, false)
    );
    let kinds = table.columns().iter().map(|c| c.kind.clone()).collect::<Vec<_>>();
    assert_eq!(kinds, every_kind().into_iter().map(|(c, _)| c.kind).collect::<Vec<_>>());
    assert_eq!(table.conditions(), &conditions());
    assert_eq!(table.description().rows, Some(5));
    assert_every_cell(&table);
    assert_parts(&table);
}

/// Every cell of a table of [every_kind] reads as written.
fn assert_every_cell(table: &StoredRows) {
    let all = (0..6).map(at).collect::<Vec<_>>();
    let page = table.rows(&all, table.all_rows()).expect("rows");
    assert!(same(page.numbers(at(0)).expect("numbers"), &[0.5, f64::NAN, -3.0, f64::INFINITY, 2.0]));
    assert!(same(page.numbers(at(1)).expect("numbers"), &[f64::NAN, -7.0, f64::NAN, f64::NAN, 9.0]));
    let texts = |texts: [Option<&str>; 5]| Values::Texts(texts.iter().map(|t| t.map(Arc::from)).collect());
    assert_eq!(page.column(at(2)), Some(&texts([Some("B1"), Some(""), None, Some("µ"), None])));
    let dates = [None, Some(-1), Some(1_700_000_000_000_000_000), None, Some(0)];
    assert_eq!(page.column(at(3)), Some(&Values::Dates(dates.map(|d| d.map(Date::from_raw)).to_vec())));
    let times = [Some(Tick(5)), None, Some(Tick(-5)), Some(Tick(6)), None];
    assert_eq!(page.column(at(4)), Some(&Values::Times(times.to_vec())));
    // places 2 and u32::MAX are not in the list
    assert_eq!(page.column(at(5)), Some(&texts([Some("fail"), Some("pass"), None, None, None])));
    assert_eq!(table.unknown_choices(at(5)), Ok(RowCount::new(2)));
    assert!(matches!(table.unknown_choices(at(0)), Err(DatasetError::Kind { .. })));
}

/// Parts of a table of [every_kind] hold what was asked for.
fn assert_parts(table: &StoredRows) {
    // a part in another order of columns, past the end, and none
    let part = table.rows(&[at(2), at(0)], span(3..99)).expect("rows");
    assert_eq!(part.rows(), [3, 4].map(RowIndex::new));
    assert_eq!(part.numbers(at(0)), Some(&[f64::INFINITY, 2.0][..]));
    let all = (0..6).map(at).collect::<Vec<_>>();
    assert!(table.rows(&all, span(9..12)).expect("no rows").is_empty());
    assert_eq!(table.rows(&[at(6)], span(0..1)), Err(DatasetError::NoColumnAt(at(6))));
}

#[test]
fn a_table_without_numbers_ends_where_its_description_says() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let names = Cells::texts(&[Some("a"), None, Some("c"), None, None]);
    let table = Writer::begin(&store, vec![(Column::label("name"), names)]).finish();
    // nothing says that rows follow the last cell
    let early = described(&store, &table).expect("opens");
    assert_eq!((early.row_count(), early.state()), (RowCount::new(3), TableState::EndedEarly));
    let whole = described(&store, &StoredTableOwned { rows: Some(5), ..table.clone() }).expect("opens");
    let page = whole.rows(&[at(0)], whole.all_rows()).expect("rows");
    let expected = [Some("a"), None, Some("c"), None, None].map(|t| t.map(Arc::from));
    assert_eq!(page.column(at(0)), Some(&Values::Texts(expected.to_vec())));
    // no bytes stand for that many
    let claims = StoredTableOwned { rows: Some(u64::MAX), ..table };
    assert!(matches!(described(&store, &claims), Err(DatasetError::Damaged(_))));
}

/// What a file says of a table is no more than a claim, and one that is wrong costs that table alone.
#[test]
fn a_description_its_run_contradicts_is_an_error_of_that_table_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    // no run defines the clock of its times
    let mut table = Writer::begin(&store, every_kind()).finish();
    table.rows = Some(5);
    put(&store, "data/bad", table_value(&table));
    let damaged = |table: &StoredTableOwned| matches!(described(&store, table), Err(DatasetError::Damaged(_)));
    assert!(damaged(&table), "a clock that no run defines");
    assert!(matches!(open(&store, "data/bad"), Err(DatasetError::Damaged(_))));

    // the same table without that column is whole
    let mut good = table.clone();
    good.columns.remove(4);
    put(&store, PATH, table_value(&good));
    assert_eq!(table_at(&store, PATH).row_count(), RowCount::new(5));

    assert_wrong_claims(&store, &good);
    assert!(matches!(open(&store, "data/nothing"), Err(DatasetError::Damaged(_))));
}

/// Each wrong claim made of the whole table `good` is refused by what is wrong with it.
fn assert_wrong_claims(store: &Store, good: &StoredTableOwned) {
    let damaged = |table: &StoredTableOwned| matches!(described(store, table), Err(DatasetError::Damaged(_)));
    let changed = |change: &dyn Fn(&mut StoredTableOwned)| {
        let mut table = good.clone();
        change(&mut table);
        table
    };
    assert!(damaged(&changed(&|t| t.rows = Some(6))), "more rows than numbers");
    assert!(damaged(&changed(&|t| t.columns[1].track = t.columns[0].track)), "a track twice");
    assert!(damaged(&changed(&|t| t.columns[0].track = TrackId(1))), "no such track");
    assert!(
        damaged(&changed(&|t| t.columns[0].kind = StoredKindOwned::Text)),
        "a series that says it holds texts"
    );
    assert!(
        damaged(&changed(&|t| t.columns[2].kind = StoredKindOwned::Number)),
        "items that say they are numbers"
    );
    let named = changed(&|t| t.columns[1].name = "gain".into());
    assert_eq!(described(store, &named).err(), Some(DatasetError::Twice("gain".into())));
    let gone = changed(&|t| t.run = RunId { record: [9; 16], nonce: 9 });
    assert!(matches!(described(store, &gone), Err(DatasetError::Store(_))), "a run that is not here");

    // texts read as dates: each cell is checked when it is read, and the other columns read on
    let dates = described(store, &changed(&|t| t.columns[2].kind = StoredKindOwned::Date)).expect("opens");
    assert!(matches!(dates.rows(&[at(2)], dates.all_rows()), Err(DatasetError::Damaged(_))));
    assert_eq!(dates.rows(&[at(0)], dates.all_rows()).expect("rows").len(), 5);
}

/// The ticks of a clock that counts time are never rows.
#[test]
fn a_table_on_a_clock_with_a_rate_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let clock = Clock::with_tick_resolution(DEVICE, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "device".into());
    let columns = vec![(Column::number("gain", "dB"), Cells::F64(vec![1.0, 2.0]))];
    let table = Writer::begin_on(&store, columns, &clock.expect("a clock")).finish();
    assert!(matches!(described(&store, &table), Err(DatasetError::Damaged(_))));
}

#[test]
fn a_table_grows_and_a_page_read_before_stays_right() {
    let root = tempfile::tempdir().expect("scratch");
    let gain = |rows: Range<usize>| rows.map(|i| i as f64 * 0.5).collect::<Vec<_>>();
    let names = |rows: Range<usize>| rows.map(|i| Some(format!("row {i}").into_bytes())).collect::<Vec<_>>();
    let columns = || {
        vec![
            (Column::number("gain", "dB"), Cells::F64(gain(0..9000))),
            (Column::label("name"), Cells::Items(names(0..9000))),
        ]
    };
    let store = store(root.path());
    let mut writer = Writer::begin(&store, columns());
    writer.write_to(10);
    put(&store, PATH, table_value(&writer.table));
    let table = table_at(&store, PATH);
    assert_eq!((table.row_count(), table.state()), (RowCount::new(10), TableState::Growing));
    let both = [at(0), at(1)];
    let before = table.rows(&both, table.all_rows()).expect("rows");
    assert_eq!(before.numbers(at(0)), Some(&gain(0..10)[..]));

    // past what one chunk holds: sealed ones and the open one
    writer.write_to(8000);
    assert_eq!(table.row_count(), RowCount::new(10), "it stands still until a refresh");
    assert_eq!(table.refresh(&store), Ok(TableState::Growing));
    assert_eq!(table.row_count(), RowCount::new(8000));
    let page = table.rows(&both, table.all_rows()).expect("rows");
    assert_eq!(page.numbers(at(0)), Some(&gain(0..8000)[..]));
    let texts = names(0..8000).into_iter().map(|t| t.map(|t| Arc::from(String::from_utf8(t).expect("text"))));
    assert_eq!(page.column(at(1)), Some(&Values::Texts(texts.collect())));
    assert_eq!(table.rows(&both, span(0..10)), Ok(before), "what was read stays");

    writer.write_to(9000);
    let whole = StoredTableOwned { rows: Some(9000), ..writer.close() };
    put(&store, PATH, table_value(&whole));
    assert_eq!(table.refresh(&store), Ok(TableState::Finished));
    assert_eq!(table.row_count(), RowCount::new(9000));
    assert_eq!(table.refresh(&store), Ok(TableState::Finished));
    assert_eq!(table.rows(&both, span(8999..9000)).expect("a row").numbers(at(0)), Some(&[4499.5][..]));
}

#[test]
fn a_table_whose_writer_went_away_ended_early() {
    let root = tempfile::tempdir().expect("scratch");
    let columns = || vec![(Column::number("gain", "dB"), Cells::F64((0..500).map(f64::from).collect()))];
    {
        let store = store(root.path());
        let mut writer = Writer::begin(&store, columns());
        writer.write_to(300);
        put(&store, PATH, table_value(&writer.table));
        let table = table_at(&store, PATH);
        let Writer { mut run, tracks, .. } = writer;
        drop(tracks);
        run.close(CloseAs::Aborted { why: "the import was stopped" }).expect("closed");
        assert_eq!(table.refresh(&store), Ok(TableState::EndedEarly));
        assert!(table.ended_early());
    }
    // the same after the process went away
    let store = store(root.path());
    let table = table_at(&store, PATH);
    assert_eq!((table.row_count(), table.state()), (RowCount::new(300), TableState::EndedEarly));
    assert_eq!(table.rows(&[at(0)], span(299..300)).expect("a row").numbers(at(0)), Some(&[299.0][..]));
}

#[test]
fn an_older_version_of_a_path_reads_on() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let write = |v: f64, version: &str| {
        let mut run = store.begin_run(&record(version), RunOptions::deterministic()).expect("a run");
        let clock = run.add_clock(&Clock::places(ROWS, "rows".into())).expect("a clock");
        let def = series(1, clock, "gain", Element::F64);
        let mut gain = run.add_series_track(&def, Tick(0), None, SeriesChain::Shared).expect("a track");
        gain.push_samples(&[v]).expect("a number");
        drop(gain);
        let columns = Columns::new(vec![Column::number("gain", "dB")]).expect("columns");
        let table = StoredTableOwned::new(run.id(), &columns, &[track_def_id(&def)], &Conditions::default()).expect("a table");
        run.close(CloseAs::Closed).expect("closed");
        StoredTableOwned { rows: Some(1), ..table }
    };
    put(&store, PATH, table_value(&write(1.0, "first")));
    let old = store.path_value(PATH).expect("a value");
    put(&store, PATH, table_value(&write(2.0, "second")));
    let first = |table: &StoredRows| table.rows(&[at(0)], table.all_rows()).expect("rows").numbers(at(0)).map(<[f64]>::to_vec);
    assert_eq!(first(&table_at(&store, PATH)), Some(vec![2.0]));
    let OpenDataset::Table(old) = open_version(&store, &old).expect("opens") else {
        panic!("a table")
    };
    assert_eq!(first(&old), Some(vec![1.0]));
}

/// A table that is read on several threads while it is refreshed: each page is of the rows there were, whatever the
/// order they run in.
#[test]
fn reads_go_on_while_the_table_is_refreshed() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let gain: Vec<f64> = (0..6000).map(f64::from).collect();
    let mut writer = Writer::begin(&store, vec![(Column::number("gain", "dB"), Cells::F64(gain.clone()))]);
    writer.write_to(1000);
    put(&store, PATH, table_value(&writer.table));
    let table = table_at(&store, PATH);
    std::thread::scope(|threads| {
        for _ in 0..3 {
            threads.spawn(|| {
                for _ in 0..20 {
                    let rows = table.all_rows();
                    let page = table.rows(&[at(0)], rows.clone()).expect("rows");
                    assert_eq!(page.numbers(at(0)), Some(&gain[..rows.end.get() as usize]));
                }
            });
        }
        for to in [2000, 3000, 4000, 5000, 6000] {
            writer.write_to(to);
            assert_eq!(table.refresh(&store), Ok(TableState::Growing));
            assert_eq!(table.row_count(), RowCount::new(to as u64));
        }
    });
}

/// Numbers that go up and down, with a missing one, an infinity and equal peaks here and there.
fn uneven(rows: usize) -> Vec<f64> {
    let number = |i: usize| match i % 5003 {
        17 | 18 => f64::NAN,
        900 => f64::INFINITY,
        901 => f64::NEG_INFINITY,
        // the same peak several times in a bucket
        2000 | 2001 | 4000 => 1000.0,
        _ => ((i * 7919) % 1999) as f64 - 999.0,
    };
    (0..rows).map(number).collect()
}

/// The rows to keep of `columns` cut into `buckets`, by a look at every number.
fn reduction(columns: &[&[f64]], buckets: usize) -> BTreeSet<u64> {
    let rows = columns[0].len();
    let each = rows.div_ceil(buckets).max(1);
    let mut kept = BTreeSet::new();
    for from in (0..rows).step_by(each) {
        let to = (from + each).min(rows);
        kept.extend([from as u64, to as u64 - 1]);
        for column in columns {
            let part = &column[from..to];
            let finite = || part.iter().copied().filter(|v| v.is_finite());
            let first = |v: f64| part.iter().position(|p| *p == v).map(|i| (from + i) as u64);
            kept.extend(finite().reduce(f64::min).and_then(first));
            kept.extend(finite().reduce(f64::max).and_then(first));
            kept.extend(part.iter().position(|v| v.is_nan()).map(|i| (from + i) as u64));
        }
    }
    kept
}

/// The summaries give the rows that a look at every one gives: buckets of many chunks, of a few nodes, and too short
/// for a summary.
#[test]
fn a_reduced_table_is_the_reduction_of_every_row() {
    const LEN: usize = 60_000;
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let gain = uneven(LEN);
    // whole numbers with missing ones: the stand-in under the first is the least number of the bucket before
    let count = |i: usize| match i {
        29_990..30_000 => Some(-5000),
        30_000..30_040 => None,
        _ => (i % 1777 != 3).then(|| i32::try_from((i * 31) % 4001).expect("small") - 2000),
    };
    let counts: Vec<Option<i32>> = (0..LEN).map(count).collect();
    let as_numbers: Vec<f64> = counts.iter().map(|v| v.map_or(f64::NAN, f64::from)).collect();
    let empty = vec![f64::NAN; LEN];
    let columns = vec![
        (Column::number("gain", "dB"), Cells::F64(gain.clone())),
        (
            Column {
                kind: ColumnKind::Number { stored: Element::I32 },
                ..Column::number("count", "")
            },
            Cells::I32(counts),
        ),
        (Column::number("empty", ""), Cells::F64(empty.clone())),
    ];
    let table = Writer::begin(&store, columns).finish();
    let table = described(&store, &StoredTableOwned { rows: Some(LEN as u64), ..table }).expect("opens");
    for buckets in [1, 2, 7, 13, 300] {
        let page = table
            .reduced(&[at(0), at(1), at(2)], table.all_rows(), NonZeroU32::new(buckets).expect("some"))
            .expect("reduced");
        let rows: BTreeSet<u64> = page.rows().iter().map(|r| r.get()).collect();
        assert_eq!(rows, reduction(&[&gain, &as_numbers, &empty], buckets as usize), "{buckets} buckets");
        let kept = |all: &[f64]| page.rows().iter().map(|r| all[r.get() as usize]).collect::<Vec<_>>();
        assert!(same(page.numbers(at(0)).expect("numbers"), &kept(&gain)));
        assert!(same(page.numbers(at(1)).expect("numbers"), &kept(&as_numbers)));
    }
    // short enough: whole
    let whole = table.reduced(&[at(0)], span(100..150), NonZeroU32::new(50).expect("some")).expect("reduced");
    assert_eq!(whole.len(), 50);
}

#[test]
fn every_nth_row_and_picked_rows_are_those_of_the_table() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let gain: Vec<f64> = (0..20_000).map(f64::from).collect();
    let table = Writer::begin(&store, vec![(Column::number("gain", "dB"), Cells::F64(gain))]).finish();
    let table = described(&store, &table).expect("opens");
    let nth = table.every_nth(&[at(0)], span(5..20_000), NonZeroU64::new(6000).expect("some")).expect("rows");
    assert_eq!(nth.numbers(at(0)), Some(&[5.0, 6005.0, 12_005.0, 18_005.0][..]));
    let picked = table.picked(&[at(0)], &[19_999, 3, 25_000].map(RowIndex::new).into_iter().collect()).expect("rows");
    assert_eq!(picked.numbers(at(0)), Some(&[3.0, 19_999.0][..]));
    // more cells than one read gives, whatever the table is
    let wide = vec![at(0); 300];
    assert!(matches!(table.rows(&wide, table.all_rows()), Err(DatasetError::TooMany { .. })));
}

/// 100 rows of a million, and a reduction of all of them, take a few chunks of the hundreds there are.
#[test]
fn a_read_of_a_long_table_takes_few_of_its_chunks() {
    const LEN: usize = 1_000_000;
    /// Decodes of a chunk or a summary block per column that a page of 100 rows may take: it lies in two chunks at most
    const PARSES_PER_COLUMN_MAX: u64 = 8;
    let root = tempfile::tempdir().expect("scratch");
    let columns = |name: &str, k: usize| {
        let numbers = (0..LEN).map(|i| ((i * k) % 10_007) as f64).collect();
        (Column::number(name, ""), Cells::F64(numbers))
    };
    let names = (0..LEN).map(|i| (i % 50 == 0).then(|| i.to_le_bytes().map(|b| b'a' + b % 26).to_vec())).collect();
    {
        let store = store(root.path());
        let all = vec![
            columns("a", 7919),
            columns("b", 104_729),
            (Column::label("name"), Cells::Items(names)),
        ];
        let table = Writer::begin(&store, all).finish();
        put(&store, PATH, table_value(&StoredTableOwned { rows: Some(LEN as u64), ..table }));
    }
    let store = store(root.path());
    let table = table_at(&store, PATH);
    let all = [at(0), at(1), at(2)];
    // a clock that stands: what is counted here is no time
    let counting = count_read_times(LiveClock::Manual(Arc::new(AtomicU64::new(0)))).expect("counting");
    let count = |read: &dyn Fn()| {
        let before = ReadTimes::now();
        read();
        ReadTimes::now().since(&before)
    };
    let page = count(&|| {
        let page = table.rows(&all, span(500_000..500_100)).expect("rows");
        assert_eq!(
            (page.len(), page.numbers(at(0)).expect("numbers")[1]),
            (100, ((500_001_u64 * 7919) % 10_007) as f64)
        );
    });
    assert!(page.parses > 0 && page.parses <= PARSES_PER_COLUMN_MAX * 3, "{page:?}");
    let reduced = count(&|| {
        table.reduced(&[at(0)], table.all_rows(), NonZeroU32::new(4).expect("some")).expect("reduced");
    });
    let whole = count(&|| {
        table.facts(at(0)).expect("facts");
    });
    drop(counting);
    assert!(whole.parses > 200, "every chunk: {whole:?}");
    assert!(reduced.parses < whole.parses / 2, "{reduced:?} of {whole:?}");
}

/// The cells of a grid of 5 by 300, by place: how a test tells one from another.
const SIDES: [u32; 2] = [5, 300];

fn cell(row: u32, column: u32) -> f64 {
    f64::from(row * 1000 + column)
}

fn axes() -> Vec<FixedAxisOwned> {
    let unit = |symbol: &str| TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("eventfull_dataset".into(), VersionOwned::new(0, 1, 0)),
        path: symbol.into(),
        wire: None,
    };
    let axis = |name: &str, extent, tile, unit, scale, coords| FixedAxisOwned {
        name: name.into(),
        extent: UNib32(extent),
        tile_extent: UNib32(tile),
        unit,
        scale,
        coords,
        downsample: false,
    };
    vec![
        axis(
            "load",
            SIDES[0],
            2,
            Some(unit("A")),
            Magnitude::pow10(-1),
            AxisCoordsOwned::Listed(vec![1, 3, 5, 10, 20]),
        ),
        axis("bin", SIDES[1], 64, None, Magnitude::ONE, AxisCoordsOwned::Regular { origin: 10, step: 2 }),
    ]
}

/// A track of one time step over [axes], `channels` numbers a cell.
fn grid(number: u32, clock: u32, label: &str, channels: u32) -> TrackDefOwned {
    let mut def = series(number, clock, label, Element::F64);
    if let TrackKindOwned::Series(s) = &mut def.kind {
        s.channels = UNib32(channels);
        s.axes = axes();
    }
    def
}

/// A grid as every grid is stored: one run with a clock that counts places, a grid track for each quantity with one
/// time step at tick 0; a complex quantity has two channels, the real part first.
fn write_grid(store: &Store, steps: usize) -> StoredGridOwned {
    let mut run = store.begin_run(&record("grid"), RunOptions::deterministic()).expect("a run");
    let clock = run.add_clock(&Clock::places(ROWS, "places".into())).expect("a clock");
    let (gain, s21) = (grid(1, clock, "gain", 1), grid(2, clock, "s21", 2));
    let places = || (0..SIDES[0]).flat_map(|row| (0..SIDES[1]).map(move |column| cell(row, column)));
    let mut cells = places().collect::<Vec<_>>();
    cells[7] = f64::NAN;
    let mut track = run.add_grid_track::<f64>(&gain, Tick(0), None).expect("a grid");
    (0..steps).for_each(|_| track.push(&cells).expect("a step"));
    drop(track);
    let mut track = run.add_grid_track::<f64>(&s21, Tick(0), None).expect("a grid");
    track.push(&places().flat_map(|v| [v, -v]).collect::<Vec<_>>()).expect("a step");
    drop(track);
    let quantity = |name: &str, unit: &str| Quantity { name: name.into(), unit: Unit::from(unit) };
    let quantities = [
        (quantity("gain", "dB"), track_def_id(&gain)),
        (quantity("s21", ""), track_def_id(&s21)),
    ];
    let described = StoredGridOwned::new(run.id(), &quantities, &conditions());
    run.close(CloseAs::Closed).expect("closed");
    described
}

fn cells_of(store: &Store, grid: &StoredGridOwned) -> Result<Vec<StoredCells>, DatasetError> {
    match open_version(store, &value(&DatasetOwned::Grid(grid.clone())))? {
        OpenDataset::Grid(cells) => Ok(cells),
        OpenDataset::Table(_) => panic!("a table"),
    }
}

#[test]
fn a_box_of_a_grid_reads_its_cells() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let grid = write_grid(&store, 1);
    put(&store, "data/map", value(&DatasetOwned::Grid(grid)));
    let OpenDataset::Grid(quantities) = open(&store, "data/map").expect("opens") else {
        panic!("a grid")
    };
    let [gain, s21] = &quantities[..] else { panic!("two quantities") };
    assert_eq!((gain.quantity().name.as_str(), gain.parts(), s21.parts()), ("gain", Parts::One, Parts::Complex));
    assert_eq!(gain.quantity().unit, Unit::from("dB"));
    assert_eq!(gain.conditions(), &conditions());
    let [load, bin] = gain.axes() else { panic!("two axes") };
    assert_eq!((load.name(), load.unit(), load.count()), ("load", &Unit::from("A"), 5));
    assert_eq!(load.at(PlaceIndex::new(3)), Some(1.0));
    assert_eq!(load.at(PlaceIndex::new(1)), Some(0.3), "exactly");
    assert_eq!((bin.unit(), bin.at(PlaceIndex::new(299))), (&Unit::none(), Some(608.0)));
    assert_boxes(gain, s21);
}

/// Boxes of the two quantities of [write_grid] hold their cells.
fn assert_boxes(gain: &StoredCells, s21: &StoredCells) {
    // across tiles on both axes, and the whole
    let expected = |rows: Range<u32>, columns: Range<u32>| {
        rows.flat_map(|row| columns.clone().map(move |column| cell(row, column))).collect::<Vec<_>>()
    };
    let part = CellBox::new(vec![1..4, 60..130]);
    assert_eq!(gain.cells(&part, ReadPart::First), Ok(expected(1..4, 60..130)));
    assert_eq!(s21.cells(&part, ReadPart::First), Ok(expected(1..4, 60..130)));
    let imaginary = expected(1..4, 60..130).iter().map(|v| -v).collect::<Vec<_>>();
    assert_eq!(s21.cells(&part, ReadPart::Imaginary), Ok(imaginary));
    let mut whole = expected(0..5, 0..300);
    whole[7] = f64::NAN;
    assert!(
        same(&gain.cells(&CellBox::all(gain.axes()), ReadPart::First).expect("cells"), &whole),
        "a missing cell is NaN"
    );
    assert!(matches!(gain.cells(&part, ReadPart::Imaginary), Err(DatasetError::Damaged(_))));
    assert!(matches!(
        gain.cells(&CellBox::new(vec![0..6, 0..1]), ReadPart::First),
        Err(DatasetError::Axis { .. })
    ));
}

#[test]
fn a_grid_its_run_contradicts_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let good = write_grid(&store, 1);
    assert_eq!(cells_of(&store, &good).expect("opens").len(), 2);
    let refused = |change: &dyn Fn(&mut StoredGridOwned)| {
        let mut grid = good.clone();
        change(&mut grid);
        cells_of(&store, &grid).expect_err("refused")
    };
    assert_eq!(refused(&|g| g.quantities[1].name = "gain".into()), DatasetError::Twice("gain".into()));
    assert!(matches!(refused(&|g| g.quantities[1].track = g.quantities[0].track), DatasetError::Damaged(_)));
    assert!(matches!(refused(&|g| g.quantities[1].track = TrackId(1)), DatasetError::Damaged(_)));
    assert!(matches!(refused(&|g| g.quantities.clear()), DatasetError::Damaged(_)));
    assert!(matches!(refused(&|g| g.run = RunId { record: [9; 16], nonce: 9 }), DatasetError::Store(_)));
    // a column of numbers is no grid
    let column = vec![(Column::number("gain", "dB"), Cells::F64(vec![1.0]))];
    let table = Writer::begin(&store, column).finish();
    let series = refused(&|g| {
        g.run = table.run;
        g.quantities.truncate(1);
        g.quantities[0].track = table.columns[0].track;
    });
    assert!(matches!(series, DatasetError::Damaged(_)));
}

/// More than one time step: the place in time that a grid does not have.
#[test]
fn a_grid_of_several_steps_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let store = store(root.path());
    let grid = write_grid(&store, 2);
    assert!(matches!(cells_of(&store, &grid), Err(DatasetError::Damaged(_))));
}
