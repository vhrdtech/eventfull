//! Limits and masks over a small table.

use eventfull_dataset::{Column, Columns, Conditions, HeldTable, MemoryTable, RowIndex, Values};
use eventfull_dataset_view::{ColumnLimit, Limits, Mask};

fn table(x: Vec<f64>, y: Vec<f64>) -> HeldTable {
    let columns = Columns::new(vec![Column::number("x", "Hz"), Column::number("y", "dB")]).expect("two columns");
    HeldTable::new(columns, Conditions::default(), vec![Values::Numbers(x), Values::Numbers(y)]).expect("a table")
}

fn limit(lower: Option<f64>, upper: Option<f64>) -> Limits {
    Limits {
        columns: vec![ColumnLimit::new("y", lower, upper).expect("a limit")],
        masks: Vec::new(),
    }
}

#[test]
fn an_equal_value_is_inside_and_a_missing_one_is_neither() {
    let table = table(vec![0.0; 5], vec![1.0, 2.0, 3.0, f64::NAN, 3.1]);
    let found = limit(Some(1.0), Some(3.0)).outside(&table).expect("checked");
    assert_eq!(found.outside.iter().map(RowIndex::get).collect::<Vec<_>>(), [4]);
    assert_eq!((found.to_string().as_str(), found.pass()), ("1 of 5 outside, 1 not measured", false));
    assert_eq!((found.found[0].checked.get(), found.found[0].outside.get()), (4, 1));
    let wide = limit(None, Some(9.0)).outside(&table).expect("checked");
    assert_eq!((wide.to_string().as_str(), wide.pass()), ("4 of 5 inside, 1 not measured", false));
}

#[test]
fn a_mask_limits_between_its_ends_and_takes_the_wider_side_of_a_step() {
    let upper = vec![(1.0, 0.0), (2.0, 0.0), (2.0, -10.0), (4.0, -30.0)];
    let mask = Mask::new("x", "y", Vec::new(), upper).expect("a mask");
    let limits = Limits { columns: Vec::new(), masks: vec![mask] };
    let found = limits
        .outside(&table(vec![0.0, 1.0, 2.0, 3.0, 3.0, 5.0], vec![99.0, 0.1, 0.0, -20.0, -19.0, 99.0]))
        .expect("checked");
    assert_eq!(found.outside.iter().map(RowIndex::get).collect::<Vec<_>>(), [1, 4]);
    assert_eq!((found.rows.get(), found.unchecked.get()), (6, 2));
}

#[test]
fn what_is_no_limit_is_refused() {
    assert!(ColumnLimit::new("y", None, None).is_err());
    assert!(ColumnLimit::new("y", Some(2.0), Some(1.0)).is_err());
    assert!(ColumnLimit::new("y", Some(f64::NAN), None).is_err());
    assert!(Mask::new("x", "y", Vec::new(), Vec::new()).is_err());
    assert!(Mask::new("x", "y", vec![(0.0, 0.0)], Vec::new()).is_err());
    assert!(Mask::new("x", "y", vec![(1.0, 0.0), (0.0, 0.0)], Vec::new()).is_err());
    let sweep = MemoryTable::sweep();
    assert_eq!(limit(Some(0.0), None).outside(&sweep).expect_err("no such column").to_string(), "no column \"y\"");
}
