#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
use eventfull_call_api::{CALLS_MAX, CONTRACT, CallInfoOwned, Calls, CallsError, CallsOwned};
use eventfull_module_api::{
    CALL_CONTRACT, Effect, EntryOwned, GROUPS_MAX, ID_MAX, NeedsOwned, PlaceOwned, RunsOwned, ServedOwned, SettingsGroupOwned, Shape,
    ShapeOwned,
};
use eventfull_table_api::EntriesError;
use eventfull_table_api::entry::EntryPart;
use shrink_wrap::prelude::*;
use ww_version::{FullVersionOwned, VersionOwned};

/// The settings group of the module.
const GROUP: &str = "tech.vhrd.counters";

fn call(name: &str, settings: &[&str]) -> CallInfoOwned {
    CallInfoOwned {
        name: name.into(),
        settings: settings.iter().map(|&group| group.into()).collect(),
    }
}

/// A module with `calls` whose menu entries run those of `named`.
fn shape(calls: Vec<CallInfoOwned>, named: &[&str]) -> ShapeOwned {
    let entries = named.iter().enumerate().map(|(n, name)| EntryOwned {
        id: format!("entry-{n}"),
        label: "Reset".into(),
        help: "Sets the counters back.".into(),
        places: vec![PlaceOwned::Modules],
        group: 0,
        runs: RunsOwned::Call { name: (*name).into(), effect: Effect::Destructive },
    });
    ShapeOwned {
        module: GROUP.into(),
        label: "Counters".into(),
        version: "1.0.0".into(),
        licence: "MIT".into(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned {
                crate_id: CONTRACT.id.into(),
                version: VersionOwned::new(0, 1, 0),
            },
            wire: CONTRACT.wire,
            about: CallsOwned { calls }.to_ww_bytes_owned().expect("writes"),
        }],
        groups: vec![SettingsGroupOwned {
            id: GROUP.into(),
            label: "Counters".into(),
            model: vec![1],
            initial: vec![],
        }],
        needs: NeedsOwned::default(),
        entries: entries.collect(),
    }
}

/// How many calls are taken of a module, or why none.
fn read(calls: Vec<CallInfoOwned>, named: &[&str]) -> Result<usize, CallsError> {
    let bytes = shape(calls, named).to_ww_bytes_owned().expect("writes");
    let shape = Shape::read(&bytes).expect("a shape");
    Calls::of(&shape).map(|calls| calls.calls.len())
}

const fn wrong(at: usize, part: EntryPart) -> Result<usize, CallsError> {
    Err(CallsError::List(EntriesError::Entry { at, part }))
}

/// The check of a shape knows this contract by its name alone.
#[test]
fn the_contract_is_the_one_a_menu_entry_calls() {
    assert_eq!(CONTRACT.id, CALL_CONTRACT);
    assert_eq!(CONTRACT.id, env!("CARGO_PKG_NAME"));
}

#[test]
fn calls_are_found_by_their_names() {
    let calls = vec![call("reset", &[GROUP]), call("send-again", &[])];
    assert_eq!(read(calls.clone(), &["send-again", "reset", "reset"]), Ok(2));
    let bytes = CallsOwned { calls }.to_ww_bytes_owned().expect("writes");
    let calls = Calls::read(&bytes).expect("reads");
    assert_eq!(calls.find("reset").expect("reads").expect("is there").settings.len(), 1);
    assert_eq!(calls.find("other").expect("reads"), None);
}

#[test]
fn the_number_of_calls_has_its_limits() {
    let many = |len: usize| (0..len).map(|n| call(&format!("c{n}"), &[])).collect();
    assert_eq!(read(many(CALLS_MAX), &[]), Ok(CALLS_MAX));
    for len in [0, CALLS_MAX + 1] {
        assert_eq!(read(many(len), &[]), Err(CallsError::Number { len }));
    }
}

#[test]
fn names_and_settings_of_a_call_have_their_form() {
    for bad in ["", "Reset", "a b", "a.b", "../a", &"a".repeat(ID_MAX + 1)] {
        assert_eq!(read(vec![call("ok", &[]), call(bad, &[])], &[]), wrong(1, EntryPart::Id), "{bad}");
    }
    assert_eq!(
        read(vec![call("a", &[]), call("b", &[]), call("a", &[])], &[]),
        Err(CallsError::List(EntriesError::Twice { at: 2 }))
    );
    for bad in [&["tech.vhrd.other"][..], &[GROUP, GROUP], &["no-id"], &[GROUP; GROUPS_MAX + 1]] {
        assert_eq!(read(vec![call("a", bad)], &[]), wrong(0, EntryPart::Settings), "{bad:?}");
    }
}

#[test]
fn a_menu_entry_runs_only_a_call_of_the_list() {
    assert_eq!(read(vec![call("reset", &[])], &["reset", "erase"]), Err(CallsError::NoCall { entry: 1 }));
}

#[test]
fn a_module_that_serves_no_calls_or_another_line_has_none() {
    let mut other = shape(vec![call("reset", &[])], &[]);
    other.serves[0].wire.line = (other.serves[0].wire.line.0 + 1).into();
    let bytes = other.to_ww_bytes_owned().expect("writes");
    let read = Calls::of(&Shape::read(&bytes).expect("a shape")).map(drop);
    assert_eq!(read, Err(CallsError::List(EntriesError::NotServed)));
}

/// Broken bytes may still be a list; then every name of it has its form.
#[test]
fn broken_bytes_of_calls_never_panic() {
    let good = CallsOwned { calls: vec![call("reset", &[GROUP]), call("send-again", &[])] };
    let good = good.to_ww_bytes_owned().expect("writes");
    for at in 0..good.len() {
        for flip in [0x01, 0x10, 0x80, 0xff] {
            let mut bad = good.clone();
            bad[at] ^= flip;
            if let Ok(calls) = Calls::read(&bad) {
                assert!((1..=CALLS_MAX).contains(&calls.calls.len()), "{calls:?}");
            }
        }
        drop(Calls::read(&good[..at]));
    }
}
