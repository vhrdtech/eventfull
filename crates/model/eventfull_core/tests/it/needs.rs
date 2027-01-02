//! Needs: what a project says its readers must know, kept for good.

use eventfull_core::*;

use crate::entries::{ACTOR, PROJECT};

fn need(name: &str) -> CallOwned {
    CallOwned::Need(NeedOwned { name: name.to_owned() })
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> Result<EntryRef, Refusal> {
    m.apply(Tick(0), ACTOR, call).map(|(at, _)| at)
}

/// A need raises the wire the project states, through its slots too, and a project without one states what it did.
#[test]
fn a_need_stays_through_the_slots_and_states_its_wire() {
    let mut m = ProjectModel::new(PROJECT);
    assert_eq!(m.wire(), WIRE_WITHOUT_BLOBS);
    assert!(
        !m.slots().iter().any(|(key, _)| *key == SlotKey::Needs),
        "a project without needs has no slot of them"
    );
    let at = apply(&mut m, &need("fine-clocks")).expect("taken");
    assert!(m.changed_slots(at).contains(&SlotKey::Needs));
    apply(&mut m, &need("fine-clocks")).expect("said again");
    apply(&mut m, &need("b.2")).expect("taken");
    let compacted = m.compacted();
    for m in [&m, &compacted] {
        assert!(m.state.needs.iter().eq(["b.2", "fine-clocks"]), "{:?}", m.state.needs);
        assert_eq!(m.wire(), WIRE_OF_NEEDS);
    }
    assert_eq!(need("fine-clocks").wire(), WIRE_OF_NEEDS);
    assert!(!reads_wire(WIRE_OF_HELD_IN_MEMORY, Some(m.wire())), "a build before needs refuses it");
}

/// Neither the undo stack nor an undo that names it takes a need back.
#[test]
fn no_undo_takes_a_need_back() {
    let mut m = ProjectModel::new(PROJECT);
    let at = apply(&mut m, &need("fine-clocks")).expect("taken");
    assert_eq!(m.undo_next(ACTOR.id), None);
    assert_eq!(apply(&mut m, &CallOwned::Undo(Undo { of: at })), Err(Refusal::NotUndoable { of: at }));
    assert!(m.state.needs.contains("fine-clocks"));
}

#[test]
fn a_bad_name_and_one_too_many_are_refused() {
    let mut m = ProjectModel::new(PROJECT);
    let refused = |why| Err(Refusal::User(UserRefusal::Need(why)));
    for name in ["", "Fine", "a b", "a\n", "é", &"a".repeat(NEED_BYTES_MAX + 1)] {
        assert_eq!(apply(&mut m, &need(name)), refused(NeedRefusal::BadName), "{name:?}");
    }
    for n in 0..NEEDS_MAX {
        apply(&mut m, &need(&format!("n{n}"))).expect("taken");
    }
    assert_eq!(apply(&mut m, &need("more")), refused(NeedRefusal::TooMany));
    apply(&mut m, &need("n0")).expect("one it has");
    let slot = SlotOwned::Needs(NeedsSlotOwned { names: vec!["A B".to_owned()] });
    assert_eq!(ProjectModel::from_slots(PROJECT, [(SlotKey::Needs, slot)]).err(), Some(SlotKey::Needs));
}
