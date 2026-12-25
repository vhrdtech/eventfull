//! Families of load sweeps, and the difference of two.

use eventfull_dataset::{Cell, Column, Columns, Condition, Conditions, HeldTable, MemoryTable, Role, TableSource, Values};
use eventfull_dataset_view::{Candidate, Difference, Family, Method, ViewError};

fn conditions(of: Vec<Condition>) -> Conditions {
    Conditions::new(of).expect("conditions")
}

fn pairs(x: Vec<f64>, y: Vec<f64>, unit: &str) -> HeldTable {
    let columns = vec![Column::number("load", "A").role(Role::Independent), Column::number("loss", unit)];
    let columns = Columns::new(columns).expect("two columns");
    HeldTable::new(columns, Conditions::default(), vec![Values::Numbers(x), Values::Numbers(y)]).expect("a table")
}

#[test]
fn the_condition_that_differs_is_the_legend() {
    let columns = MemoryTable::load_sweep(25.0).columns().clone();
    let other = MemoryTable::sweep().columns().clone();
    let at = |t: f64, volts: f64| conditions(vec![Condition::number("temperature", t, "°C"), Condition::number("supply", volts, "V")]);
    let (hot, cold, higher) = (at(85.0, 12.0), at(-20.0, 12.0), at(85.0, 14.0));
    let candidate = |name, columns, conditions| Candidate { name, columns, conditions };
    let two = Family::of(&[
        candidate("a", &columns, &hot),
        candidate("b", &other, &hot),
        candidate("c", &columns, &cold),
    ]);
    assert_eq!(two.len(), 1);
    assert_eq!(
        (two[0].title().as_str(), two[0].members.iter().map(|m| m.candidate).collect::<Vec<_>>()),
        ("by temperature", vec![2, 0])
    );
    // a second condition that differs is said
    let three = Family::of(&[
        candidate("a", &columns, &hot),
        candidate("c", &columns, &cold),
        candidate("d", &columns, &higher),
    ]);
    assert_eq!(three[0].title(), "by temperature and supply");
    assert_eq!(three[0].members[2].legend, "85 °C, 14 V");
    // two of the same conditions go by their names
    let same = Family::of(&[candidate("a", &columns, &hot), candidate("again", &columns, &hot)]);
    assert_eq!((same[0].title().as_str(), same[0].members[1].legend.as_str()), ("by name", "again"));
}

#[test]
fn a_difference_is_read_between_rows_and_never_beyond_the_ends() {
    let own = pairs(vec![0.0, 1.0, 1.5, 3.0, 4.0], vec![1.0, 2.0, f64::NAN, 4.0, 5.0], "W");
    // in mW, from the greatest load down
    let reference = pairs(vec![3.0, 2.0, 0.5], vec![3000.0, 2000.0, 500.0], "mW");
    let difference = Difference::of(&own, &reference, "loss", Method::Linear).expect("a difference");
    let column = difference.table.columns().find("loss, difference").expect("the difference");
    let page = difference.table.rows(&[column], difference.table.all_rows()).expect("its rows");
    let cells: Vec<_> = (0..page.len()).filter_map(|at| page.cell(column, at)).collect();
    assert_eq!(cells, [Cell::Missing, Cell::Number(1.0), Cell::Missing, Cell::Number(1.0), Cell::Missing]);
    assert_eq!((difference.beyond.get(), difference.method.to_string().as_str()), (2, "linear between rows"));
}

#[test]
fn several_reference_rows_at_one_value_are_a_step() {
    let own = pairs(vec![0.5, 1.0, 1.5, 2.0], vec![0.0; 4], "W");
    // 0 W at 0 A, then 10, 30 and 20 W at 1 A, then 40 W at 2 A
    let (loads, losses) = (vec![0.0, 1.0, 1.0, 1.0, 2.0], vec![0.0, 10.0, 30.0, 20.0, 40.0]);
    let down = |of: &[f64]| of.iter().rev().copied().collect::<Vec<_>>();
    for reference in [pairs(loads.clone(), losses.clone(), "W"), pairs(down(&loads), down(&losses), "W")] {
        let difference = Difference::of(&own, &reference, "loss", Method::Linear).expect("a difference");
        let column = difference.table.columns().find("loss, difference").expect("the difference");
        // up to the first at 1 A, at it, on from the last, and the end
        let cells = difference.table.cells(column).expect("its cells");
        assert_eq!(cells, &Values::Numbers(vec![-5.0, -10.0, -30.0, -40.0]));
        assert_eq!(difference.beyond.get(), 0);
    }
    // a reference of one value alone has a line at that value and nowhere else
    let alone = pairs(vec![1.0, 1.0], vec![3.0, 5.0], "W");
    let difference = Difference::of(&own, &alone, "loss", Method::Linear).expect("a difference");
    let page = difference
        .table
        .rows(&difference.table.columns().places(), difference.table.all_rows())
        .expect("its rows");
    let cells: Vec<_> = (0..4).filter_map(|at| page.cell(page.columns()[1].0, at)).collect();
    assert_eq!(cells, [Cell::Missing, Cell::Number(-3.0), Cell::Missing, Cell::Missing]);
    assert_eq!(difference.beyond.get(), 3);
}

#[test]
fn a_difference_says_what_it_lacks() {
    let own = pairs(vec![0.0], vec![1.0], "W");
    let of = |other: &HeldTable, column: &str| Difference::of(&own, other, column, Method::Linear).map(|_| ());
    assert!(matches!(of(&pairs(vec![0.0], vec![1.0], "V"), "loss"), Err(ViewError::Units { .. })));
    assert!(matches!(of(&own, "gain"), Err(ViewError::Dataset(_))));
    let columns = Columns::new(vec![Column::number("loss", "W")]).expect("a column");
    let bare = HeldTable::new(columns, Conditions::default(), vec![Values::Numbers(vec![1.0])]).expect("a table");
    assert_eq!(Difference::of(&bare, &own, "loss", Method::Linear).map(|_| ()), Err(ViewError::NoIndependent));
}
