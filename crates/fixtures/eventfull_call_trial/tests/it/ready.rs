//! What the host refuses before anything starts.

use eventfull_call_api::{CallInfoOwned, CalledFault, CallsError, CallsOwned, ClickedOwned};
use eventfull_call_host::{CallOff, Ready};
use eventfull_call_module::value;
use eventfull_call_trial::EraseSettings;
use eventfull_module_api::{ColumnOwned, GroupValueOwned, INITIAL_MAX, RunsOwned, ShapeOwned};
use eventfull_module_host::ModuleFile;
use eventfull_program_testkit::Installed;
use shrink_wrap::prelude::*;

use crate::{HONEST, RELAY};

/// The file of the honest module, with its shape changed.
fn file(change: impl FnOnce(&mut ShapeOwned)) -> ModuleFile {
    let mut file = Installed::new(HONEST, RELAY).file;
    change(&mut file.shape);
    file
}

fn off(file: &ModuleFile, entry: &str, clicked: ClickedOwned) -> CallOff {
    let off = Ready::of(file, entry, clicked).unwrap_err();
    assert!(!off.to_string().is_empty(), "{off:?} says nothing");
    off
}

#[test]
fn only_an_entry_of_the_module_that_calls_it_is_ready() {
    let file = file(|shape| {
        let send = shape.entries.iter_mut().find(|entry| entry.id == "send").unwrap();
        send.runs = RunsOwned::Host {
            command: "view.open".into(),
            arguments: vec![],
            takes_clicked: false,
        };
    });
    assert_eq!(off(&file, "other", ClickedOwned::Nothing), CallOff::NoEntry);
    assert_eq!(off(&file, "send", ClickedOwned::Nothing), CallOff::NoCall);
}

#[test]
fn a_table_without_the_columns_of_the_entry_is_not_called() {
    let file = file(|_| {});
    let columns = vec![ColumnOwned { name: "load current".into(), unit: "A".into() }];
    assert_eq!(off(&file, "count", ClickedOwned::Table { columns, rows: None }), CallOff::Unfit);
    assert_eq!(off(&file, "count", ClickedOwned::Nothing), CallOff::Unfit);
    assert_eq!(off(&file, "count", ClickedOwned::Newer(77)), CallOff::Unfit);
}

#[test]
fn a_list_of_calls_that_breaks_a_rule_turns_every_call_off() {
    let with = |calls: Vec<CallInfoOwned>| file(|shape| shape.serves[0].about = CallsOwned { calls }.to_ww_bytes_owned().unwrap());
    let info = |name: &str| CallInfoOwned { name: name.into(), settings: vec![] };
    assert!(matches!(
        off(&with(vec![]), "send", ClickedOwned::Nothing),
        CallOff::Calls(CallsError::Number { len: 0 })
    ));
    assert!(matches!(off(&with(vec![info("send"); 2]), "send", ClickedOwned::Nothing), CallOff::Calls(_)));
    let cut = file(|shape| shape.serves[0].about.truncate(1));
    off(&cut, "send", ClickedOwned::Nothing);
}

#[test]
fn a_call_takes_the_settings_it_names_and_no_others() {
    let file = file(|_| {});
    let ready = || Ready::of(&file, "erase", ClickedOwned::Nothing).unwrap();
    assert_eq!(ready().groups(), ["tech.vhrd.call-trial.erase"]);
    assert_eq!(ready().called().settings, [value(&EraseSettings::default()).unwrap()]);
    let other = GroupValueOwned { group: "org.example.other".into(), value: vec![] };
    let large = GroupValueOwned {
        group: ready().groups()[0].clone(),
        value: vec![0; INITIAL_MAX + 1],
    };
    for settings in [vec![], vec![other]] {
        let refused = ready().with_settings(settings).unwrap_err();
        assert!(matches!(refused, CallOff::Settings(_)), "{refused:?}");
    }
    assert_eq!(ready().with_settings(vec![large]).unwrap_err(), CallOff::Called(CalledFault::Settings));
}
