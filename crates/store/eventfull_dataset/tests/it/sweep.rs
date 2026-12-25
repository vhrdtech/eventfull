//! The sweep of `MemoryTable`, read as a plot, a script and an agent read a table.

use std::num::{NonZeroU32, NonZeroU64};
use std::ops::Range;

use eventfull_dataset::{
    CELLS_MAX, Cell, Column, ColumnFacts, ColumnIndex, Columns, Conditions, DatasetError, HeldTable, MemoryTable, Order, RowIndex, RowSet,
    TableSource, TableState, Values,
};

fn rows(from: u64, to: u64) -> Range<RowIndex> {
    RowIndex::new(from)..RowIndex::new(to)
}

/// The missing cells of `table`, by column and row, read a page of `size` rows at a time.
fn missing(table: &dyn TableSource, size: u64) -> Vec<(u32, u64)> {
    let columns = table.columns().places();
    let mut found = Vec::new();
    for from in (0..table.row_count().get()).step_by(size as usize) {
        let page = table.rows(&columns, rows(from, from + size)).expect("a page of the sweep");
        for (column, values) in page.columns() {
            let gone = (0..page.len()).filter(|at| values.get(*at) == Some(Cell::Missing));
            found.extend(gone.map(|at| (column.get(), page.row(at).expect("a row per cell").get())));
        }
    }
    found.sort_unstable();
    found
}

#[test]
fn a_sweep_of_401_rows_and_4_columns_reads_back_by_page() {
    let table = MemoryTable::sweep();
    assert_eq!((table.row_count().get(), table.columns().len(), table.state()), (401, 4, TableState::Finished));
    for size in [1, 50, 100, 401, 1000] {
        assert_eq!(missing(&table, size), [(1, 40), (2, 40), (3, 400)], "pages of {size}");
    }
    let frequency = table.columns().independent().expect("the sweep's frequency was set");
    let gain = table.columns().find("gain").expect("a gain");
    // the columns come in the order asked for, the last page is short, and one past the end is empty
    let page = table.rows(&[gain, frequency], rows(400, 500)).expect("the last page");
    assert_eq!(page.rows(), [RowIndex::new(400)]);
    assert_eq!(page.columns().iter().map(|(at, _)| *at).collect::<Vec<_>>(), [gain, frequency]);
    assert!((page.numbers(frequency).expect("numbers")[0] - 1e6).abs() < 1e-3);
    assert!(table.rows(&[gain], rows(401, 500)).expect("nothing there").is_empty());
}

#[test]
fn a_reduced_read_keeps_the_peak_the_gap_and_the_ends() {
    let table = MemoryTable::sweep();
    let gain = table.columns().find("gain").expect("a gain");
    let whole = table.rows(&[gain], table.all_rows()).expect("the whole column");
    let peak = whole.numbers(gain).expect("numbers").iter().copied().fold(f64::MIN, f64::max);
    for buckets in [1, 7, 20, 401, 5000] {
        let short = table.reduced(&[gain], table.all_rows(), NonZeroU32::new(buckets).expect("some")).expect("reduced");
        assert!(short.len() <= 5 * buckets as usize, "{buckets} buckets gave {} rows", short.len());
        let numbers = short.numbers(gain).expect("numbers");
        assert!(numbers.contains(&peak), "{buckets} buckets lost the peak");
        assert!(numbers.iter().any(|v| v.is_nan()), "{buckets} buckets lost the gap");
        assert_eq!((short.row(0), short.rows().last()), (Some(RowIndex::new(0)), Some(&RowIndex::new(400))));
        for (row, v) in short.rows().iter().zip(numbers) {
            let real = whole.numbers(gain).expect("numbers")[row.get() as usize];
            assert!(real.to_bits() == v.to_bits(), "row {} reads {v}, not {real}", row.get());
        }
    }
}

#[test]
fn a_long_column_keeps_a_peak_of_one_row_over_many_scans() {
    let mut numbers = vec![0.0; 100_000];
    numbers[54_321] = 7.0;
    numbers[54_322] = f64::NAN;
    let columns = Columns::new(vec![Column::number("level", "V")]).expect("one column");
    let table = HeldTable::new(columns, Conditions::default(), vec![Values::Numbers(numbers)]).expect("a long table");
    let short = table
        .reduced(&[ColumnIndex::new(0)], table.all_rows(), NonZeroU32::new(100).expect("some"))
        .expect("reduced");
    let at = short.rows().iter().position(|row| row.get() == 54_321).expect("the peak's row");
    assert_eq!(short.cell(ColumnIndex::new(0), at), Some(Cell::Number(7.0)));
    assert_eq!(short.cell(ColumnIndex::new(0), at + 1), Some(Cell::Missing));
    // two rows more per scan that ends within a bucket
    assert!(short.len() < 100 * 4, "{} rows", short.len());
}

#[test]
fn every_nth_row_counts_from_the_first_asked_for() {
    let table = MemoryTable::sweep();
    let step = NonZeroU64::new(100).expect("some");
    let page = table.every_nth(&table.columns().places(), rows(5, 401), step).expect("every hundredth");
    assert_eq!(page.rows().iter().map(|row| row.get()).collect::<Vec<_>>(), [5, 105, 205, 305]);
}

#[test]
fn facts_count_every_row() {
    let table = MemoryTable::sweep();
    let of = |name: &str| table.facts(table.columns().find(name).expect("a column")).expect("facts");
    let gain = of("gain");
    assert_eq!((gain.rows.get(), gain.missing.get(), gain.infinite.get()), (401, 1, 0));
    assert!((6.0..6.4).contains(&gain.most.expect("a peak")), "{gain:?}");
    let phase = of("phase");
    assert_eq!((phase.not_positive.get(), phase.least_positive), (400, None));
    assert_eq!(table.facts(ColumnIndex::new(9)), Err(DatasetError::NoColumnAt(ColumnIndex::new(9))));
    let mut texts = ColumnFacts::default();
    texts.add(&Values::Texts(vec![Some("B1".into()), None]));
    assert_eq!((texts.rows.get(), texts.missing.get(), texts.least), (2, 1, None));
}

#[test]
fn a_table_grows_ends_and_breaks_as_told() {
    let columns = Columns::new(vec![Column::label("board"), Column::number("ripple", "mV")]).expect("two columns");
    let mut table = MemoryTable::growing(columns).expect("an empty table");
    assert!(table.rows(&table.columns().places(), table.all_rows()).expect("no rows").is_empty());
    for (board, ripple) in [("B1", Cell::Number(11.0)), ("B2", Cell::Missing), ("B3", Cell::Number(19.5))] {
        table.push(&[Cell::Text(board), ripple]).expect("a row");
    }
    let wrong = table.push(&[Cell::Number(1.0), Cell::Number(2.0)]);
    assert_eq!(wrong, Err(DatasetError::Kind { column: "board".into(), holds: "text", asked: "numbers" }));
    assert!(table.push(&[Cell::Text("B4")]).is_err());
    assert_eq!((table.row_count().get(), table.state()), (3, TableState::Growing));
    table.end(TableState::EndedEarly);
    assert_eq!(table.state(), TableState::EndedEarly);
    table.break_at(RowIndex::new(2));
    assert!(table.rows(&[ColumnIndex::new(0)], rows(0, 2)).is_ok());
    assert!(matches!(table.facts(ColumnIndex::new(1)), Err(DatasetError::Damaged(_))));
}

#[test]
fn a_read_of_too_much_is_refused_and_says_how_much() {
    let rows = CELLS_MAX.get() as usize / 2 + 1;
    let columns = Columns::new(vec![Column::number("a", ""), Column::number("b", "")]).expect("two columns");
    let cells = vec![Values::Numbers(vec![0.0; rows]), Values::Numbers(vec![0.0; rows])];
    let table = HeldTable::new(columns, Conditions::default(), cells).expect("a table");
    let refused = table.rows(&table.columns().places(), table.all_rows()).expect_err("too many cells");
    assert_eq!(refused.to_string(), "4194306 cells asked for at once, 4194304 at most");
    assert!(table.rows(&[ColumnIndex::new(0)], table.all_rows()).is_ok());
    // the reduced read of all of it is small
    let few = NonZeroU32::new(10).expect("some");
    assert!(table.reduced(&table.columns().places(), table.all_rows(), few).is_ok());
}

#[test]
fn facts_say_which_way_a_column_goes() {
    let order = |numbers: &[f64]| {
        let mut facts = ColumnFacts::default();
        // in two parts, as a scan shows them
        let (first, rest) = numbers.split_at(numbers.len() / 2);
        for part in [first, rest] {
            facts.add(&Values::Numbers(part.to_vec()));
        }
        facts.order
    };
    assert_eq!(order(&[]), Order::Unsorted);
    assert_eq!(order(&[3.0, 3.0, 3.0]), Order::Rising);
    assert_eq!(order(&[1.0, 1.0, f64::NAN, 2.0, 2.0]), Order::Rising);
    assert_eq!(order(&[3.0, 3.0, 2.0, 2.0, 1.0]), Order::Falling);
    assert_eq!(order(&[1.0, 2.0, 1.5]), Order::Unsorted);
    assert_eq!(order(&[2.0, 1.0, 1.5, 0.0]), Order::Unsorted);
}

#[test]
fn picked_rows_are_read_from_their_parts_alone() {
    let numbers: Vec<f64> = (0..100_000).map(f64::from).collect();
    let columns = Columns::new(vec![Column::number("level", "V")]).expect("one column");
    let held = HeldTable::new(columns, Conditions::default(), vec![Values::Numbers(numbers)]).expect("a long table");
    let table = MemoryTable::new(held);
    let level = ColumnIndex::new(0);
    let wanted = [3, 4, 5_000, 99_999, 100_500];
    let page = table
        .picked(&[level], &wanted.map(RowIndex::new).into_iter().collect::<RowSet>())
        .expect("four rows");
    assert_eq!(page.numbers(level), Some(&[3.0, 4.0, 5_000.0, 99_999.0][..]));
    assert_eq!(table.cells_read().get(), 4);
    assert!(table.picked(&[level], &RowSet::new()).expect("no rows").is_empty());
    let mut all = RowSet::new();
    all.insert(rows(0, CELLS_MAX.get() + 1));
    assert!(matches!(table.picked(&[level], &all), Err(DatasetError::TooMany { .. })));
}
