//! Puts withheld and the call that shows them (CORE-259): what it refuses, what undoes it, and what of it a cut keeps.

use eventfull_core::*;
use shrink_wrap::DeserializeShrinkWrapOwned as _;
use shrink_wrap::prelude::*;
use std::collections::BTreeSet;

use crate::entries::{ACTOR, PROJECT, fact};
use crate::model::begun;
use crate::paths::{put as put_path, remove};
use crate::round_trip::{item_at, run};
use crate::thread::{comment, id};

const T: TrackId = TrackId(5);
const U: TrackId = TrackId(6);
/// Who prepares an import: a machine.
const MACHINE: Actor = Actor { id: ActorId(70), session: 0 };
/// The project's own item the tests edit.
const ITEM: u64 = 1000;

fn apply_as(m: &mut ProjectModel, actor: Actor, call: &CallOwned) -> EntryRef {
    m.apply(Tick(0), actor, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> EntryRef {
    apply_as(m, ACTOR, call)
}

fn put_of(r: u8, over: Vec<FactRef>, withheld: bool) -> CallOwned {
    CallOwned::Put(PutOwned {
        run: run(r),
        tracks: vec![T, U],
        range: None,
        over,
        from: None,
        withheld,
    })
}

fn put(m: &mut ProjectModel, r: u8, over: Vec<FactRef>, withheld: bool) -> FactRef {
    match apply_as(m, MACHINE, &put_of(r, over, withheld)) {
        EntryRef::Fact(at) => at,
        EntryRef::Project(_) => panic!("a put goes on its run's facts track"),
    }
}

fn show(show: Vec<FactRef>, hide: Vec<FactRef>) -> ShowPutsOwned {
    ShowPutsOwned { show, hide, items: Vec::new(), paths: Vec::new() }
}

fn withdraw(put: FactRef, tracks: &[TrackId]) -> CallOwned {
    CallOwned::Withdraw(WithdrawOwned { put, tracks: tracks.to_vec() })
}

fn undo(of: EntryRef) -> CallOwned {
    CallOwned::Undo(Undo { of })
}

fn redo(of: EntryRef) -> CallOwned {
    CallOwned::Redo(Redo { of })
}

fn of_puts(why: PutsRefusal) -> Refusal {
    Refusal::User(UserRefusal::Puts(why))
}

/// Runs 1 and 2 closed, run 1 shown, run 2 prepared over it, an item and a value at a path; the two puts.
fn prepared() -> (ProjectModel, FactRef, FactRef) {
    let mut m = begun();
    let old = put(&mut m, 1, Vec::new(), false);
    let new = put(&mut m, 2, vec![old], true);
    apply_as(&mut m, MACHINE, &CallOwned::PutItem(comment(ITEM, None, "old")));
    apply_as(&mut m, MACHINE, &CallOwned::EditPaths(EditPathsOwned { edits: vec![put_path("data/a", 1)] }));
    (m, old, new)
}

/// The runs on track `t`, the lowest layer first.
fn on(m: &ProjectModel, t: TrackId) -> Vec<RunId> {
    m.layers(t).iter().map(|l| l.run).collect()
}

/// Why put `put` is held back, by its slot, which is under one key only.
fn hold(m: &ProjectModel, put: FactRef) -> Option<PutHold> {
    match (m.slot(SlotKey::Put(put)), m.slot(SlotKey::Withheld(put))) {
        (Some(SlotOwned::Put(_)), None) => None,
        (None, Some(SlotOwned::Withheld(w))) => Some(w.hold),
        other => panic!("not one slot of a put: {other:?}"),
    }
}

/// The model a reader makes of the slots alone, through their bytes, is of the same state.
fn assert_carried(m: &ProjectModel, what: &str) {
    let bytes = |s: &SlotOwned| s.to_ww_bytes_owned().expect("encodes");
    let read = |(k, s): (SlotKey, SlotOwned)| (k, SlotOwned::from_ww_bytes_owned(&bytes(&s)).expect("reads"));
    let carried = ProjectModel::from_slots(m.project, m.slots().into_iter().map(read)).expect("own slots read");
    assert_eq!(carried.state, m.state, "{what}");
    assert_eq!(carried.slots(), m.slots(), "{what}");
    assert_eq!(carried.stack(T), m.stack(T), "{what}");
    for r in 1..=3 {
        assert_eq!(carried.was_ever_shown(run(r)), m.was_ever_shown(run(r)), "{what}: run {r}");
    }
}

#[test]
fn a_withheld_put_shows_nothing_until_it_is_shown_in_its_place() {
    let (mut m, old, new) = prepared();
    assert_eq!(on(&m, T), [run(1)]);
    assert_eq!(m.put_tops(T), [old], "a new put does not go over what is not shown");
    // a put made meanwhile names neither: the two are concurrent, as any two that don't know of each other
    let shown = apply(&mut m, &CallOwned::ShowPuts(show(vec![new], Vec::new())));
    assert_eq!(on(&m, T), [run(2)], "it hides what it went over");
    apply(&mut m, &undo(shown));
    assert_eq!(on(&m, T), [run(1)]);
}

/// Three puts shown, two hidden, an item, a new item and a path, by one entry and one undo.
#[test]
fn one_entry_changes_all_and_one_undo_takes_it_back() {
    let mut m = begun();
    apply(&mut m, &CallOwned::Closed(RunOnly { run: run(3) }));
    let old = [put(&mut m, 1, Vec::new(), false), put(&mut m, 2, Vec::new(), false)];
    let new = [
        put(&mut m, 1, vec![old[0]], true),
        put(&mut m, 2, vec![old[1]], true),
        put(&mut m, 3, old.to_vec(), true),
    ];
    let (before, person) = (m.state.clone(), ACTOR.id);
    assert_eq!(m.undo_next(person), None, "nothing prepared is on the list of a person");
    let at = m.next_ref(EntryTrack::Project);
    let first = at.item_id(0).expect("a small entry");
    let call = CallOwned::ShowPuts(ShowPutsOwned {
        items: vec![ItemEditOwned::Put(UserItemOwned { id: first, ..item_at(Place::At(Tick(4))) })],
        paths: vec![put_path("data/a", 1)],
        ..show(new.to_vec(), old.to_vec())
    });
    let done = apply(&mut m, &call);
    assert_eq!(done, at);
    let after = m.state.clone();
    assert_eq!(after.puts.keys().copied().collect::<BTreeSet<_>>(), BTreeSet::from(new));
    assert!(after.items.contains_key(&first) && after.paths.contains_key("data/a"));
    assert_carried(&m, "shown");
    assert_eq!(m.undo_next(person), Some(undo(done)));
    let undone = apply(&mut m, &undo(done));
    assert_eq!(m.state, before);
    assert_eq!(m.undo_next(person), None, "one step");
    assert_carried(&m, "undone");
    let again = apply(&mut m, &redo(undone));
    assert_eq!(m.state, after);
    apply(&mut m, &undo(again));
    assert_eq!(m.state, before);
}

/// Every refusal, and that it leaves puts, items and paths as they were.
#[test]
fn a_refused_call_changes_nothing() {
    let (m, old, new) = prepared();
    let refused = |m: &ProjectModel, call: ShowPutsOwned, want: Refusal| {
        let mut tried = m.clone();
        let call = CallOwned::ShowPuts(call);
        assert_eq!(tried.apply(Tick(0), ACTOR, &call).map(|_| ()), Err(want), "{call:?}");
        assert_eq!(format!("{tried:?}"), format!("{m:?}"), "{call:?}");
    };
    refused(&m, show(vec![old], vec![]), of_puts(PutsRefusal::NotWithheld { put: old }));
    refused(&m, show(vec![], vec![new]), of_puts(PutsRefusal::NotShown { put: new }));
    refused(&m, show(vec![new, new], vec![]), of_puts(PutsRefusal::Twice { put: new }));
    refused(&m, show(vec![], vec![old, old]), of_puts(PutsRefusal::Twice { put: old }));
    refused(&m, show(vec![new], vec![new]), of_puts(PutsRefusal::Twice { put: new }));
    let gone = fact(1, 90);
    refused(&m, show(vec![gone], vec![]), Refusal::Missing(Missing::Entry(EntryRef::Fact(gone))));
    refused(&m, show(vec![], vec![gone]), Refusal::Missing(Missing::Entry(EntryRef::Fact(gone))));
    let many = Refusal::User(UserRefusal::OverLimit(Limit::ShowPuts));
    refused(&m, show(vec![new; SHOW_PUTS_MAX + 1], vec![]), many);
    refused(&m, show(vec![], vec![old; SHOW_PUTS_MAX + 1]), many);

    // an item or a path refused after others were changed
    let edited = ItemEditOwned::Put(comment(ITEM, None, "new"));
    let foreign = ItemEditOwned::Put(comment(ITEM + 7, None, "of another entry"));
    let both = show(vec![new], vec![old]);
    refused(
        &m,
        ShowPutsOwned {
            items: vec![edited.clone(), foreign],
            paths: vec![put_path("data/a", 2)],
            ..both.clone()
        },
        Refusal::User(UserRefusal::ForeignId { id: id(ITEM + 7) }),
    );
    let not_there = PathRefusal { edit: 1, why: PathFault::NotThere };
    refused(
        &m,
        ShowPutsOwned {
            items: vec![edited, ItemEditOwned::Delete(DeleteItem { id: id(ITEM) })],
            paths: vec![put_path("data/a", 2), remove("data/b")],
            ..both.clone()
        },
        Refusal::User(UserRefusal::Path(not_there)),
    );

    // a run deleted since
    let mut m = m;
    apply(&mut m, &CallOwned::DeleteRun(RunOnly { run: run(2) }));
    refused(&m, both, Refusal::Hidden { run: run(2) });
}

/// A run is deleted while its puts are withheld; an undo that would show it again is refused, and one after its restore
/// goes.
#[test]
fn a_run_is_deleted_while_nothing_shows_it() {
    let (mut m, old, new) = prepared();
    let delete = |r| CallOwned::DeleteRun(RunOnly { run: run(r) });
    assert_eq!(m.apply(Tick(0), ACTOR, &delete(1)).map(|_| ()), Err(Refusal::Shown { run: run(1) }));
    let done = apply(&mut m, &CallOwned::ShowPuts(show(vec![new], vec![old])));
    assert_eq!(m.apply(Tick(0), ACTOR, &delete(2)).map(|_| ()), Err(Refusal::Shown { run: run(2) }));
    let deleted = apply(&mut m, &delete(1));
    let after = m.state.clone();
    assert_eq!(m.apply(Tick(0), ACTOR, &undo(done)).map(|_| ()), Err(Refusal::Hidden { run: run(1) }));
    assert_eq!(m.state, after);
    apply(&mut m, &undo(deleted));
    apply(&mut m, &undo(done));
    assert_eq!(on(&m, T), [run(1)]);
}

/// A put with some of its tracks withdrawn comes back with exactly the rest, and a withheld put gives tracks up too.
#[test]
fn a_put_comes_back_with_the_tracks_it_had_left() {
    let (mut m, old, new) = prepared();
    apply(&mut m, &withdraw(old, &[U]));
    let done = apply(&mut m, &CallOwned::ShowPuts(show(vec![new], vec![old])));
    apply(&mut m, &undo(done));
    assert_eq!((on(&m, T), on(&m, U)), (vec![run(1)], vec![]));

    // of the withheld one, all its tracks one by one and back
    let before = m.state.clone();
    let first = apply(&mut m, &withdraw(new, &[T]));
    let second = apply(&mut m, &withdraw(new, &[U]));
    assert!(m.state.withheld.is_empty());
    assert_carried(&m, "withdrawn whole");
    let none = of_puts(PutsRefusal::NotWithheld { put: new });
    let shows = CallOwned::ShowPuts(show(vec![new], vec![]));
    assert_eq!(m.apply(Tick(0), ACTOR, &shows).map(|_| ()), Err(none), "nothing is left to show");
    apply(&mut m, &undo(second));
    apply(&mut m, &undo(first));
    assert_eq!(m.state, before, "withheld as before, under the same entry");
    apply(&mut m, &shows);
    assert_eq!(on(&m, U), [run(2)]);
}

/// Two puts made alike, one shown and one prepared: each withdrawal undone finds its own.
#[test]
fn a_withdrawal_undone_finds_its_own_of_two_puts_made_alike() {
    for shown_first in [true, false] {
        let mut m = begun();
        let puts = [put(&mut m, 1, Vec::new(), !shown_first), put(&mut m, 1, Vec::new(), shown_first)];
        let before = m.state.clone();
        for put in puts {
            let gone = apply(&mut m, &withdraw(put, &[T, U]));
            apply(&mut m, &undo(gone));
            assert_eq!(m.state, before, "{put:?} withdrawn and back");
        }
        let gone = puts.map(|put| apply(&mut m, &withdraw(put, &[T, U])));
        for of in gone {
            apply(&mut m, &undo(of));
        }
        assert_eq!(m.state, before, "both withdrawn, then back in the same order");
    }
}

/// An item deleted with its children comes back with them.
#[test]
fn a_deleted_item_comes_back_with_its_children() {
    let (mut m, old, new) = prepared();
    for n in 1..4 {
        apply_as(&mut m, MACHINE, &CallOwned::PutItem(comment(ITEM + n, Some(ITEM), "a reply")));
    }
    let before = m.state.clone();
    let items = vec![ItemEditOwned::Delete(DeleteItem { id: id(ITEM) })];
    let done = apply(&mut m, &CallOwned::ShowPuts(ShowPutsOwned { items, ..show(vec![new], vec![old]) }));
    assert!(m.state.items.is_empty());
    let undone = apply(&mut m, &undo(done));
    assert_eq!(m.state, before);
    // a redo whose item was deleted meanwhile is refused whole
    apply_as(&mut m, MACHINE, &CallOwned::DeleteItem(DeleteItem { id: id(ITEM) }));
    let gone = m.state.clone();
    assert!(matches!(m.apply(Tick(0), ACTOR, &redo(undone)), Err(Refusal::ChangedSince { .. })));
    assert_eq!(m.state, gone);
}

/// A later edit of the item, of the path or of a put makes the undo refused by the name of that edit.
#[test]
fn an_edit_since_refuses_the_undo() {
    let edits = |old: FactRef, new: FactRef| {
        [
            CallOwned::PutItem(comment(ITEM, None, "renamed")),
            CallOwned::EditPaths(EditPathsOwned { edits: vec![put_path("data/a", 3)] }),
            withdraw(new, &[T]),
            withdraw(old, &[T]),
        ]
    };
    for n in 0..4 {
        let (mut m, old, new) = prepared();
        let call = ShowPutsOwned {
            items: vec![ItemEditOwned::Put(comment(ITEM, None, "new"))],
            paths: vec![put_path("data/a", 2)],
            ..show(vec![new], vec![old])
        };
        let of = apply(&mut m, &CallOwned::ShowPuts(call));
        let by = apply_as(&mut m, MACHINE, edits(old, new).get(n).expect("one of them"));
        let after = m.state.clone();
        assert_eq!(m.apply(Tick(0), ACTOR, &undo(of)).map(|_| ()), Err(Refusal::ChangedSince { of, by }));
        assert_eq!(m.state, after);
    }
}

/// Of a put prepared, shown, hidden by an undo and hidden once more, only the first is what a cut off import left; a cut
/// keeps each, and an undo and a redo past it.
#[test]
fn a_put_named_once_is_never_prepared_again() {
    let (mut m, old, new) = prepared();
    assert_eq!((hold(&m, old), hold(&m, new)), (None, Some(PutHold::Prepared)));
    assert!(m.was_ever_shown(run(1)) && !m.was_ever_shown(run(2)) && !m.was_ever_shown(run(3)));
    assert_carried(&m, "prepared");
    let mut last = apply(&mut m, &CallOwned::ShowPuts(show(vec![new], vec![old])));
    for turn in 0..5 {
        let (shown, hidden) = if turn % 2 == 0 { (new, old) } else { (old, new) };
        assert_eq!((hold(&m, shown), hold(&m, hidden)), (None, Some(PutHold::Hidden)), "turn {turn}");
        assert!(m.was_ever_shown(run(1)) && m.was_ever_shown(run(2)), "turn {turn}");
        assert_carried(&m, &format!("turn {turn}"));
        last = apply(&mut m, &if turn % 2 == 0 { undo(last) } else { redo(last) });
    }
    // hidden by a call, after a cut that dropped every entry before
    let mut cut = m.compacted();
    apply(&mut cut, &CallOwned::ShowPuts(show(vec![new], vec![old])));
    apply(&mut cut, &CallOwned::ShowPuts(show(vec![old], vec![new])));
    assert_eq!((hold(&cut, old), hold(&cut, new)), (None, Some(PutHold::Hidden)));
    assert!(cut.was_ever_shown(run(2)));
    // a refused call names nothing
    let (mut m, _, new) = prepared();
    let refused = ShowPutsOwned { paths: vec![remove("data/b")], ..show(vec![new], vec![]) };
    assert!(m.apply(Tick(0), ACTOR, &CallOwned::ShowPuts(refused)).is_err());
    assert_eq!(hold(&m, new), Some(PutHold::Prepared));
}

/// A run of a referenced project can't be shown while the reference is gone, and can once it is back.
#[test]
fn a_withheld_put_does_not_hold_a_reference() {
    let other = ProjectId([9; 16]);
    let mut m = ProjectModel::new(PROJECT);
    let reference = CallOwned::Reference(ReferenceOwned {
        project: other,
        path: "other.wwt".into(),
        whole: false,
        extents: Vec::new(),
    });
    apply(&mut m, &reference);
    let mut its = begun();
    its.project = other;
    m.offer(other, Some(std::sync::Arc::new(its)));
    let from = PutOwned {
        run: run(1),
        tracks: vec![T],
        range: None,
        over: Vec::new(),
        from: Some(other),
        withheld: true,
    };
    let EntryRef::Fact(put) = apply(&mut m, &CallOwned::Put(from)) else {
        panic!("a put goes on its run's facts track")
    };
    let state = m.state.clone();
    let gone = apply(&mut m, &CallOwned::Dereference(Dereference { project: other }));
    let shows = CallOwned::ShowPuts(show(vec![put], vec![]));
    let refused = m.apply(Tick(0), ACTOR, &shows).map(|_| ());
    assert_eq!(refused, Err(Refusal::Missing(Missing::Reference(other))));
    apply(&mut m, &undo(gone));
    assert_eq!(m.state, state);
    apply(&mut m, &shows);
    assert_eq!(on(&m, T), [run(1)]);
}

/// Only a project with a withheld put, or an entry that shows puts, states the wire that reads them.
#[test]
fn only_a_withheld_put_states_the_newer_wire() {
    assert!(!reads_wire(WIRE_OF_PATHS, Some(WIRE_OF_WITHHELD_PUTS)), "a build before them refuses it");
    assert!(reads_wire(VERSION, Some(WIRE_OF_WITHHELD_PUTS)));
    let mut m = begun();
    let old = put(&mut m, 1, Vec::new(), false);
    assert_eq!((put_of(1, Vec::new(), false).wire(), m.wire()), (WIRE_WITHOUT_BLOBS, WIRE_WITHOUT_BLOBS));
    apply(&mut m, &CallOwned::EditPaths(EditPathsOwned { edits: vec![put_path("data/a", 1)] }));
    assert_eq!(m.wire(), WIRE_OF_PATHS);
    let new = put(&mut m, 2, vec![old], true);
    assert_eq!((put_of(2, vec![old], true).wire(), m.wire()), (WIRE_OF_WITHHELD_PUTS, WIRE_OF_WITHHELD_PUTS));
    assert_eq!(m.compacted().wire(), WIRE_OF_WITHHELD_PUTS);
    let call = CallOwned::ShowPuts(show(vec![new], vec![]));
    assert_eq!(call.wire(), WIRE_OF_WITHHELD_PUTS);
    apply(&mut m, &call);
    assert_eq!(m.wire(), WIRE_OF_WITHHELD_PUTS, "its entries name it");
    assert_eq!(m.compacted().wire(), WIRE_OF_PATHS, "nothing is withheld, and no entry says it was");
}

/// [Put] as wire w4.21 wrote it.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq, Eq))]
struct PutBefore<'i> {
    run: RunId,
    tracks: RefVec<'i, TrackId>,
    range: Option<ClockSpan>,
    over: RefVec<'i, FactRef>,
    #[default = None]
    from: Option<ProjectId>,
}

#[test]
fn a_shown_put_is_written_as_before_there_were_withheld_ones() {
    let bytes = |v: &dyn Fn() -> Result<Vec<u8>, shrink_wrap::Error>| v().expect("encodes");
    let mut m = begun();
    let old = put(&mut m, 1, Vec::new(), false);
    let new = put(&mut m, 2, vec![old], false);
    apply(&mut m, &withdraw(old, &[T, U]));
    for at in [old, new] {
        let Some(CallOwned::Put(p)) = m.call_of(EntryRef::Fact(at)) else {
            panic!("a put")
        };
        let before = PutBeforeOwned {
            run: p.run,
            tracks: p.tracks.clone(),
            range: p.range,
            over: p.over.clone(),
            from: p.from,
        };
        let was = bytes(&|| before.to_ww_bytes_owned());
        assert_eq!(PutOwned::from_ww_bytes_owned(&was).as_ref(), Ok(p), "one written before reads as shown");
        assert_eq!(bytes(&|| p.to_ww_bytes_owned()), was, "the put");
        assert_eq!(hold(&m, at), None, "its slot is the one of a put, whose shape did not change");
    }
}

/// A withheld put whose slot is lost, damaged or of a newer build is missing, never shown; one under both keys, which no
/// writer leaves, counts as shown once.
#[test]
fn a_withheld_put_without_a_good_slot_is_never_shown() {
    let (mut m, old, new) = prepared();
    let without = |m: &ProjectModel, value: Option<SlotOwned>| -> Vec<(SlotKey, SlotOwned)> {
        let mut slots: std::collections::BTreeMap<_, _> = m.slots().into_iter().collect();
        assert!(slots.remove(&SlotKey::Withheld(new)).is_some());
        slots.extend(value.map(|v| (SlotKey::Withheld(new), v)));
        slots.into_iter().collect()
    };
    let Some(SlotOwned::Withheld(good)) = m.slot(SlotKey::Withheld(new)) else {
        panic!("a slot of its own")
    };
    let of_newer = SlotOwned::Withheld(WithheldSlotOwned { hold: PutHold::Unknown(9), ..good.clone() });
    let of_another_kind = SlotOwned::Put(good.put.clone());
    for value in [of_newer, of_another_kind] {
        let slots = without(&m, Some(value));
        assert_eq!(ProjectModel::from_slots(m.project, slots.clone()).map(|_| ()), Err(SlotKey::Withheld(new)));
        let read = ProjectModel::from_held_slots(m.project, slots);
        assert_eq!((on(&read, T), read.slots_left_out()), (vec![run(1)], 1));
    }
    let lost = ProjectModel::from_slots(m.project, without(&m, None)).expect("reads");
    assert_eq!(on(&lost, T), [run(1)]);

    apply(&mut m, &CallOwned::ShowPuts(show(vec![new], vec![old])));
    let mut both = m.slots();
    both.push((SlotKey::Withheld(new), SlotOwned::Withheld(good)));
    let read = ProjectModel::from_held_slots(m.project, both);
    assert_eq!((read.state.clone(), read.slots_left_out()), (m.state.clone(), 1));
    assert!(read.was_ever_shown(run(2)));
}
