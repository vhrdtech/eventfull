//! Blocks against their tables, and work that gets no further.

use eventfull_table_api::{
    BLOCK_BYTES_MAX, BlockCheck, BlockOwned, Breach, CellsOwned, ColumnOwned, Expected, IDLE_STEPS_MAX, IdleCheck, KindOwned, Role, Stored,
    ValuesOwned, What,
};
use exact_units::Ppm;
use shrink_wrap::prelude::*;

fn column(kind: KindOwned) -> ColumnOwned {
    ColumnOwned {
        name: "a".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind,
    }
}

fn number(stored: Stored) -> KindOwned {
    KindOwned::Number { stored }
}

/// A table of one column of numbers at `table`.
fn table(table: u16, said: Option<u64>) -> Expected {
    Expected::new(table, &[column(number(Stored::F64))], said)
}

fn block(table: u16, rows: usize) -> BlockOwned {
    BlockOwned { table, columns: vec![CellsOwned::numbers(vec![0.0; rows])] }
}

fn cells(values: ValuesOwned) -> CellsOwned {
    CellsOwned { missing: Vec::new(), values }
}

#[test]
fn tables_come_in_their_order_and_whole() {
    let mut check = BlockCheck::new(vec![table(1, Some(3)), table(4, None), table(6, Some(0))]);
    assert_eq!(check.block(&block(4, 1)), Err(Breach::Short { rows: 0, said: 3 }));
    assert_eq!(check.block(&block(1, 2)), Ok(2));
    assert_eq!(check.end(), Err(Breach::Short { rows: 2, said: 3 }));
    assert_eq!(check.block(&block(1, 2)), Err(Breach::TooMany { what: What::Row, has: 4, max: 3 }));
    assert_eq!(check.block(&block(1, 1)), Ok(1));
    assert_eq!(check.block(&block(4, 5)), Ok(5));
    assert_eq!(check.block(&block(1, 1)), Err(Breach::NoPlace(What::Table)), "a table that is over");
    assert_eq!(check.block(&block(2, 1)), Err(Breach::NoPlace(What::Table)));
    assert_eq!(check.end(), Ok(()));
}

#[test]
fn a_block_has_each_column_with_as_many_rows() {
    let columns = [column(number(Stored::F64)), column(KindOwned::Date)];
    let taken = |columns_of: Vec<CellsOwned>| {
        BlockCheck::new(vec![Expected::new(0, &columns, None)]).block(&BlockOwned { table: 0, columns: columns_of })
    };
    let (one, dates) = (CellsOwned::numbers(vec![1.0]), |n| cells(ValuesOwned::Dates(vec![0; n])));
    assert_eq!(taken(vec![one.clone(), dates(1)]), Ok(1));
    assert_eq!(taken(vec![one.clone()]), Err(Breach::Unfit(What::Column)));
    assert_eq!(taken(vec![one.clone(), dates(2)]), Err(Breach::Cells { column: 1 }));
    assert_eq!(taken(vec![one.clone(), one]), Err(Breach::Cells { column: 1 }));
}

#[test]
fn cells_are_of_their_kind() {
    let choices = KindOwned::Choice { choices: vec!["on".to_owned(), "off".to_owned()] };
    assert!(cells(ValuesOwned::Choices(vec![0, 1])).are_of(&choices));
    assert!(!cells(ValuesOwned::Choices(vec![2])).are_of(&choices));
    assert!(!cells(ValuesOwned::U16(vec![1])).are_of(&number(Stored::I16)));
    assert!(!cells(ValuesOwned::Unknown(40)).are_of(&KindOwned::Text));
    let texts = |ends: &[u32], bytes: &str| cells(ValuesOwned::Texts { ends: ends.to_vec(), bytes: bytes.into() }).are_of(&KindOwned::Text);
    assert!(texts(&[2, 2, 3], "äb"));
    assert!(!texts(&[1, 3], "äb"), "inside a letter");
    assert!(!texts(&[3, 2, 3], "äb"), "back");
    assert!(!texts(&[2], "äb"), "bytes left over");
    assert!(!texts(&[9], "äb"));

    let missing = |values, missing: &[bool]| CellsOwned { missing: missing.to_vec(), values };
    assert!(missing(ValuesOwned::U16(vec![1, 0]), &[false, true]).are_of(&number(Stored::U16)));
    assert!(!missing(ValuesOwned::U16(vec![1, 0]), &[true]).are_of(&number(Stored::U16)));
    assert!(
        !missing(ValuesOwned::F64(vec![1.0]), &[true]).are_of(&number(Stored::F64)),
        "a missing float is NaN"
    );
}

#[test]
fn a_missing_text_is_not_an_empty_one() {
    let texts = CellsOwned::texts([Some("ab"), None, Some("")]).expect("short");
    assert!(texts.are_of(&KindOwned::Text));
    assert_eq!((texts.text(0), texts.text(1), texts.text(2), texts.text(3)), (Some("ab"), None, Some(""), None));
    assert!(CellsOwned::texts([Some("a")]).expect("short").missing.is_empty());
}

#[test]
fn the_largest_block_fits_a_message() {
    let bytes = ValuesOwned::U8(vec![255; BLOCK_BYTES_MAX / 2]);
    let largest = BlockOwned {
        table: 0,
        columns: vec![CellsOwned { missing: vec![true; BLOCK_BYTES_MAX / 2], values: bytes }],
    };
    let mut check = BlockCheck::new(vec![Expected::new(0, &[column(number(Stored::U8))], None)]);
    assert_eq!(check.block(&largest), Ok(BLOCK_BYTES_MAX as u64 / 2));
    let sent = largest.to_ww_bytes_owned().expect("encodes");
    assert!(sent.len() < eventfull_module_api::MESSAGE_MAX, "{} bytes", sent.len());
    assert_eq!(BlockOwned::from_ww_bytes_owned(&sent).expect("decodes"), largest);

    let max = BLOCK_BYTES_MAX as u64;
    let more = block(0, BLOCK_BYTES_MAX / 8 + 1);
    assert_eq!(check.block(&more), Err(Breach::TooMany { what: What::Block, has: max + 8, max }));
}

#[test]
fn progress_or_rows_keep_a_job_going() {
    let mut idle = IdleCheck::default();
    for done in (0..=1_000_000).step_by(1000) {
        idle.step(false, Some(Ppm::new(done))).expect("it gets on");
    }
    for _ in 0..IDLE_STEPS_MAX - 1 {
        idle.step(false, Some(Ppm::new(1_000_000))).expect("not yet");
    }
    idle.step(true, None).expect("rows start it anew");
    // back and forth is no progress
    let last = (1..=IDLE_STEPS_MAX)
        .map(|n| idle.step(false, Some(Ppm::new(n % 2 * 1_000_000))))
        .find(Result::is_err);
    assert_eq!(last, Some(Err(Breach::Idle)));
    assert_eq!(IdleCheck::default().step(true, Some(Ppm::new(1_000_001))), Err(Breach::Number(What::Progress)));
}
