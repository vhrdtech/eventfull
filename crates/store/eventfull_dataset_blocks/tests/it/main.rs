//! A table sent and taken in again is the same.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

use std::sync::Arc;

use eventfull_core::Element;
use eventfull_dataset::{
    Column, ColumnKind, Columns, Condition, Conditions, DatasetError, Date, HeldTable, Role, RowCount, TableSource, Unit, Values,
};
use eventfull_dataset_blocks::{
    SentRows, TableBuilder, columns, conditions, sent_columns, sent_conditions, sent_input_columns, sent_values, values,
};
use eventfull_table_api::{BlockCheck, CellsOwned, Expected, KindOwned, Stored, ValuesOwned, blocks};
use eventfull_time::ClockKey;

fn choices() -> ColumnKind {
    ColumnKind::Choice(["pass", "fail"].map(Arc::from).into())
}

/// A table with a column of every kind that is sent, each with a missing cell, longer than one read.
fn table() -> HeldTable {
    let error = Column::number("error", "mV").role(Role::ErrorOf("ripple".into()));
    let load = Column::number("load", "A").role(Role::Independent);
    let ripple = Column {
        kind: ColumnKind::Number { stored: Element::I16 },
        ..Column::number("ripple", "mV")
    };
    let all = vec![
        error,
        load,
        ripple,
        Column::label("board"),
        Column::new("day", ColumnKind::Date),
        Column::new("result", choices()),
    ];
    let rows = 0..10_000_u32;
    let kept = |n: u32| n % 5 != 3;
    let numbers = |by: f64| Values::Numbers(rows.clone().map(|n| if kept(n) { f64::from(n) * by } else { f64::NAN }).collect());
    let texts = |text: &dyn Fn(u32) -> String| Values::Texts(rows.clone().map(|n| kept(n).then(|| Arc::from(text(n)))).collect());
    let cells = vec![
        numbers(0.5),
        numbers(0.25),
        numbers(1.0),
        texts(&|n| format!("Bö{n}")),
        Values::Dates(rows.clone().map(|n| kept(n).then(|| Date::from_raw(i64::from(n) - 5))).collect()),
        texts(&|n| if n % 2 == 0 { "pass".into() } else { "fail".into() }),
    ];
    let conditions = vec![Condition::number("temperature", 85.0, "°C"), Condition::text("bench", "3")];
    HeldTable::new(Columns::new(all).unwrap(), Conditions::new(conditions).unwrap(), cells).unwrap()
}

#[test]
fn a_table_comes_back_as_it_was() {
    let table = table();
    let mut rows = SentRows::new(&table, table.columns().places());
    assert_eq!(RowCount::new(rows.rows()), table.row_count());
    let sent = sent_input_columns(table.columns(), &table.columns().places()).unwrap();
    assert!(
        !sent
            .iter()
            .any(|column| matches!(column.kind, KindOwned::Number { stored } if stored != Stored::F64))
    );

    let mut check = BlockCheck::new(vec![Expected::new(0, &sent, Some(rows.rows()))]);
    let mut made = TableBuilder::new(table.columns().clone(), conditions(&sent_conditions(table.conditions())).unwrap());
    while let Some(cells) = rows.next_rows().unwrap() {
        for block in blocks(0, cells) {
            check.block(&block).expect("cells of the columns");
            made.add(&block).unwrap();
        }
    }
    check.end().expect("whole");
    // a missing number is NaN, which equals nothing
    let made = made.finish().unwrap();
    assert_eq!(format!("{made:?}"), format!("{table:?}"));
    assert_eq!(columns(&sent_columns(table.columns()).unwrap()).unwrap(), *table.columns());
}

#[test]
fn an_error_of_a_column_that_stays_is_measured() {
    let table = table();
    let of = |names: [&str; 2]| {
        let picked = names.map(|name| table.columns().find(name).unwrap());
        sent_input_columns(table.columns(), &picked).unwrap().pop().unwrap()
    };
    assert_eq!(of(["ripple", "error"]).role, eventfull_table_api::Role::ErrorOf(0));
    assert_eq!(of(["load", "error"]).role, eventfull_table_api::Role::Measured);
}

#[test]
fn numbers_keep_their_values_whatever_they_are_sent_in() {
    let column = Column::number("n", "");
    let read = |sent: ValuesOwned| values(&CellsOwned { missing: vec![false, true], values: sent }, &column).unwrap();
    let sent = [
        ValuesOwned::I8(vec![-7, 0]),
        ValuesOwned::I16(vec![-7, 0]),
        ValuesOwned::I32(vec![-7, 0]),
        ValuesOwned::I64(vec![-7, 0]),
    ];
    for sent in sent {
        assert!(matches!(read(sent).numbers(), Some([a, b]) if *a == -7.0 && b.is_nan()));
    }
    let float = CellsOwned { missing: Vec::new(), values: ValuesOwned::F32(vec![0.5]) };
    assert_eq!(values(&float, &column).unwrap().numbers(), Some(&[0.5][..]));
}

#[test]
fn times_and_wrong_cells_are_refused_by_name() {
    let clock = ClockKey(1);
    let time = Column::new("at", ColumnKind::Time(clock));
    let all = Columns::new(vec![time.clone()]).unwrap();
    for refused in [
        sent_columns(&all).unwrap_err(),
        sent_values(&time, &Values::Times(Vec::new())).unwrap_err(),
        sent_values(&time, &Values::Numbers(Vec::new())).unwrap_err(),
    ] {
        assert!(matches!(&refused, DatasetError::Kind { column, .. } if column == "at"), "{refused:?}");
    }
    let place = CellsOwned { missing: Vec::new(), values: ValuesOwned::Choices(vec![2]) };
    assert!(values(&place, &Column::new("result", choices())).is_err(), "no such choice");
    assert!(values(&place, &Column { unit: Unit::none(), ..Column::label("board") }).is_err());
}
