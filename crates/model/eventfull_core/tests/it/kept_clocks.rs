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
