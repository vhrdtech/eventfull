//! Batches and answers written and read back.

use eventfull_show_api::{
    BATCH_BYTES_MAX, BatchItemOwned, BatchOwned, Colour, DetailRowOwned, ITEM_BYTES_MAX, ITEMS_MAX, Severity, ShownBatchOwned,
    ShownItemOwned, ShownValueOwned,
};
use shrink_wrap::prelude::*;

fn batch(items: usize, bytes: usize) -> BatchOwned {
    BatchOwned {
        ty: None,
        digits: 3,
        items: vec![BatchItemOwned { flags: 1, payload: vec![7; bytes] }; items],
    }
}

#[test]
fn a_batch_and_its_answer_read_back() {
    let asked = batch(2, 3);
    let bytes = asked.to_ww_bytes_owned().expect("writes");
    assert_eq!(BatchOwned::from_ww_bytes_owned(&bytes), Ok(asked));

    let shown = ShownBatchOwned {
        items: vec![
            ShownItemOwned {
                short: "rd".into(),
                colour: Some(Colour::Teal),
                severity: Severity::Error,
                row: Some("sensor".into()),
                value: Some(ShownValueOwned { number: 2.5, unit: "V".into() }),
                details: vec![DetailRowOwned {
                    name: "Address".into(),
                    value: "0x48".into(),
                    unit: String::new(),
                }],
                ..ShownItemOwned::of("read 2.5 V")
            },
            ShownItemOwned::of("idle"),
        ],
    };
    let bytes = shown.to_ww_bytes_owned().expect("writes");
    assert_eq!(ShownBatchOwned::from_ww_bytes_owned(&bytes), Ok(shown));
}

#[test]
fn a_batch_over_a_limit_does_not_fit() {
    assert!(batch(ITEMS_MAX, 1).fits());
    assert!(!batch(ITEMS_MAX + 1, 1).fits(), "too many items");
    assert!(batch(1, ITEM_BYTES_MAX).fits());
    assert!(!batch(1, ITEM_BYTES_MAX + 1).fits(), "an item too large");
    let full = BATCH_BYTES_MAX / ITEM_BYTES_MAX;
    assert!(batch(full, ITEM_BYTES_MAX).fits());
    assert!(!batch(full + 1, ITEM_BYTES_MAX).fits(), "too large together");
}

#[test]
fn a_colour_goes_by_its_name_and_its_category() {
    for (at, colour) in (0..).zip(Colour::ALL) {
        assert_eq!(colour.category(), Some(at));
        assert_eq!(Colour::of_category(at), Some(colour));
        assert_eq!(Colour::of_name(colour.name().expect("a known one")), Some(colour));
    }
    assert_eq!(Colour::of_category(6), None);
    assert_eq!(Colour::of_name("#ff0000"), None, "a raw colour is no name");
    assert_eq!(Colour::of_name("red"), None, "red says that something is wrong");
}
