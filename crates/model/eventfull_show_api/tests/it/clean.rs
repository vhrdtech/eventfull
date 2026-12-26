//! Answers with texts that mislead, texts too long, counts that do not fit.

use eventfull_show_api::{
    DETAILS_MAX, DetailRowOwned, ROW_NAME_MAX, SUMMARY_ROWS_MAX, ShownBatchOwned, ShownFault, ShownItemOwned, ShownValueOwned,
    SummaryOwned, TEXT_MAX, UNIT_MAX,
};

fn row(name: &str, value: &str) -> DetailRowOwned {
    DetailRowOwned { name: name.into(), value: value.into(), unit: String::new() }
}

/// The only item of an answer to a batch of one, cleaned.
fn cleaned(item: ShownItemOwned) -> Result<ShownItemOwned, ShownFault> {
    let mut items = ShownBatchOwned { items: vec![item] }.cleaned(1)?.items;
    Ok(items.pop().expect("one item"))
}

#[test]
fn another_number_of_items_is_no_answer() {
    let two = ShownBatchOwned { items: vec![ShownItemOwned::of("a"), ShownItemOwned::of("b")] };
    assert_eq!(two.clone().cleaned(3), Err(ShownFault::Items { has: 2, due: 3 }));
    assert_eq!(two.clone().cleaned(1), Err(ShownFault::Items { has: 2, due: 1 }));
    assert_eq!(two.clone().cleaned(2), Ok(two));
}

#[test]
fn texts_lose_what_misleads() {
    let item = cleaned(ShownItemOwned {
        short: "a\u{202e}b".into(),
        row: Some("\u{200b} ".into()),
        details: vec![row("na\u{2066}me", "one\n\ttwo\u{7}")],
        ..ShownItemOwned::of("  line\r\nbreak\u{feff}  ")
    });
    let item = item.expect("within the limits");
    assert_eq!(item.label, "line break");
    assert_eq!(item.short, "ab");
    assert_eq!(item.row, None, "a row without a name is none");
    assert_eq!(item.details, [row("name", "one two")]);
}

#[test]
fn texts_are_cut_to_their_limits_at_a_character() {
    let long = "\u{e4}".repeat(TEXT_MAX);
    let item = cleaned(ShownItemOwned {
        row: Some(long.clone()),
        value: Some(ShownValueOwned { number: 1.0, unit: long.clone() }),
        details: vec![row(&long, &long)],
        ..ShownItemOwned::of(long)
    });
    let item = item.expect("within the limits");
    assert_eq!(item.label.len(), TEXT_MAX);
    assert_eq!(item.row.map(|row| row.len()), Some(ROW_NAME_MAX));
    assert_eq!(item.value.map(|value| value.unit.len()), Some(UNIT_MAX));
    assert!(item.details.iter().all(|row| row.name.len() == TEXT_MAX && row.value.len() == TEXT_MAX));
}

#[test]
fn a_number_that_is_none_is_no_value() {
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let value = Some(ShownValueOwned { number, unit: "V".into() });
        let item = cleaned(ShownItemOwned { value, ..ShownItemOwned::of("x") });
        assert_eq!(item.expect("shown without it").value, None);
    }
}

#[test]
fn a_card_holds_so_many_rows() {
    let rows = vec![row("a", "b"); DETAILS_MAX + 1];
    let fault = |max| ShownFault::Rows { has: DETAILS_MAX + 1, max };
    let item = ShownItemOwned { details: rows.clone(), ..ShownItemOwned::of("x") };
    assert_eq!(cleaned(item), Err(fault(DETAILS_MAX)));
    assert_eq!(SummaryOwned { rows }.cleaned(), Err(fault(SUMMARY_ROWS_MAX)));
    assert_eq!(fault(DETAILS_MAX).to_string(), "33 rows, at most 32 fit the card");
}
