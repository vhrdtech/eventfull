//! Rows cut into blocks.

use eventfull_table_api::{BLOCK_BYTES_MAX, BlockCheck, CellsOwned, ColumnOwned, Expected, KindOwned, Role, Stored, ValuesOwned, blocks};

fn column(kind: KindOwned) -> ColumnOwned {
    ColumnOwned {
        name: "a".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind,
    }
}

#[test]
fn many_rows_come_whole_in_small_blocks() {
    let rows = 300_000_u32;
    let numbers: Vec<f64> = (0..rows).map(f64::from).collect();
    // the last rows are much longer than the first ones, so the first guess of a cut is wrong
    let texts: Vec<Option<String>> = (0..rows).map(|n| (n % 7 != 0).then(|| "ä".repeat(if n > 299_000 { 900 } else { 1 }))).collect();
    let cells = vec![
        CellsOwned::numbers(numbers.clone()),
        CellsOwned::texts(texts.iter().map(Option::as_deref)).expect("short"),
    ];
    let blocks = blocks(3, cells);
    assert!(blocks.len() > 4, "{}", blocks.len());

    let columns = [column(KindOwned::Number { stored: Stored::F64 }), column(KindOwned::Text)];
    let mut check = BlockCheck::new(vec![Expected::new(3, &columns, Some(u64::from(rows)))]);
    let (mut read, mut said) = (Vec::new(), Vec::new());
    for block in &blocks {
        let rows = check.block(block).expect("a block of the table") as usize;
        read.extend_from_slice(block.columns[0].as_numbers().expect("numbers"));
        said.extend((0..rows).map(|at| block.columns[1].text(at).map(str::to_owned)));
    }
    check.end().expect("whole");
    assert_eq!(read, numbers);
    assert_eq!(said, texts);
}

#[test]
fn no_rows_are_no_block_and_odd_columns_stay() {
    assert_eq!(blocks(0, vec![CellsOwned::numbers(Vec::new())]), []);
    assert_eq!(blocks(0, Vec::new()), []);
    let odd = vec![CellsOwned::numbers(vec![1.0]), CellsOwned::numbers(Vec::new())];
    assert_eq!(blocks(0, odd.clone())[0].columns, odd, "a check refuses it");
    let long = CellsOwned::texts([Some("a".repeat(BLOCK_BYTES_MAX).as_str())]).expect("short");
    assert_eq!(blocks(0, vec![long]).len(), 1);
}

#[test]
fn a_part_keeps_what_is_missing() {
    let cells = CellsOwned {
        missing: vec![false, true, false],
        values: ValuesOwned::U16(vec![1, 0, 3]),
    };
    let part = cells.part(1..9);
    assert_eq!(part, CellsOwned { missing: vec![true, false], values: ValuesOwned::U16(vec![0, 3]) });
    assert!(cells.part(7..9).values.is_empty());
}
