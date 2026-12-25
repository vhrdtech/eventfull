//! Columns and conditions, and what is refused as one.

use eventfull_core::Element;
use eventfull_dataset::{Column, ColumnKind, Columns, Condition, Conditions, DatasetError, HeldTable, NAME_BYTES_MAX, Role, Unit, Values};

fn refused(columns: Vec<Column>) -> String {
    Columns::new(columns).expect_err("columns that can't be").to_string()
}

#[test]
fn columns_that_contradict_themselves_are_refused_with_the_reason() {
    let number = |name: &str| Column::number(name, "V");
    assert_eq!(refused(vec![number("a"), number("a")]), "two are named \"a\"");
    assert_eq!(refused(vec![number(" ")]), "\" \" is no name: it is empty");
    assert_eq!(refused(vec![number("a\nb")]), "\"a\\nb\" is no name: it holds a control character");
    let long = refused(vec![number(&"é".repeat(NAME_BYTES_MAX))]);
    assert!(long.ends_with("it is longer than 255 bytes"), "{long}");
    let error_of = |of: &str, unit: &str| Column::number("off", unit).role(Role::ErrorOf(of.into()));
    assert_eq!(refused(vec![number("a"), error_of("b", "V")]), "no column \"b\"");
    assert_eq!(
        refused(vec![number("a"), error_of("a", "A")]),
        "\"A\" is no name: an error is in the unit of its column"
    );
    assert_eq!(refused(vec![Column::label("a"), error_of("a", "V")]), "column \"a\" holds text, not numbers");
    let united = Column { unit: Unit::from("V"), ..Column::label("a") };
    assert_eq!(refused(vec![united]), "\"V\" is no name: only numbers have a unit");
    let pair = Column::new("a", ColumnKind::Number { stored: Element::ComplexF32 });
    assert_eq!(refused(vec![pair]), "column \"a\" holds pairs or bits, not numbers");
}

#[test]
fn roles_say_what_goes_along_and_how_far_off() {
    let columns = Columns::new(vec![
        Column::label("board").role(Role::Independent),
        Column::number("load", "A").role(Role::Independent),
        Column::number("loss", "W"),
        Column::number("loss error", "mW").role(Role::ErrorOf("loss".into())),
    ]);
    let columns = columns.expect("four columns");
    assert_eq!(columns.independent(), columns.find("load").ok());
    assert_eq!(columns.error_of("loss"), columns.find("loss error").ok());
    assert_eq!(columns.error_of("load"), None);
    assert_eq!(
        columns.find_number("board").expect_err("no numbers").to_string(),
        "column \"board\" holds text, not numbers"
    );
}

#[test]
fn cells_fit_their_columns() {
    let choices = ColumnKind::Choice(["pass", "fail"].map(Into::into).into());
    let columns = Columns::new(vec![Column::number("a", "V"), Column::new("result", choices)]).expect("two columns");
    let table = |a: Values, b: Values| HeldTable::new(columns.clone(), Conditions::default(), vec![a, b]);
    let numbers = || Values::Numbers(vec![1.0, 2.0]);
    assert!(table(numbers(), Values::Texts(vec![Some("pass".into()), None])).is_ok());
    let other = table(numbers(), Values::Texts(vec![Some("maybe".into()), None])).expect_err("no such choice");
    assert_eq!(other.to_string(), "\"maybe\" is no name: it is none of the column's choices");
    let short = table(numbers(), Values::Texts(vec![None])).expect_err("a cell short");
    assert_eq!(short.to_string(), "column \"result\" has 1 cells where the first has 2");
    assert!(matches!(table(numbers(), numbers()), Err(DatasetError::Kind { .. })));
}

#[test]
fn conditions_compare_by_what_they_say() {
    let same = |a: Condition, b: Condition| a.value.same(&b.value);
    assert!(same(Condition::number("supply", 3.3, "V"), Condition::number("supply", 3300.0, "mV")));
    assert!(!same(Condition::number("supply", 3.3, "V"), Condition::number("supply", 3.3, "A")));
    assert!(!same(Condition::number("supply", 3.3, "V"), Condition::text("supply", "3.3 V")));
    let held = Conditions::new(vec![Condition::number("supply", 3.3, "V"), Condition::text("board", "B3")]).expect("two");
    let moved = held.with(Condition::number("supply", 5.0, "V")).expect("one replaced");
    assert_eq!(moved.iter().map(|c| c.value.to_string()).collect::<Vec<_>>(), ["5 V", "B3"]);
    assert!(Conditions::new(vec![Condition::number("supply", f64::NAN, "V")]).is_err());
}
