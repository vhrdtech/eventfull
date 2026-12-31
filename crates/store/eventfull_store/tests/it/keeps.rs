//! Keep rules in a project file (CORE-277): the wire version the file states for them.

use eventfull_core::{CallOwned, KeepRule, KeepWindow, SetKeepRule, WIRE_OF_KEEP_RULES, WIRE_OF_WITHHELD_PUTS, WireVersion, reads_wire};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::{Bytes, Nanos};

use crate::common::{self, project_path};

/// A project whose tracks never had a rule is written for the builds that read it before. From the first rule on it states
/// the wire of keep rules, also once the rule is off: an older build refuses it by name.
#[test]
fn an_older_build_reads_a_project_until_a_track_has_a_keep_rule() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let states = || crate::format::wire_of(&std::fs::read(&path).expect("the file")).expect("a wire");
    let last = || crate::format::wire_of(&crate::format::pieces(&std::fs::read(&path).expect("the file")).pop().expect("a piece"));
    let store = Store::open(&path, StoreOptions::deterministic()).expect("opens");
    let mut w = store.begin_run(&common::run_record(1), RunOptions::deterministic()).expect("begins");
    w.add_clock(&common::clock(common::HOST, "host")).expect("a clock");
    let mut events = w.add_events_track(&common::state_track()).expect("a track");
    events.push(Tick(1), Tick(1), 0, &[1]).expect("pushed");
    drop(events);
    let track = common::state_id();
    let run = w.id();
    store.cut().expect("cut");
    assert!(last().is_some_and(|w| w < WIRE_OF_WITHHELD_PUTS), "no rule yet: {:?}", last());
    let window = KeepWindow { age: Some(Nanos::new(1)), bytes: None };
    let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(0));
    for rule in [Some(rule), None] {
        store.call(CallOwned::SetKeepRule(SetKeepRule { run, track, rule })).expect("set");
    }
    store.cut().expect("cut");
    w.close(CloseAs::Closed).expect("closes");
    store.close().expect("closes");
    assert_eq!((states(), last()), (WIRE_OF_KEEP_RULES, Some(WIRE_OF_KEEP_RULES)));
    for older in [WIRE_OF_WITHHELD_PUTS, WireVersion::new(4, 23)] {
        assert!(!reads_wire(older, Some(states())), "{older:?}");
    }
    assert_eq!(check(&path, &StoreOptions::deterministic()).expect("checks").verdict(), Verdict::Whole);
}
