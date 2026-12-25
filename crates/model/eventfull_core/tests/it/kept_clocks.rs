//! The limit on the clocks kept of one run ([KEPT_CLOCKS_MAX], CORE-235).

use eventfull_core::*;
use eventfull_time::{ClockKey, Tick};

use crate::entries::ACTOR;
use crate::model::begun;
use crate::round_trip::run;
use crate::slots::kept_clock;

/// The clocks of `keys` kept of run `of`.
fn clocks(of: u8, keys: std::ops::Range<usize>) -> Vec<KeptClock> {
    keys.map(|key| KeptClock { key: ClockKey(key as u64), ..kept_clock(run(of)) }).collect()
}

fn mirror() -> CallOwned {
    CallOwned::SetMirror(SetMirrorOwned { path: "m".to_owned(), tracks: None })
}

const FULL: Refusal = Refusal::User(UserRefusal::OverLimit(Limit::KeptClocks));

#[test]
fn a_run_with_no_room_refuses_only_a_clock_more() {
    let mut m = begun();
    assert_eq!(m.check_clocks(&clocks(1, 0..KEPT_CLOCKS_MAX)), Ok(()));
    assert_eq!(m.check_clocks(&clocks(1, 0..KEPT_CLOCKS_MAX + 1)), Err(FULL), "in one entry");
    m.apply_keeping(Tick(1), ACTOR, &mirror(), &clocks(1, 0..KEPT_CLOCKS_MAX)).expect("applied");
    assert_eq!(m.check_clocks(&clocks(1, KEPT_CLOCKS_MAX..KEPT_CLOCKS_MAX + 1)), Err(FULL), "in a later one");
    assert_eq!(m.check_clocks(&clocks(1, 0..KEPT_CLOCKS_MAX)), Ok(()), "those it has");
    assert_eq!(m.check_clocks(&clocks(2, 0..KEPT_CLOCKS_MAX)), Ok(()), "of another run");
    assert_eq!(m.kept_clocks_over(), 0);
}

/// What a file holds past the limit is counted, and costs neither the entry nor the clocks kept before.
#[test]
fn an_entry_read_with_too_many_clocks_is_applied_without_them() {
    let mut m = begun();
    let last = KEPT_CLOCKS_MAX - 1;
    // the greatest key first: it stays for having come first
    m.apply_keeping(Tick(1), ACTOR, &mirror(), &clocks(1, 9999..10_000)).expect("applied");
    m.apply_keeping(Tick(1), ACTOR, &mirror(), &clocks(1, 0..last + 7)).expect("applied");
    let kept = m.state.kept.get(&run(1)).expect("kept");
    assert_eq!((kept.clocks.len(), kept.room(), m.kept_clocks_over()), (KEPT_CLOCKS_MAX, 0, 7));
    assert!(kept.clock(ClockKey(9999)).is_some() && kept.clock(ClockKey(last as u64 - 1)).is_some());
    assert!(kept.clock(ClockKey(last as u64)).is_none(), "past the limit");
    assert_eq!(m.state.mirrors.len(), 1, "the calls are applied");
}

#[test]
fn a_slot_with_too_many_clocks_gives_the_first() {
    let mut slots = begun().slots();
    let of = SlotOwned::Clocks(ClocksSlotOwned { clocks: clocks(1, 0..KEPT_CLOCKS_MAX + 5), trimmed: false });
    slots.push((SlotKey::Clocks(run(1)), of));
    let m = ProjectModel::from_slots(begun().project, slots).expect("reads");
    let kept = m.state.kept.get(&run(1)).expect("kept");
    assert_eq!(kept.clocks, clocks(1, 0..KEPT_CLOCKS_MAX));
    assert_eq!(m.kept_clocks_over(), 5);
}

fn compact(runs: Vec<RunId>, clocks: Vec<KeptClock>) -> CallOwned {
    CallOwned::Compact(CompactOwned { runs, clocks, forgets: Vec::new() })
}

/// [begun] with run 1 hidden.
fn hidden() -> ProjectModel {
    let mut m = begun();
    m.apply(Tick(1), ACTOR, &CallOwned::DeleteRun(RunOnly { run: run(1) })).expect("hidden");
    m
}

/// A run named again and again is one run, and its clocks past the limit are counted once.
#[test]
fn a_compact_keeps_the_first_clocks_of_each_run() {
    let mut m = hidden();
    let given = [clocks(2, 0..9), clocks(1, 0..KEPT_CLOCKS_MAX + 3)].concat();
    m.apply(Tick(1), ACTOR, &compact(vec![run(1); 1000], given)).expect("compacted");
    let state = m.state.runs.get(&run(1)).expect("known");
    assert!(state.removed);
    assert_eq!(state.clocks, clocks(1, 0..KEPT_CLOCKS_MAX));
    assert_eq!(m.kept_clocks_over(), 3);
}

#[test]
fn a_compact_that_names_an_unknown_run_changes_nothing() {
    let mut m = hidden();
    let refused = m.apply(Tick(1), ACTOR, &compact(vec![run(1), run(9)], clocks(1, 0..2)));
    assert_eq!(refused, Err(Refusal::Missing(Missing::Run(run(9)))));
    assert_eq!(m.state, hidden().state);
}

#[test]
fn a_run_slot_with_too_many_clocks_gives_the_first() {
    let mut m = hidden();
    m.apply(Tick(1), ACTOR, &compact(vec![run(1)], clocks(1, 0..1))).expect("compacted");
    let mut slots = m.slots();
    for (_, slot) in &mut slots {
        if let SlotOwned::Run(r) = slot
            && !r.clocks.is_empty()
        {
            r.clocks = clocks(1, 0..KEPT_CLOCKS_MAX + 5);
        }
    }
    let m = ProjectModel::from_slots(m.project, slots).expect("reads");
    assert_eq!(m.state.runs.get(&run(1)).expect("known").clocks, clocks(1, 0..KEPT_CLOCKS_MAX));
    assert_eq!(m.kept_clocks_over(), 5);
}
