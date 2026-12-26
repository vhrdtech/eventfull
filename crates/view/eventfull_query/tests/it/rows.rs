//! Tracks of rows in the answers and beside the lanes (DATA-2): a table is told as one, and nothing of it is a time.

use eventfull_core::{PathContentOwned, PathEditOwned, PathValueOwned, PutPathOwned, RunId, TrackId, TypedItemOwned};
use eventfull_dataset::stored::{DatasetOwned, StoredGridOwned, StoredTableOwned};
use eventfull_dataset::{Column, Columns, Conditions, Quantity, Unit};
use eventfull_query::Source;
use eventfull_samples::ns_clock;
use eventfull_samples::status::{SAMPLE_PERIOD, Shown, StatusSample};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Catalogue, CloseAs, LaneTrack, RunOptions, SeriesChain};
use eventfull_time::{Clock, ClockKey, Tick};
use eventfull_view::LayoutOwned;
use eventfull_view::lanes::{Entry, Lanes, ROWS_NOT_TIME, TrackInfo, build};
use exact_units::{Magnitude, Ratio64};
use serde_json::{Value, json};
use ww_tape::{Element, ElementDesc, EventsDef, ItemsOwned, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::support::{ask, opened, refused, rows, sample};

const ROWS: ClockKey = ClockKey(0x0de5);
const PATH: &str = "data/bench/gain";
/// The cells of the column of numbers.
const GAIN: [f64; 5] = [1.0, 2.0, 3.0, 4.0, 5.0];

/// A table written into a project.
struct Written {
    run: RunId,
    gain: TrackId,
    note: TrackId,
    /// A recording in the same run
    level: Option<TrackId>,
}

/// A series track `label` like the one `sample` has, of numbers `period` ticks apart.
fn series(sample: &StatusSample, (number, clock): (u32, u32), label: &str, period: i64) -> TrackDefOwned {
    let described = sample.store.described(sample.run).expect("the definitions");
    let like = described.track_by_id(sample.lane).expect("the lane's track").clone();
    let TrackKindOwned::Series(mut grid) = like.kind else {
        panic!("the sample's lane is a series")
    };
    grid.period = Ratio64::new(period.unsigned_abs(), 1).expect("over 0");
    grid.scale = Magnitude::ONE;
    grid.summaries = None;
    TrackDefOwned {
        number: TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: Vec::new(),
        items: ItemsOwned::Numbers { element: ElementDesc::of(Element::F64), unit: None },
        label: label.to_owned(),
        kind: TrackKindOwned::Series(grid),
        relations: Vec::new(),
        ..like
    }
}

/// Writes a run with a column of numbers and one of texts into the project, a recording beside them where asked, and
/// shows it: the newest run.
fn write_table(sample: &StatusSample, recorded: bool) -> Written {
    write_rows(sample, &GAIN, recorded)
}

/// [write_table] with the numbers `gains`: a row for each.
fn write_rows(sample: &StatusSample, gains: &[f64], recorded: bool) -> Written {
    let store = &sample.store;
    let mut record = store.run_record(sample.run).expect("a record");
    (record.producer.git_sha, record.inputs, record.covers) = (format!("table {} {recorded}", gains.len()), Vec::new(), None);
    let mut w = store.begin_run(&record, RunOptions::deterministic()).expect("a run");
    let clock = w.add_clock(&Clock::places(ROWS, "rows".to_owned())).expect("the clock of the rows");
    let gain = series(sample, (1, clock), "bench.gain", 1);
    let mut cells = w.add_series_track(&gain, Tick(0), None, SeriesChain::Shared).expect("a column");
    if !gains.is_empty() {
        cells.push_samples(gains).expect("its cells");
    }
    drop(cells);
    let note = TrackDefOwned {
        number: TrackNum::new(2),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("bench.note")]),
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned("Marker")),
        label: "bench.note".to_owned(),
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        ..gain.clone()
    };
    let mut cells = w.add_events_track(&note).expect("a column");
    if gains.len() > 1 {
        cells.push(Tick(1), Tick(1), 0, b"x").expect("its one cell");
    }
    drop(cells);
    let level = recorded.then(|| {
        let clock = w.add_clock(&ns_clock().expect("a clock")).expect("the host's clock");
        let level = series(sample, (3, clock), "bench.level", SAMPLE_PERIOD.0);
        let mut samples = w.add_series_track(&level, Tick(0), None, SeriesChain::Shared).expect("a recording");
        samples.push_samples(&GAIN).expect("its samples");
        track_def_id(&level)
    });
    let run = w.id();
    w.close(CloseAs::Closed).expect("closes");
    drop(w);
    store.set_current(run).expect("shown");
    Written { run, gain: track_def_id(&gain), note: track_def_id(&note), level }
}

/// The description of `table`, whose rows are said to be `said`, its cells said to be in `run`.
fn described(table: &Written, run: RunId, said: Option<u64>) -> TypedItemOwned {
    let columns = Columns::new(vec![Column::number("gain", "dB"), Column::label("note")]).expect("two columns");
    let conditions = Conditions::new(Vec::new()).expect("no condition");
    let stored = StoredTableOwned::new(run, &columns, &[table.gain, table.note], &conditions).expect("described");
    DatasetOwned::Table(StoredTableOwned { rows: said, ..stored }).to_item().expect("a value")
}

fn put(sample: &StatusSample, path: &str, item: TypedItemOwned, runs: Vec<RunId>) {
    let value = PathValueOwned { content: PathContentOwned::Typed(item), runs, blobs: Vec::new() };
    let edit = PathEditOwned::Put(PutPathOwned { path: path.to_owned(), value, moved_from: None });
    sample.store.edit_paths(vec![edit]).expect("put");
}

/// A project of recordings whose newest run is a table at [PATH].
fn with_table() -> (StatusSample, Written) {
    let sample = sample(Shown::Done);
    let table = write_table(&sample, false);
    put(&sample, PATH, described(&table, table.run, Some(5)), vec![table.run]);
    (sample, table)
}

/// The lanes of the project under `layout`, on the clock of its recordings.
fn lanes(sample: &StatusSample, layout: &LayoutOwned) -> Lanes {
    let mut catalogue = Catalogue::new();
    catalogue.refresh(&sample.store, &[]).expect("the catalogue reads");
    let tracks = catalogue.tracks();
    let infos: Vec<TrackInfo> = tracks.facts().map(TrackInfo::from).collect();
    let host = ns_clock().expect("a clock").key();
    build(&infos, layout, host, |from, to| tracks.has_path(from, to))
}

/// The tracks that have a lane.
fn shown(lanes: &Lanes) -> Vec<TrackId> {
    let entries = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
    let tracks = entries.filter_map(|e| match e {
        Entry::Track { track, .. } => Some(track.track),
        Entry::Group { .. } | Entry::View { .. } => None,
    });
    tracks.collect()
}

/// The row of `run` in the answer to `runs`.
fn row_of(answer: &Value, run: RunId) -> &Value {
    let id = eventfull_store::layout::run_name(&run);
    rows(answer, "runs")
        .iter()
        .find(|r| r["run"]["id"] == json!(id))
        .unwrap_or_else(|| panic!("no such run in {answer}"))
}

#[test]
fn a_project_whose_newest_run_is_a_table_shows_the_lanes_it_had() {
    let sample = sample(Shown::Done);
    let layout = LayoutOwned::new("v");
    let before = lanes(&sample, &layout);
    assert_eq!(shown(&before).len(), 2, "{before:?}");
    write_table(&sample, false);
    assert_eq!(lanes(&sample, &layout), before);
}

#[test]
fn a_run_with_a_table_and_a_recording_shows_the_recording_alone() {
    let sample = sample(Shown::Done);
    let layout = LayoutOwned::new("v");
    let mut expected = shown(&lanes(&sample, &layout));
    let table = write_table(&sample, true);
    let after = lanes(&sample, &layout);
    assert_eq!(after.groups.len(), 1, "the rows have no lane group: {after:?}");
    expected.push(table.level.expect("a recording"));
    expected.sort();
    let mut got = shown(&after);
    got.sort();
    assert_eq!(got, expected);
}

#[test]
fn a_layout_saved_by_hand_with_a_table_in_it_opens_no_lane_and_says_why() {
    let (sample, table) = with_table();
    let mut layout = LayoutOwned::new("v");
    let without = lanes(&sample, &layout);
    layout.lane_mut(table.gain).pinned = true;
    let named = lanes(&sample, &layout);
    assert_eq!(named.rows, [LaneTrack::of(table.gain)]);
    assert_eq!(Lanes { rows: Vec::new(), ..named }, without);
    // the questions say the same sentence
    let one = ask(&Source::of(sample.store.clone()), r#"{"question": "track", "track": "bench.gain"}"#);
    assert_eq!(one["track"]["note"], ROWS_NOT_TIME, "{one}");
}

#[test]
fn a_table_is_listed_under_its_path_with_its_rows_and_columns() {
    let (sample, table) = with_table();
    let source = opened(&sample);
    let runs = ask(&source, r#"{"question": "runs"}"#);
    let expected = json!([{"path": PATH, "kind": "table", "rows": 5, "columns": 2, "trouble": null}]);
    assert_eq!(row_of(&runs, table.run)["data"], expected, "{runs}");
    assert_eq!(row_of(&runs, sample.run)["data"], json!([]), "a recording is no table");
    assert_eq!((&runs["loose"], &runs["data_cut"]), (&json!([]), &json!(false)));

    // the path names the run as its id does
    let one = ask(&source, &format!(r#"{{"question": "run", "run": "{PATH}"}}"#));
    assert_eq!(one["run"]["data"], expected, "{one}");
    let columns = one["columns"].as_array().expect("a list");
    let told: Vec<_> = columns.iter().map(|c| (&c["name"], &c["unit"], &c["track"]["name"])).collect();
    let (gain, note) = ((json!("gain"), json!("dB")), (json!("note"), json!("")));
    let tracks = (json!("bench.gain"), json!("bench.note"));
    assert_eq!(told, [(&gain.0, &gain.1, &tracks.0), (&note.0, &note.1, &tracks.1)]);
    let no = refused(&source, r#"{"question": "run", "run": "data/bench/none"}"#);
    assert!(no.contains("data/bench/none"), "{no}");

    let track = ask(&source, r#"{"question": "track", "track": "bench.gain"}"#);
    assert_eq!(track["data"], json!([PATH]), "{track}");
}

#[test]
fn a_table_whose_rows_are_not_said_yet_has_those_it_holds() {
    let (sample, table) = with_table();
    put(&sample, PATH, described(&table, table.run, None), vec![table.run]);
    let runs = ask(&opened(&sample), r#"{"question": "runs"}"#);
    assert_eq!(row_of(&runs, table.run)["data"][0]["rows"], 5, "{runs}");
}

#[test]
fn a_damaged_description_is_named_and_stops_no_other() {
    let (sample, table) = with_table();
    let strange = || TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![1] };
    let cut = TypedItemOwned { value: vec![0xff], ..described(&table, table.run, None) };
    let gone = RunId { record: [9; 16], nonce: 9 };
    put(&sample, "data/bench/a-cut", cut, vec![table.run]);
    put(&sample, "data/bench/b-strange", strange(), vec![table.run]);
    put(&sample, "data/bench/z-longer", described(&table, table.run, Some(9)), vec![table.run]);
    put(&sample, "data/bench/z-lost", described(&table, gone, Some(5)), Vec::new());
    put(&sample, "data/bench/z-nobody", strange(), Vec::new());
    let source = opened(&sample);
    let runs = ask(&source, r#"{"question": "runs"}"#);
    let data = row_of(&runs, table.run)["data"].as_array().expect("a list");
    let told: Vec<_> = data
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap_or_default(),
                d["kind"].as_str().unwrap_or_default(),
                d["trouble"].is_string(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            ("data/bench/a-cut", "unread", true),
            ("data/bench/b-strange", "unread", true),
            (PATH, "table", false),
            ("data/bench/z-longer", "table", true),
        ],
        "{runs}"
    );
    assert_eq!(data[3]["rows"], 5, "the rows there are, not those said: {runs}");
    let loose = runs["loose"].as_array().expect("a list");
    let paths: Vec<_> = loose.iter().map(|d| (&d["path"], d["trouble"].is_string())).collect();
    assert_eq!(paths, [(&json!("data/bench/z-lost"), true), (&json!("data/bench/z-nobody"), true)]);
    let no = refused(&source, r#"{"question": "run", "run": "data/bench/a-cut"}"#);
    assert!(no.contains("data/bench/a-cut does not read"), "{no}");
}

#[test]
fn questions_over_a_table_go_by_row() {
    let (sample, _) = with_table();
    let source = opened(&sample);
    let items = ask(&source, r#"{"question": "items", "track": "bench.gain", "from": "1", "to": "3"}"#);
    let told: Vec<_> = rows(&items, "items")
        .iter()
        .map(|r| (r["at"]["start"].as_i64(), r["fields"][0]["value"].as_f64()))
        .collect();
    assert_eq!(told, [(Some(1), Some(2.0)), (Some(2), Some(3.0))], "{items}");
    let stats = ask(&source, r#"{"question": "stats", "track": "bench.gain", "from": "2"}"#);
    assert_eq!((&stats["count"], &stats["fields"][0]["mean"]), (&json!(3), &json!(4.0)), "{stats}");

    let tracks = ask(&source, r#"{"question": "tracks"}"#);
    let of = |name: &str| {
        rows(&tracks, "tracks")
            .iter()
            .find(|t| t["track"]["name"] == name)
            .unwrap_or_else(|| panic!("{tracks}"))
    };
    let gain = of("bench.gain");
    assert_eq!((&gain["note"], &gain["rate"], &gain["count"]), (&json!(ROWS_NOT_TIME), &json!(""), &json!(5)));
    assert_eq!((&gain["span"]["start"], &gain["span"]["length"]), (&json!(0), &json!("5 places")));
    assert_eq!(of("rx.level")["note"], Value::Null);
}

#[test]
fn no_date_no_length_of_time_and_no_other_clock_reaches_a_table() {
    let (sample, _) = with_table();
    let source = opened(&sample);
    let no = |more: &str| refused(&source, &format!(r#"{{"question": "items", "track": "bench.gain", {more}}}"#));
    let date = no(r#""from": "2026-12-04T10:00:00Z""#);
    assert!(date.contains("does not count from a date"), "{date}");
    let length = no(r#""from": "1.5s""#);
    assert!(length.contains("is no time"), "{length}");
    let other = no(r#""clock": "host""#);
    assert!(other.contains("no map from clock"), "{other}");
}

#[test]
fn a_table_without_rows_is_no_damage() {
    let sample = sample(Shown::Done);
    let table = write_rows(&sample, &[], false);
    for (said, trouble) in [(Some(0), false), (None, false), (Some(2), true)] {
        put(&sample, PATH, described(&table, table.run, said), vec![table.run]);
        let runs = ask(&Source::of(sample.store.clone()), r#"{"question": "runs"}"#);
        let row = &row_of(&runs, table.run)["data"][0];
        assert_eq!((&row["kind"], &row["rows"]), (&json!("table"), &json!(0)), "said {said:?}: {row}");
        assert_eq!(row["trouble"].is_string(), trouble, "said {said:?}: {row}");
    }
}

#[test]
fn a_grid_is_listed_with_its_quantities_and_no_rows() {
    let (sample, table) = with_table();
    let quantity = Quantity { name: "loss".to_owned(), unit: Unit::from("W") };
    let conditions = Conditions::new(Vec::new()).expect("no condition");
    let grid = DatasetOwned::Grid(StoredGridOwned::new(table.run, &[(quantity, table.gain)], &conditions));
    put(&sample, "data/bench/map", grid.to_item().expect("a value"), vec![table.run]);
    let source = opened(&sample);
    let one = ask(&source, r#"{"question": "run", "run": "data/bench/map"}"#);
    let expected = json!({"path": "data/bench/map", "kind": "grid", "rows": null, "columns": 1, "trouble": null});
    assert_eq!(one["run"]["data"][1], expected, "after the table, by path: {one}");
    let last = one["columns"].as_array().and_then(|c| c.last()).expect("its quantity");
    assert_eq!(
        (&last["path"], &last["name"], &last["unit"]),
        (&json!("data/bench/map"), &json!("loss"), &json!("W"))
    );
    let track = ask(&source, r#"{"question": "track", "track": "bench.gain"}"#);
    assert_eq!(track["data"], json!([PATH, "data/bench/map"]), "{track}");
}

#[test]
fn a_run_lists_a_thousand_columns_and_counts_the_rest() {
    let (sample, table) = with_table();
    let columns = Columns::new((0..1001).map(|n| Column::number(&format!("c{n}"), "V")).collect()).expect("columns");
    let conditions = Conditions::new(Vec::new()).expect("no condition");
    let stored = StoredTableOwned::new(table.run, &columns, &[table.gain; 1001], &conditions).expect("described");
    put(&sample, PATH, DatasetOwned::Table(stored).to_item().expect("a value"), vec![table.run]);
    let one = ask(&opened(&sample), &format!(r#"{{"question": "run", "run": "{PATH}"}}"#));
    assert_eq!(one["columns"].as_array().map(Vec::len), Some(1000));
    assert_eq!((&one["columns_left"], &one["run"]["data"][0]["columns"]), (&json!(1), &json!(1001)));
}

#[test]
fn past_the_most_paths_an_answer_says_that_it_is_cut() {
    const LOOKED_AT: usize = 10_000;
    let sample = sample(Shown::Done);
    let item = TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![1] };
    let edit = |n: usize| {
        let value = PathValueOwned {
            content: PathContentOwned::Typed(item.clone()),
            runs: Vec::new(),
            blobs: Vec::new(),
        };
        PathEditOwned::Put(PutPathOwned { path: format!("data/x{n:05}"), value, moved_from: None })
    };
    let all: Vec<usize> = (0..LOOKED_AT).collect();
    for part in all.chunks(eventfull_core::EDIT_PATHS_MAX) {
        sample.store.edit_paths(part.iter().map(|n| edit(*n)).collect()).expect("put");
    }
    let source = Source::of(sample.store.clone());
    let told = |cut: bool| {
        let runs = ask(&source, r#"{"question": "runs"}"#);
        assert_eq!(runs["data_cut"], cut);
        assert_eq!((runs["loose"].as_array().map(Vec::len), &runs["loose_left"]), (Some(100), &json!(LOOKED_AT - 100)));
    };
    told(false);
    sample.store.edit_paths(vec![edit(LOOKED_AT)]).expect("put");
    told(true);
}

/// A value that does not read is listed under each run it names, up to the most an answer holds.
#[test]
fn values_that_name_many_runs_are_listed_up_to_a_limit() {
    const PATHS: usize = 5001;
    const LISTED_MAX: usize = 10_000;
    let (sample, table) = with_table();
    let item = TypedItemOwned { ty: eventfull_core::type_ref_owned("Marker"), value: vec![1] };
    let edit = |n: usize| {
        let value = PathValueOwned {
            content: PathContentOwned::Typed(item.clone()),
            runs: vec![table.run, sample.run],
            blobs: Vec::new(),
        };
        PathEditOwned::Put(PutPathOwned { path: format!("data/x{n:05}"), value, moved_from: None })
    };
    sample.store.edit_paths((0..PATHS).map(edit).collect()).expect("put");
    let runs = ask(&Source::of(sample.store.clone()), r#"{"question": "runs"}"#);
    let listed: usize = rows(&runs, "runs").iter().map(|run| run["data"].as_array().map_or(0, Vec::len)).sum();
    assert_eq!((listed, &runs["data_cut"]), (LISTED_MAX, &json!(true)));
}
