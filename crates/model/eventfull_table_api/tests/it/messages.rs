//! What one message holds: tables, conditions, notes, reasons.

use eventfull_module_api::{GroupValueOwned, MESSAGE_MAX};
use eventfull_table_api::{
    Breach, COLUMNS_MAX, CONDITIONS_MAX, ColumnAt, ColumnOwned, ConditionOwned, ConditionValueOwned, JobErrorOwned, KindOwned, MadeByOwned,
    NAME_MAX, NOTES_MAX, NoteLevel, NoteOwned, Place, Places, Role, SENTENCE_MAX, Stored, TEXTS_BYTES_MAX, Tally, What, is_entry_id, name,
    sentence,
};
use shrink_wrap::prelude::*;

fn column(name: &str) -> ColumnOwned {
    ColumnOwned {
        name: name.to_owned(),
        unit: "V".to_owned(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::F64 },
    }
}

fn columns(change: impl FnOnce(&mut Vec<ColumnOwned>)) -> Result<(), Breach> {
    let mut columns = vec![column("a"), column("b")];
    change(&mut columns);
    Tally::default().columns(&columns.iter().collect::<Vec<_>>())
}

#[test]
fn columns_are_checked_against_each_other() {
    assert_eq!(columns(|_| {}), Ok(()));
    assert_eq!(columns(|c| c.clear()), Err(Breach::TooFew(What::Column)));
    assert_eq!(columns(|c| c[1].name = "a".to_owned()), Err(Breach::Twice(What::Column)));
    assert_eq!(columns(|c| c[1].name = "x".repeat(NAME_MAX + 1)), Err(Breach::Text(What::Column)));
    assert_eq!(columns(|c| c[1].unit = "\u{200b}".to_owned()), Err(Breach::Text(What::Unit)));
    assert_eq!(columns(|c| c[1].role = Role::ErrorOf(0)), Ok(()));
    assert_eq!(columns(|c| c[1].role = Role::ErrorOf(2)), Err(Breach::NoPlace(What::Role)));
    assert_eq!(columns(|c| c[1].role = Role::ErrorOf(1)), Err(Breach::Unfit(What::Role)), "an error of itself");
    let other_unit = |c: &mut Vec<ColumnOwned>| (c[1].role, c[1].unit) = (Role::ErrorOf(0), "mV".to_owned());
    assert_eq!(columns(other_unit), Err(Breach::Unfit(What::Role)));
    assert_eq!(columns(|c| c[1].role = Role::Unknown(9)), Err(Breach::Newer(What::Role)));
}

#[test]
fn the_kind_of_a_column_is_checked() {
    assert_eq!(columns(|c| c[1].kind = KindOwned::Unknown(9)), Err(Breach::Newer(What::Column)));
    assert_eq!(columns(|c| c[1].kind = KindOwned::Text), Err(Breach::Unfit(What::Unit)), "a text has no unit");
    let choice = |choices: &[&str]| KindOwned::Choice { choices: choices.iter().map(|c| (*c).to_owned()).collect() };
    let with = |kind| columns(|c| (c[1].unit, c[1].kind) = (String::new(), kind));
    assert_eq!(with(choice(&["on", "off"])), Ok(()));
    assert_eq!(with(choice(&["on", "on"])), Err(Breach::Twice(What::Choice)));
    assert_eq!(with(choice(&[])), Err(Breach::TooFew(What::Choice)));
}

#[test]
fn a_count_holds_for_all_tables_of_a_message() {
    let half: Vec<ColumnOwned> = (0..=COLUMNS_MAX / 2).map(|n| column(&format!("c{n}"))).collect();
    let half: Vec<_> = half.iter().collect();
    let mut tally = Tally::default();
    assert_eq!(tally.columns(&half), Ok(()));
    let (has, max) = (COLUMNS_MAX as u64 + 2, COLUMNS_MAX as u64);
    assert_eq!(tally.columns(&half), Err(Breach::TooMany { what: What::Column, has, max }));

    let condition = |n| ConditionOwned {
        name: format!("c{n}"),
        value: ConditionValueOwned::Text("on".to_owned()),
    };
    let many: Vec<_> = (0..=CONDITIONS_MAX).map(condition).collect();
    let (has, max) = (CONDITIONS_MAX as u64 + 1, CONDITIONS_MAX as u64);
    assert_eq!(Tally::default().conditions(&many), Err(Breach::TooMany { what: What::Condition, has, max }));
}

#[test]
fn conditions_are_checked() {
    let number = |value| ConditionOwned {
        name: "Laser".to_owned(),
        value: ConditionValueOwned::Number { value, unit: "nm".to_owned() },
    };
    let checked = |conditions: &[ConditionOwned]| Tally::default().conditions(conditions);
    assert_eq!(checked(&[number(532.0)]), Ok(()));
    assert_eq!(checked(&[number(f64::NAN)]), Err(Breach::Number(What::Condition)));
    assert_eq!(checked(&[number(1.0), number(2.0)]), Err(Breach::Twice(What::Condition)));
}

/// The most text a message may hold, as notes, still fits a message.
#[test]
fn the_texts_of_a_message_are_bounded() {
    let note = |len| NoteOwned { level: NoteLevel::Told, place: Place::All, text: "x".repeat(len) };
    let notes = vec![note(SENTENCE_MAX); NOTES_MAX];
    let mut tally = Tally::default();
    assert_eq!(tally.notes(&notes, Places::default()), Ok(()));
    let long: Vec<_> = (0..CONDITIONS_MAX)
        .map(|n| ConditionOwned {
            name: format!("c{n}"),
            value: ConditionValueOwned::Text("x".repeat(SENTENCE_MAX)),
        })
        .collect();
    let refused = tally.conditions(&long).expect_err("too much text");
    assert!(
        matches!(refused, Breach::TooMany { what: What::Texts, max, .. } if max == TEXTS_BYTES_MAX as u64),
        "{refused:?}"
    );
    const { assert!(TEXTS_BYTES_MAX < MESSAGE_MAX / 2 + 1, "room for the numbers beside the texts") };

    let place = Place::Column(ColumnAt { table: 0, column: 2 });
    let wrong = [NoteOwned { place, ..note(1) }];
    let places = Places { tables: &[2], bands: 0 };
    assert_eq!(Tally::default().notes(&wrong, places), Err(Breach::NoPlace(What::Note)));
}

#[test]
fn reasons_are_made_to_show() {
    assert_eq!(sentence("a\nb\u{202e}c"), "a b c");
    let long = sentence(&"ä".repeat(SENTENCE_MAX));
    assert!(long.len() <= SENTENCE_MAX && long.ends_with('…'), "{} bytes", long.len());
    assert_eq!(name(" Probe 7\0 "), "Probe 7 ");
    let shown = JobErrorOwned::Setting {
        group: "a.b".to_owned(),
        field: "x\ny".to_owned(),
        reason: "No\u{7}.".to_owned(),
    }
    .with_sentences();
    assert_eq!(shown.to_string(), "No . (setting x y of a.b)");
    let told = JobErrorOwned::from(Breach::OutOfTurn).to_string();
    assert_eq!(told, "The app broke the contract: a call or an answer that was not due.");
}

#[test]
fn ids_have_their_form() {
    for good in ["baseline", "labspec-ngs", "a1_b"] {
        assert!(is_entry_id(good), "{good}");
    }
    for wrong in ["", "1a", "Baseline", "a.b", "a b", &"a".repeat(129)] {
        assert!(!is_entry_id(wrong), "{wrong}");
    }
}

#[test]
fn what_made_a_table_survives_the_wire() {
    let settings = vec![GroupValueOwned { group: "org.example.a".to_owned(), value: vec![1, 2] }];
    let made_by = MadeByOwned {
        module: "org.example".to_owned(),
        version: "1.2.0".to_owned(),
        entry: "baseline".to_owned(),
        settings,
    };
    let bytes = made_by.to_ww_bytes_owned().expect("encodes");
    assert_eq!(MadeByOwned::from_ww_bytes_owned(&bytes).expect("decodes"), made_by);
}
