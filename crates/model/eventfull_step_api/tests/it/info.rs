//! What a module says of its steps, checked.

use eventfull_module_api::Shape;
use eventfull_step_api::{DrawnAs, KindNeeded, StepInfoOwned, Steps, StepsOwned};
use eventfull_table_api::{ENTRIES_MAX, EntriesError, EntryPart, MadeByOwned};
use futures_lite::future::block_on;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;

use crate::baseline::Baseline;
use crate::module::{Module, Work, shape};

fn bytes(steps: Vec<StepInfoOwned>) -> Vec<u8> {
    StepsOwned { steps }.to_ww_bytes_owned().expect("encodes")
}

fn refused(change: impl FnOnce(&mut StepInfoOwned)) -> EntriesError {
    let mut changed = StepInfoOwned { id: "second".to_owned(), ..Baseline.info() };
    change(&mut changed);
    Steps::read(&bytes(vec![Baseline.info(), changed])).expect_err("refused")
}

#[test]
fn a_shape_gives_its_steps() {
    let shape_owned = block_on(eventfull_module_api::Module::shape(&Module::new(), &CallContext::local())).expect("a shape");
    let bytes = shape_owned.to_ww_bytes_owned().expect("encodes");
    let steps = Steps::of(&Shape::read(&bytes).expect("a shape an app accepts")).expect("steps an app accepts");
    let ids: Vec<_> = steps.steps.iter().map(|step| step.expect("decodes").id).collect();
    assert_eq!(ids, ["baseline", "bands"]);

    let made_by = MadeByOwned::new(&shape_owned, "bands", &[]);
    assert_eq!((made_by.module.as_str(), made_by.version.as_str()), ("org.example.steps", "1.2.0"));

    let no_group = shape(&StepsOwned { steps: vec![Baseline.info()] }, Vec::new())
        .to_ww_bytes_owned()
        .expect("encodes");
    let missing = EntriesError::Entry { at: 0, part: EntryPart::Settings };
    assert_eq!(Steps::of(&Shape::read(&no_group).expect("a shape")), Err(missing));
}

#[test]
fn every_part_is_checked() {
    let part = |part| EntriesError::Entry { at: 1, part };
    assert_eq!(refused(|s| s.id = "Second".to_owned()), part(EntryPart::Id));
    assert_eq!(refused(|s| s.id = "baseline".to_owned()), EntriesError::Twice { at: 1 });
    assert_eq!(refused(|s| s.label.clear()), part(EntryPart::Label));
    assert_eq!(refused(|s| s.about = "x".repeat(301)), part(EntryPart::About));
    assert_eq!(refused(|s| s.menu = "a\u{202e}b".to_owned()), part(EntryPart::Menu));
    assert_eq!(refused(|s| s.settings.push(s.settings[0].clone())), part(EntryPart::Settings));
}

#[test]
fn every_input_is_checked() {
    let inputs = EntriesError::Entry { at: 1, part: EntryPart::Inputs };
    assert_eq!(refused(|s| s.inputs.clear()), inputs);
    assert_eq!(refused(|s| s.inputs[0].tables_min = 0), inputs, "a step works on a table");
    assert_eq!(refused(|s| s.inputs[0].tables_min = 2), inputs);
    assert_eq!(refused(|s| s.inputs[0].needs.clear()), inputs);
    assert_eq!(refused(|s| s.inputs[0].needs[1].columns_min = 2), inputs);
    assert_eq!(refused(|s| s.inputs[0].needs[1].kind = KindNeeded::Unknown(9)), inputs);
    assert_eq!(refused(|s| s.inputs[0].tables_max = 257), inputs);
}

#[test]
fn every_drawn_setting_is_checked() {
    let drawn = EntriesError::Entry { at: 1, part: EntryPart::Drawn };
    assert_eq!(refused(|s| s.drawn[0].group = "org.example.other".to_owned()), drawn);
    assert_eq!(refused(|s| s.drawn[0].field = "the mask".to_owned()), drawn);
    assert_eq!(refused(|s| s.drawn[0].shape = DrawnAs::Unknown(7)), drawn);
    assert_eq!(refused(|s| s.drawn[0].items_max = 0), drawn);
    assert_eq!(refused(|s| s.drawn[0].items_max = 1025), drawn);
    assert_eq!(refused(|s| s.drawn[0].input = 1), drawn);
    assert_eq!(refused(|s| s.drawn[0].across = 2), drawn);
    assert_eq!(refused(|s| s.inputs[0].needs[0].columns_max = 2), drawn, "two axes across");
    assert_eq!(refused(|s| s.drawn.push(s.drawn[0].clone())), drawn);
}

#[test]
fn the_number_of_steps_is_bounded() {
    assert_eq!(Steps::read(&bytes(vec![])), Err(EntriesError::Number { len: 0 }));
    let many = (0..=ENTRIES_MAX).map(|n| StepInfoOwned { id: format!("s{n}"), ..Baseline.info() }).collect();
    assert_eq!(Steps::read(&bytes(many)), Err(EntriesError::Number { len: ENTRIES_MAX + 1 }));
}

#[test]
fn broken_bytes_never_panic() {
    let good = bytes(vec![Baseline.info()]);
    for len in 0..good.len() {
        assert!(Steps::read(&good[..len]).is_err(), "cut at {len}");
    }
    for at in 0..good.len() * 8 {
        let mut flipped = good.clone();
        flipped[at / 8] ^= 1 << (at % 8);
        drop(Steps::read(&flipped));
    }
}
