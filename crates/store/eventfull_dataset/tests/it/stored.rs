//! What a path under `data/` holds, written and read back.

use std::sync::Arc;

use eventfull_core::{ClockKey, ClockRef, Element, RunId, TrackId};
use eventfull_dataset::stored::{DatasetOwned, StoredGridOwned, StoredLimitOwned, StoredTableOwned};
use eventfull_dataset::{Column, ColumnKind, Columns, Condition, Conditions, DatasetError, Quantity, Role, Unit};

const RUN: RunId = RunId { record: [7; 16], nonce: 3 };
const DEVICE: ClockKey = ClockKey(0xde);

fn columns() -> Columns {
    let choices: Arc<[Arc<str>]> = Arc::from([Arc::from("pass"), Arc::from("fail")]);
    let all = vec![
        Column::label("board"),
        Column::number("load current", "A").role(Role::Independent),
        Column {
            kind: ColumnKind::Number { stored: Element::I16 },
            ..Column::number("efficiency", "%")
        },
        Column::number("spread", "%").role(Role::ErrorOf("efficiency".into())),
        Column::new("tested", ColumnKind::Date),
        Column::new("moment", ColumnKind::Time(DEVICE)),
        Column::new("verdict", ColumnKind::Choice(choices)),
    ];
    Columns::new(all).expect("columns")
}

fn conditions() -> Conditions {
    Conditions::new(vec![Condition::number("temperature", 85.0, "°C"), Condition::text("board", "B3")]).expect("conditions")
}

fn table() -> StoredTableOwned {
    let tracks: Vec<TrackId> = (10..17).map(TrackId).collect();
    StoredTableOwned::new(RUN, &columns(), &tracks, &conditions()).expect("a table")
}

/// The number type as the track of the column stores it.
#[expect(clippy::unnecessary_wraps, reason = "the signature that reading a description asks for")]
fn element(track: TrackId) -> Result<Element, DatasetError> {
    Ok(if track == TrackId(12) { Element::I16 } else { Element::F64 })
}

#[expect(clippy::unnecessary_wraps, reason = "the signature that reading a description asks for")]
fn key(clock: ClockRef) -> Result<ClockKey, DatasetError> {
    Ok(clock.key)
}

#[test]
fn a_table_reads_back_as_it_was_described() {
    let limit = StoredLimitOwned { column: "efficiency".into(), lower: Some(80.0), upper: None };
    let table = StoredTableOwned {
        rows: Some(401),
        note: "bench 2".into(),
        limits: vec![limit],
        ..table()
    };
    let item = DatasetOwned::Table(table.clone()).to_item().expect("written");
    let read = DatasetOwned::from_item(&item).expect("read");
    assert_eq!((read.run(), &read), (Some(RUN), &DatasetOwned::Table(table)));
    let DatasetOwned::Table(read) = read else { panic!("a table") };
    assert_eq!(read.columns(element, key).expect("columns"), columns());
    assert_eq!(read.conditions().expect("conditions"), conditions());
}

#[test]
fn a_grid_reads_back_as_it_was_described() {
    let quantity = |name: &str, unit: &str| Quantity { name: name.into(), unit: Unit::from(unit) };
    let grid = StoredGridOwned::new(RUN, &[(quantity("gain", "dB"), TrackId(1)), (quantity("phase", "°"), TrackId(2))], &conditions());
    let item = DatasetOwned::Grid(grid.clone()).to_item().expect("written");
    assert_eq!(DatasetOwned::from_item(&item), Ok(DatasetOwned::Grid(grid)));
}

/// A project comes from anyone: what contradicts itself is refused when it is read, never shown.
#[test]
fn a_description_that_contradicts_itself_is_refused() {
    let mut twice = table();
    twice.columns[1].track = twice.columns[2].track;
    assert!(matches!(twice.columns(element, key), Err(DatasetError::Damaged(_))));
    let mut named = table();
    named.columns[1].name = "board".into();
    assert_eq!(named.columns(element, key), Err(DatasetError::Twice("board".into())));
    let mut of = table();
    of.columns[2].name = "loss".into();
    assert_eq!(of.columns(element, key), Err(DatasetError::NoColumn("efficiency".into())));
    let gone = |_| Err(DatasetError::Damaged("no such track".into()));
    assert!(matches!(table().columns(gone, key), Err(DatasetError::Damaged(_))));
    assert!(
        StoredTableOwned::new(RUN, &columns(), &[TrackId(1)], &conditions()).is_err(),
        "a track for each column"
    );
}

#[test]
fn a_value_of_another_type_or_a_newer_line_is_no_dataset() {
    let item = DatasetOwned::Table(table()).to_item().expect("written");
    let mut other = item.clone();
    other.ty.path = "Settings".into();
    assert!(DatasetOwned::from_item(&other).is_err());
    let mut newer = item.clone();
    let wire = newer.ty.wire.as_mut().expect("a wire version");
    wire.revision.0 += 1;
    assert!(matches!(DatasetOwned::from_item(&newer), Err(DatasetError::Damaged(why)) if why.contains("newer")));
    let mut cut = item;
    cut.value.truncate(3);
    assert!(DatasetOwned::from_item(&cut).is_err());
}
