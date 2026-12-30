//! Undos and redos that a compact made impossible are stepped over (CORE-262): each stays refused by its name when it is
//! asked for, and what is offered goes.

use std::collections::BTreeMap;

use eventfull_core::*;
use proptest::prelude::*;

use crate::entries::{ACTOR, PROJECT};
use crate::model::begun;
use crate::paths::{edit, remove, typed_value};
use crate::round_trip::{item_at, run, span};
use crate::thread::{comment, id};

const T: TrackId = TrackId(5);
const OTHER: Actor = Actor { id: ActorId(2), session: 9 };
/// Who hides runs for the app: no person.
const STORE: Actor = Actor { id: ActorId(70), session: 0 };
const NONE: UndoKinds = UndoKinds::NONE;

fn apply_as(m: &mut ProjectModel, actor: Actor, call: &CallOwned) -> EntryRef {
    m.apply(Tick(0), actor, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

fn apply(m: &mut ProjectModel, call: &CallOwned) -> EntryRef {
    apply_as(m, ACTOR, call)
}

fn refused(m: &ProjectModel, actor: Actor, call: &CallOwned) -> Option<Refusal> {
    m.clone().apply(Tick(0), actor, call).err()
}

/// Runs 1 to 3, all closed.
fn closed() -> ProjectModel {
    let mut m = begun();
    apply_as(&mut m, STORE, &CallOwned::Closed(RunOnly { run: run(3) }));
    m
}

fn put(r: u8, withheld: bool) -> CallOwned {
    CallOwned::Put(PutOwned {
        run: run(r),
        tracks: vec![T],
        range: None,
        over: Vec::new(),
        from: None,
        withheld,
    })
}

fn fact(at: EntryRef) -> FactRef {
    match at {
        EntryRef::Fact(f) => f,
        EntryRef::Project(_) => panic!("a put is on a facts track"),
    }
}

fn show(show: &[FactRef], hide: &[FactRef]) -> ShowPutsOwned {
    ShowPutsOwned {
        show: show.to_vec(),
        hide: hide.to_vec(),
        items: Vec::new(),
        paths: Vec::new(),
    }
}

fn withdraw(put: EntryRef) -> CallOwned {
    CallOwned::Withdraw(WithdrawOwned { put: fact(put), tracks: vec![T] })
}

fn delete(r: u8) -> CallOwned {
    CallOwned::DeleteRun(RunOnly { run: run(r) })
}

fn restore(r: u8) -> CallOwned {
    CallOwned::RestoreRun(RunOnly { run: run(r) })
}

fn path_of(path: &str, r: u8) -> PathEditOwned {
    PathEditOwned::Put(PutPathOwned {
        path: path.to_owned(),
        value: typed_value(1, vec![run(r)]),
        moved_from: None,
    })
}

fn marker(n: u64) -> CallOwned {
    CallOwned::PutItem(UserItemOwned { id: id(n), ..item_at(Place::At(Tick(4))) })
}

fn undo(of: EntryRef) -> CallOwned {
    CallOwned::Undo(Undo { of })
}

fn is_hidden(m: &ProjectModel, run: RunId) -> bool {
    m.state.runs.get(&run).is_some_and(|r| r.hidden)
}

/// Run `r` hidden, where it is not, and its bytes removed.
fn compact(m: &mut ProjectModel, r: u8) {
    if !is_hidden(m, run(r)) {
        apply_as(m, STORE, &delete(r));
    }
    apply_as(m, STORE, &CallOwned::Compact(CompactOwned { runs: vec![run(r)], clocks: vec![], forgets: vec![] }));
}

/// Each edit that needs run 1, which is then removed, with the older one behind it: the older is undone and redone, the
/// lost ones named; also where the kinds asked for step over none of them.
#[test]
fn a_step_that_needs_a_removed_run_is_stepped_over() {
    type Edits = fn(&mut ProjectModel) -> Vec<EntryRef>;
    let cases: [(&str, Edits); 7] = [
        ("a put and its withdrawal", |m| {
            let shown = apply(m, &put(1, false));
            vec![apply(m, &withdraw(shown)), shown]
        }),
        ("puts shown and hidden, with an item and a path", |m| {
            let (old, new) = (apply_as(m, STORE, &put(1, false)), apply_as(m, STORE, &put(2, true)));
            let items = vec![ItemEditOwned::Put(comment(1000, None, "imported"))];
            let paths = vec![path_of("data/b", 2)];
            apply_as(m, STORE, &CallOwned::PutItem(comment(1000, None, "prepared")));
            vec![apply(
                m,
                &CallOwned::ShowPuts(ShowPutsOwned { items, paths, ..show(&[fact(new)], &[fact(old)]) }),
            )]
        }),
        ("a delete of the run", |m| vec![apply(m, &delete(1))]),
        ("a delete and a restore of it", |m| {
            let deleted = apply(m, &delete(1));
            vec![apply(m, &restore(1)), deleted]
        }),
        ("a pin", |m| {
            let pinned = apply(m, &CallOwned::Pin(Pin { track: T, run: run(1), range: None }));
            vec![apply(m, &CallOwned::Unpin(Unpin { track: T, run: run(1) })), pinned]
        }),
        ("a path", |m| {
            let named = apply(m, &edit(vec![path_of("data/a", 1)]));
            vec![apply(m, &edit(vec![remove("data/a")])), named]
        }),
        ("a put over which another run was shown, with an older edit of the run it shows", |m| {
            let deleted = apply(m, &delete(2));
            let restored = apply(m, &restore(2));
            let (old, new) = (apply_as(m, STORE, &put(1, false)), apply_as(m, STORE, &put(2, true)));
            vec![apply(m, &CallOwned::ShowPuts(show(&[fact(new)], &[fact(old)]))), restored, deleted]
        }),
    ];
    for (what, edits) in cases {
        let mut m = closed();
        let old = apply(&mut m, &marker(1001));
        let lost = edits(&mut m);
        let last = apply(&mut m, &marker(1002));
        compact(&mut m, 1);
        for over in [NONE, UndoKind::Settings.into()] {
            let step = m.undo_step(ACTOR.id, over).expect("the newest edit goes");
            assert_eq!((step.edit, step.stepped_over), (last, vec![]), "{what}: what is newer goes first");
        }
        let undone = apply(&mut m, &undo(last));
        for over in [NONE, UndoKind::Settings.into()] {
            let step = m.undo_step(ACTOR.id, over).unwrap_or_else(|| panic!("{what}: nothing to undo"));
            assert_eq!((step.edit, &step.stepped_over), (old, &lost), "{what}");
        }
        for of in &lost {
            assert!(refused(&m, ACTOR, &undo(*of)).is_some(), "{what}: {of:?} is stepped over and goes");
        }
        let call = m.undo_next(ACTOR.id).expect("the older edit");
        apply(&mut m, &call);
        assert_eq!(m.undo_step(ACTOR.id, NONE), None, "{what}: nothing else can be undone");
        // both come back, the older first
        for edit in [old, last] {
            let step = m.redo_step(ACTOR.id, NONE).unwrap_or_else(|| panic!("{what}: nothing to redo"));
            assert_eq!(step.edit, edit, "{what}");
            apply(&mut m, &step.call);
        }
        assert!(m.in_force(old) && m.in_force(last) && !m.in_force(undone), "{what}");
    }
}

/// Undone before the compact: the redo is stepped over, and one made before it goes.
#[test]
fn a_redo_that_needs_a_removed_run_is_stepped_over() {
    let mut m = closed();
    let shown = apply(&mut m, &put(1, false));
    let noted = apply(&mut m, &marker(1000));
    apply(&mut m, &undo(noted));
    let lost = apply(&mut m, &undo(shown));
    compact(&mut m, 1);
    let step = m.redo_step(ACTOR.id, NONE).expect("the marker");
    assert_eq!((step.edit, step.stepped_over), (noted, vec![lost]));
    assert_eq!(refused(&m, ACTOR, &CallOwned::Redo(Redo { of: lost })), Some(Refusal::Hidden { run: run(1) }));
    apply(&mut m, &step.call);
    assert_eq!(m.redo_step(ACTOR.id, NONE), None, "an edit in force ends the redo");
}

/// An edit ends the redo of what was undone before it, also once it is undone itself and its redo is lost. What was undone
/// after it comes back.
#[test]
fn an_edit_whose_redo_is_lost_still_ends_the_redo_before_it() {
    let mut m = closed();
    let first = apply(&mut m, &marker(1000));
    apply(&mut m, &undo(first));
    let shown = apply(&mut m, &put(1, false));
    let last = apply(&mut m, &marker(1001));
    let undone = apply(&mut m, &undo(last));
    let lost = apply(&mut m, &undo(shown));
    assert_eq!(m.redo_step(ACTOR.id, NONE).map(|s| s.edit), Some(shown));
    compact(&mut m, 1);
    let step = m.redo_step(ACTOR.id, NONE).expect("undone after the put");
    assert_eq!((step.edit, step.stepped_over), (last, vec![lost]));
    apply(&mut m, &CallOwned::Redo(Redo { of: undone }));
    assert_eq!(m.redo_step(ACTOR.id, NONE), None, "the first was ended by the put");
}

/// The smallest case: nothing is left to redo. Where the person steps over the kind of the lost edit, it ended nothing.
#[test]
fn a_compact_offers_no_redo_that_was_ended() {
    let mut m = closed();
    let first = apply(&mut m, &marker(1000));
    apply(&mut m, &undo(first));
    let shown = apply(&mut m, &put(1, false));
    let lost = apply(&mut m, &undo(shown));
    compact(&mut m, 1);
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
    let step = m.redo_step(ACTOR.id, UndoKind::Timeline.into()).expect("the marker");
    assert_eq!((step.edit, step.stepped_over), (first, vec![lost]));
}

/// Two edits undone one after the other, one of them lost: the other comes back, whichever is the lost one.
#[test]
fn a_lost_redo_leaves_the_others_undone_with_it() {
    for lost_first in [true, false] {
        let mut m = closed();
        let mut made = [put(1, false), marker(1000)];
        if !lost_first {
            made.reverse();
        }
        let edits = made.map(|call| apply(&mut m, &call));
        let undos = [edits[1], edits[0]].map(|edit| apply(&mut m, &undo(edit)));
        compact(&mut m, 1);
        let step = m.redo_step(ACTOR.id, NONE).expect("the marker");
        // the older edit was undone last, so its redo is next
        let (goes, over) = if lost_first {
            (edits[1], vec![undos[1]])
        } else {
            (edits[0], vec![])
        };
        assert_eq!((step.edit, step.stepped_over), (goes, over), "the lost one made first: {lost_first}");
        apply(&mut m, &step.call);
        assert_eq!(m.redo_step(ACTOR.id, NONE), None);
    }
}

/// A path removed again is as only the lost edit left it; an older edit of the same path, undone before, is no way to it.
#[test]
fn a_redo_waits_for_the_edit_it_was_made_on() {
    let mut m = closed();
    let older = apply(&mut m, &edit(vec![path_of("data/a", 1)]));
    apply(&mut m, &undo(older));
    let named = apply(&mut m, &edit(vec![path_of("data/a", 2)]));
    let removed = apply(&mut m, &edit(vec![remove("data/a")]));
    let undone = apply(&mut m, &undo(removed));
    apply(&mut m, &undo(named));
    compact(&mut m, 2);
    assert!(refused(&m, ACTOR, &CallOwned::Redo(Redo { of: undone })).is_some());
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
}

/// The same with a later edit of the path in force again: without it the path is gone.
#[test]
fn a_later_edit_in_force_does_not_hide_what_is_lost() {
    let mut m = closed();
    let named = apply(&mut m, &edit(vec![path_of("data/a", 2)]));
    let removed = apply(&mut m, &edit(vec![remove("data/a")]));
    let again = apply(&mut m, &edit(vec![path_of("data/a", 1)]));
    for of in [again, removed, named] {
        apply(&mut m, &undo(of));
    }
    compact(&mut m, 2);
    let step = m.redo_step(ACTOR.id, NONE).expect("a path put needs no other");
    assert_eq!((step.edit, step.stepped_over.len()), (again, 2));
    apply(&mut m, &step.call);
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
}

/// A run restored needs its delete, and that the lost edit which took its name from a path.
#[test]
fn a_restore_waits_for_a_delete_that_waits_for_a_lost_edit() {
    let mut m = closed();
    let named = apply(&mut m, &edit(vec![path_of("data/a", 3)]));
    let over = apply(&mut m, &edit(vec![path_of("data/a", 1)]));
    let deleted = apply(&mut m, &delete(3));
    let restored = apply(&mut m, &restore(3));
    for of in [restored, deleted, over] {
        apply(&mut m, &undo(of));
    }
    compact(&mut m, 1);
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
    assert_eq!(m.undo_step(ACTOR.id, NONE).map(|s| s.edit), Some(named));
}

/// The smallest case of CORE-266: the path names run 2, then run 1, run 2 is hidden, the path names run 3; all but the first
/// undone, run 1 removed. The redos bring back the last edit, then the hiding: the undo of the last edit names run 2, now hidden.
#[test]
#[ignore = "CORE-266: an undo by the order of the edits, not of their redos"]
fn edits_redone_in_another_order_are_undone_again() {
    let mut m = closed();
    let first = apply(&mut m, &edit(vec![path_of("data/a", 2)]));
    let lost = apply(&mut m, &edit(vec![path_of("data/a", 1)]));
    let hidden = apply(&mut m, &delete(2));
    let last = apply(&mut m, &edit(vec![path_of("data/a", 3)]));
    for of in [last, hidden, lost] {
        apply(&mut m, &undo(of));
    }
    compact(&mut m, 1);
    for edit in [last, hidden] {
        let step = m.redo_step(ACTOR.id, NONE).expect("each comes back");
        assert_eq!(step.edit, edit);
        apply(&mut m, &step.call);
    }
    for _ in [last, hidden, first] {
        let step = m.undo_step(ACTOR.id, NONE).expect("one is left");
        assert_eq!(refused(&m, ACTOR, &step.call), None, "{:?} is offered", step.edit);
        apply(&mut m, &step.call);
    }
}

/// So does a revert, an edit itself: the edit it took back is older than what was undone.
#[test]
fn a_revert_whose_redo_is_lost_still_ends_the_redo_before_it() {
    let mut m = closed();
    let deleted = apply(&mut m, &delete(1));
    let first = apply(&mut m, &marker(1000));
    apply(&mut m, &undo(first));
    let reverted = apply(&mut m, &CallOwned::Revert(Revert { of: deleted }));
    apply(&mut m, &undo(reverted));
    compact(&mut m, 1);
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
}

/// What works is not stepped over: a withheld put is withdrawn, a cut of a removed run taken back, an item on it too.
#[test]
fn a_step_that_still_goes_is_offered() {
    let mut m = closed();
    let stretch = Stretch { track: T, reach: crate::model::reach(1, 2), frontier: None };
    let cut = apply(&mut m, &CallOwned::Cut(CutOwned { run: run(1), stretches: vec![stretch], why: None }));
    let noted = apply(&mut m, &marker(1000));
    let held = apply(&mut m, &put(1, true));
    compact(&mut m, 1);
    for edit in [held, noted, cut] {
        let step = m.undo_step(ACTOR.id, NONE).expect("each still goes");
        assert_eq!((step.edit, step.stepped_over), (edit, vec![]));
        apply(&mut m, &step.call);
    }
}

/// A run still hidden, not removed, is no reason: the refusal names it, and its restore makes the step possible.
#[test]
fn a_hidden_run_is_not_a_removed_one() {
    let mut m = closed();
    let shown = apply(&mut m, &put(1, false));
    let gone = apply(&mut m, &withdraw(shown));
    apply_as(&mut m, STORE, &delete(1));
    compact(&mut m, 2);
    assert_eq!(m.undo_step(ACTOR.id, NONE).map(|s| s.edit), Some(gone));
    assert_eq!(refused(&m, ACTOR, &undo(gone)), Some(Refusal::Hidden { run: run(1) }));
}

/// Another person's lost edit holds up an older one of the same thing; what it does not touch goes.
#[test]
fn an_edit_behind_another_persons_lost_one_is_lost_too() {
    let mut m = closed();
    let (old, new) = (apply_as(&mut m, STORE, &put(1, false)), apply_as(&mut m, STORE, &put(2, true)));
    let parent = apply(&mut m, &CallOwned::PutItem(comment(1000, None, "a thread")));
    let named = apply(&mut m, &edit(vec![path_of("data/a", 3)]));
    let items = vec![ItemEditOwned::Put(comment(1000, None, "changed"))];
    let paths = vec![path_of("data/a", 2)];
    apply_as(
        &mut m,
        OTHER,
        &CallOwned::ShowPuts(ShowPutsOwned { items, paths, ..show(&[fact(new)], &[fact(old)]) }),
    );
    let reply = apply(&mut m, &CallOwned::PutItem(comment(1001, Some(1000), "a reply")));
    assert_eq!(
        m.undo_step(ACTOR.id, UndoKind::Notes.into()).map(|s| s.edit),
        Some(named),
        "before: refused when tried"
    );
    compact(&mut m, 1);
    let step = m.undo_step(ACTOR.id, NONE).expect("the reply");
    assert_eq!((step.edit, step.stepped_over), (reply, vec![]));
    apply(&mut m, &step.call);
    assert_eq!(m.undo_step(ACTOR.id, NONE), None, "{parent:?} and {named:?} wait on the lost one");
}

/// A reply undone waits for its comment, which another person's lost entry made or turned into a comment with replies.
#[test]
fn a_reply_waits_for_what_a_lost_entry_did_to_its_comment() {
    for made_by_other in [true, false] {
        let mut m = closed();
        // undone, it shows no put of run 1; in force, it hides one
        let of_run = apply_as(&mut m, STORE, &put(1, made_by_other));
        let (shows, hides) = if made_by_other {
            (vec![fact(of_run)], vec![])
        } else {
            (vec![], vec![fact(of_run)])
        };
        apply_as(&mut m, STORE, &CallOwned::PutItem(comment(1, None, "a thread")));
        apply_as(&mut m, STORE, &CallOwned::PutItem(comment(2, None, "another")));
        for n in [3, 4] {
            apply_as(&mut m, STORE, &CallOwned::PutItem(comment(n, None, "known")));
            apply_as(&mut m, STORE, &CallOwned::DeleteItem(DeleteItem { id: id(n) }));
        }
        let with = |item| CallOwned::ShowPuts(ShowPutsOwned { items: vec![ItemEditOwned::Put(item)], ..show(&shows, &hides) });
        let lost = if made_by_other {
            // comment 3 is made, answered, and both are undone
            let made = apply_as(&mut m, OTHER, &with(comment(3, None, "imported")));
            let reply = apply(&mut m, &CallOwned::PutItem(comment(4, Some(3), "a reply")));
            let undone = apply(&mut m, &undo(reply));
            apply_as(&mut m, OTHER, &undo(made));
            undone
        } else {
            // comment 1 becomes a reply, that is undone, and it gets a reply of its own
            let moved = apply(&mut m, &CallOwned::PutItem(comment(1, Some(2), "a reply")));
            let undone = apply(&mut m, &undo(moved));
            apply_as(&mut m, OTHER, &with(comment(3, Some(1), "imported")));
            undone
        };
        assert_eq!(m.redo_step(ACTOR.id, NONE).map(|s| s.stepped_over), Some(vec![]), "offered while the run is there");
        compact(&mut m, 1);
        assert!(refused(&m, ACTOR, &CallOwned::Redo(Redo { of: lost })).is_some());
        assert_eq!(m.redo_step(ACTOR.id, NONE), None, "made by the other: {made_by_other}");
    }
}

/// The runs a random call is of: few, so that calls meet.
fn run_of(n: u8) -> u8 {
    n % 3 + 1
}

/// A call over three closed runs, a few items in threads and two paths; often one that shows and names several.
fn call_of(m: &ProjectModel, (kind, a, b, c): (u8, u8, u8, u8)) -> CallOwned {
    // each put of another range: an undone withdrawal takes the newest of those made alike (CORE-259)
    let put = |r: u8, withheld: bool| {
        let CallOwned::Put(p) = put(r, withheld) else {
            unreachable!("a put")
        };
        let EntryRef::Fact(next) = m.next_ref(EntryTrack::Facts(run(r))) else {
            unreachable!("a facts track")
        };
        let end = 1 + i64::try_from(next.ordinal).expect("few");
        CallOwned::Put(PutOwned {
            range: Some(ClockSpan { clock: ClockKey(1), span: span(0, end) }),
            ..p
        })
    };
    let nth = |of: Vec<FactRef>, n: u8| of.get(usize::from(n) % of.len().max(1)).copied();
    let shown = |n: u8| nth(m.state.puts.keys().copied().collect(), n);
    let withheld = |n: u8| nth(m.state.withheld.keys().copied().collect(), n);
    let path = |n: u8| if n.is_multiple_of(2) { "data/a" } else { "data/b" };
    let item = |n: u8, parent: u8| {
        let parent = (parent.is_multiple_of(3)).then(|| 1000 + u64::from(parent / 3 % 3));
        comment(1000 + u64::from(n % 3), parent, &format!("text {c}"))
    };
    let path_edit = |n: u8, r: u8| {
        if r.is_multiple_of(4) {
            remove(path(n))
        } else {
            path_of(path(n), run_of(r))
        }
    };
    match kind % 18 {
        0 => put(run_of(a), false),
        1 | 2 => put(run_of(a), true),
        // a withheld put withdrawn while its run is hidden does not come back by an undo (CORE-263)
        3 => match shown(a).or(withheld(b)).filter(|put| !is_hidden(m, put.run)) {
            Some(put) => withdraw(EntryRef::Fact(put)),
            None => put(run_of(a), false),
        },
        4..=7 => {
            let shows: Vec<FactRef> = withheld(a).into_iter().collect();
            let hides: Vec<FactRef> = shown(b).into_iter().filter(|_| c % 4 != 0).collect();
            let items = match (kind / 18) % 3 {
                0 => vec![ItemEditOwned::Put(item(b, a))],
                1 => vec![ItemEditOwned::Delete(DeleteItem { id: id(1000 + u64::from(b % 3)) })],
                _ => Vec::new(),
            };
            let paths = if c.is_multiple_of(3) { vec![path_edit(a, b)] } else { Vec::new() };
            CallOwned::ShowPuts(ShowPutsOwned { items, paths, ..show(&shows, &hides) })
        }
        8 => delete(run_of(a)),
        9 => restore(run_of(a)),
        10 => CallOwned::Pin(Pin { track: T, run: run(run_of(a)), range: None }),
        // an unpin of nothing changes nothing and still holds up the undos before it (CORE-263)
        11 if m.state.pins.contains_key(&(T, run(run_of(a)))) => CallOwned::Unpin(Unpin { track: T, run: run(run_of(a)) }),
        11 | 12 => edit(vec![path_edit(a, b)]),
        13 | 14 => CallOwned::PutItem(item(a, b)),
        15 => CallOwned::DeleteItem(DeleteItem { id: id(1000 + u64::from(a % 3)) }),
        16 => m.undo_next(ACTOR.id).unwrap_or_else(|| marker(2000)),
        _ => m.redo_next(ACTOR.id).unwrap_or_else(|| marker(2001)),
    }
}

/// Every run that can be removed: hidden, or closed with nothing that shows it. One of those `which` chooses.
fn compact_one(m: &mut ProjectModel, which: u8) {
    let hides = |m: &ProjectModel, r: u8| is_hidden(m, run(r)) || refused(m, STORE, &delete(r)).is_none();
    let can: Vec<u8> = (1..=3).filter(|r| hides(m, *r) && m.path_needing_run(run(*r)).is_none()).collect();
    if let Some(r) = can.get(usize::from(which) % can.len().max(1)) {
        compact(m, *r);
    }
}

/// The edit the undo or the redo at `at` turned; `at` itself where it is an edit.
fn edit_of(m: &ProjectModel, mut at: EntryRef) -> EntryRef {
    while let Some(CallOwned::Undo(Undo { of }) | CallOwned::Redo(Redo { of })) = m.call_of(at) {
        at = *of;
    }
    at
}

/// The edits of one person undone since their last one, the last undone last: all that a redo may bring back. Kept beside
/// the model by the calls alone, a compact unseen.
#[derive(Default)]
struct Undone(Vec<EntryRef>);

impl Undone {
    /// Whether what is undone is all a redo of `m` offers and steps over, the last undone first.
    fn check(&self, m: &ProjectModel) {
        let Some(step) = m.redo_step(ACTOR.id, NONE) else { return };
        let over: Vec<EntryRef> = step.stepped_over.iter().map(|at| edit_of(m, *at)).collect();
        let newest: Vec<EntryRef> = self.0.iter().rev().copied().take(over.len() + 1).collect();
        assert_eq!([over, vec![step.edit]].concat(), newest, "of {:?}", self.0);
    }

    /// `call` was made by the person as the entry `at`.
    fn made(&mut self, m: &ProjectModel, at: EntryRef, call: &CallOwned) {
        match call {
            CallOwned::Undo(Undo { of }) => self.0.push(edit_of(m, *of)),
            CallOwned::Redo(Redo { of }) => {
                let edit = edit_of(m, *of);
                self.0.retain(|e| *e != edit);
            }
            _ if !m.undo_kinds(at).is_empty() => self.0.clear(),
            _ => {}
        }
    }
}

/// Each entry `step` stepped over is refused when tried.
fn check_lost(m: &ProjectModel, actor: Actor, step: &UndoStep) {
    for of in &step.stepped_over {
        let call = match m.call_of(*of) {
            Some(CallOwned::Undo(_)) => CallOwned::Redo(Redo { of: *of }),
            _ => undo(*of),
        };
        assert!(refused(m, actor, &call).is_some(), "{call:?} is stepped over and goes: {:?}", m.call_of(*of));
    }
}

/// Every entry of `m`, by its track.
fn entries_of(m: &ProjectModel) -> Vec<EntryRef> {
    let runs = m.state.runs.keys().map(|run| EntryTrack::Facts(*run));
    let mut entries = Vec::new();
    for track in runs.chain([EntryTrack::Project]) {
        entries.extend(match m.next_ref(track) {
            EntryRef::Fact(next) => (0..next.ordinal).map(|ordinal| EntryRef::Fact(FactRef { ordinal, ..next })).collect::<Vec<_>>(),
            EntryRef::Project(next) => (0..next.ordinal).map(|ordinal| EntryRef::Project(ProjectRef { ordinal, ..next })).collect(),
        });
    }
    entries
}

/// Undos in a row, each as it is offered.
#[derive(Default)]
struct UndosInRow {
    /// The model before the first, and the edits undone since
    since: Option<(ProjectModel, Vec<EntryRef>)>,
}

impl UndosInRow {
    /// Undo `edit` in `m`, which offers it: the entry made. It goes, or is refused for CORE-266 alone, and none is made then.
    fn undo(&mut self, m: &mut ProjectModel, edit: EntryRef, call: &CallOwned) -> Option<EntryRef> {
        let (before, undone) = self.since.get_or_insert_with(|| (m.clone(), Vec::new()));
        undone.push(edit);
        let why = match m.apply(Tick(0), ACTOR, call) {
            Ok((at, _)) => return Some(at),
            Err(why) => why,
        };
        assert!(is_redone_out_of_order(before, undone), "{:?} is offered and refused: {why:?}", m.call_of(edit));
        None
    }
}

/// Whether `undone`, undone in this order from `m` and the last refused, were redone in another order than they were made in, and
/// each goes by the order of the redos (CORE-266).
fn is_redone_out_of_order(m: &ProjectModel, undone: &[EntryRef]) -> bool {
    let mut turned: BTreeMap<EntryRef, Option<u64>> = undone.iter().map(|at| (*at, m.place_of(*at))).collect();
    let mut redone = BTreeMap::new();
    for at in entries_of(m).into_iter().filter(|at| matches!(m.call_of(*at), Some(CallOwned::Redo(_)))) {
        let place = redone.entry(edit_of(m, at)).or_insert(None);
        *place = (*place).max(m.place_of(at));
    }
    let last = undone.last().and_then(|edit| redone.get(edit)).copied().flatten();
    let after_last = redone.iter().filter(|(of, place)| m.in_force(**of) && **place > last);
    turned.extend(after_last.map(|(of, place)| (*of, *place)));
    for (of, place) in &mut turned {
        *place = (*place).max(redone.get(of).copied().flatten());
    }
    let mut by_redo: Vec<EntryRef> = turned.keys().copied().collect();
    by_redo.sort_by_key(|of| core::cmp::Reverse(turned.get(of).copied()));
    let mut m = m.clone();
    last.is_some() && !by_redo.starts_with(undone) && by_redo.iter().all(|of| m.apply(Tick(0), ACTOR, &undo(*of)).is_ok())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// One person's calls, with runs removed between them: every step offered goes, all the way back and forth, and each
    /// stepped over is refused. A redo brings back only what was undone since the last edit.
    #[test]
    fn a_step_offered_goes_and_one_stepped_over_does_not(
        calls in prop::collection::vec(any::<(u8, u8, u8, u8)>(), 1..60),
        removed in prop::collection::vec((0..60usize, any::<u8>()), 0..6),
        undone in prop::collection::vec((0..60usize, 1..8u8), 0..6),
    ) {
        let mut m = closed();
        let mut undone_edits = Undone::default();
        for (n, raw) in calls.iter().enumerate() {
            let call = call_of(&m, *raw);
            if let Ok((at, _)) = m.apply(Tick(0), ACTOR, &call) {
                undone_edits.made(&m, at, &call);
            }
            // several in a row, often right before a compact
            let mut in_row = UndosInRow::default();
            for _ in undone.iter().chain(&removed).filter(|(at, _)| *at == n).flat_map(|(_, times)| 0..times % 8) {
                let Some(step) = m.undo_step(ACTOR.id, NONE) else { break };
                let Some(at) = in_row.undo(&mut m, step.edit, &step.call) else { break };
                undone_edits.made(&m, at, &step.call);
            }
            for (_, which) in removed.iter().filter(|(at, _)| *at == n) {
                compact_one(&mut m, *which);
            }
            undone_edits.check(&m);
        }
        for _ in 0..2 {
            let mut in_row = UndosInRow::default();
            while let Some(step) = m.undo_step(ACTOR.id, NONE) {
                check_lost(&m, ACTOR, &step);
                if in_row.undo(&mut m, step.edit, &step.call).is_none() {
                    break;
                }
            }
            while let Some(step) = m.redo_step(ACTOR.id, NONE) {
                check_lost(&m, ACTOR, &step);
                prop_assert_eq!(refused(&m, ACTOR, &step.call), None, "{:?} is offered", m.call_of(step.edit));
                apply(&mut m, &step.call);
            }
        }
    }

    /// Two persons who undo any entry in any order: what is stepped over is refused, and nothing is without a compact.
    #[test]
    fn nothing_that_goes_is_stepped_over(
        calls in prop::collection::vec((any::<(u8, u8, u8, u8)>(), any::<bool>(), 0..5u8), 1..60),
        removed in prop::collection::vec((0..60usize, any::<u8>()), 0..4),
    ) {
        let mut m = closed();
        let mut made = Vec::new();
        for (n, (raw, other, turn)) in calls.iter().enumerate() {
            let actor = if *other { OTHER } else { ACTOR };
            let any = made.get(usize::from(raw.1) % made.len().max(1)).copied();
            let call = match (turn, any) {
                (0, Some(of)) => undo(of),
                (1, Some(of)) => CallOwned::Redo(Redo { of }),
                (2, Some(of)) if raw.0.is_multiple_of(4) => CallOwned::Revert(Revert { of }),
                _ => call_of(&m, *raw),
            };
            made.extend(m.apply(Tick(0), actor, &call).map(|(at, _)| at));
            for (_, which) in removed.iter().filter(|(at, _)| *at == n) {
                compact_one(&mut m, *which);
            }
            for actor in [ACTOR, OTHER] {
                let steps = [m.undo_step(actor.id, NONE), m.redo_step(actor.id, NONE)];
                for step in steps.iter().flatten() {
                    check_lost(&m, actor, step);
                    let none_removed = m.state.runs.values().all(|r| !r.removed);
                    prop_assert!(!none_removed || step.stepped_over.is_empty());
                }
            }
        }
    }
}

/// Many edits of one person, all but the first lost: the question is answered once per state.
#[test]
fn many_lost_steps_are_all_named() {
    let mut m = closed();
    let first = apply(&mut m, &marker(1000));
    for _ in 0..500 {
        let pinned = apply(&mut m, &CallOwned::Pin(Pin { track: T, run: run(1), range: None }));
        let gone = apply(&mut m, &CallOwned::Unpin(Unpin { track: T, run: run(1) }));
        assert!(pinned < gone);
    }
    compact(&mut m, 1);
    for _ in 0..2 {
        let step = m.undo_step(ACTOR.id, NONE).expect("the first");
        assert_eq!((step.edit, step.stepped_over.len()), (first, 1000));
    }
    let project = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 0 });
    assert_eq!(first, project);
}

fn blob(n: u8) -> BlobRef {
    BlobRef { hash: ContentHash([n; 32]), len: 10 }
}

fn put_blob(n: u8) -> CallOwned {
    CallOwned::PutBlob(StoredBlob { blob: blob(n), value: u64::from(n) * 2, parts: 2, lane: 0 })
}

fn drop_blob(n: u8) -> CallOwned {
    CallOwned::DropBlobs(DropBlobsOwned { hashes: vec![blob(n).hash] })
}

fn pictured(n: u64, blobs: Vec<BlobRef>) -> CallOwned {
    CallOwned::PutItem(UserItemOwned { attachments: blobs, ..comment(n, None, "with a picture") })
}

fn file_of(n: u8) -> CallOwned {
    let value = PathValueOwned { blobs: vec![blob(n)], ..typed_value(1, vec![]) };
    edit(vec![PathEditOwned::Put(PutPathOwned {
        path: "files/a".to_owned(),
        value,
        moved_from: None,
    })])
}

/// Two comments deleted at once, one with a picture, and a file removed: while the bytes are missing the undo of either is
/// stepped over whole, with the edits behind it. Put again, it is offered again.
#[test]
fn an_undo_whose_bytes_are_missing_waits_for_them() {
    let edits = [1, 2].map(|n| ItemEditOwned::Delete(DeleteItem { id: id(n) })).to_vec();
    let delete_both = CallOwned::EditItems(EditItemsOwned { edits });
    let cases = [
        ("comments", pictured(2, vec![blob(1)]), delete_both),
        ("a file", file_of(1), edit(vec![remove("files/a")])),
    ];
    for (what, make, take) in cases {
        let mut m = closed();
        apply_as(&mut m, STORE, &put_blob(1));
        apply_as(&mut m, STORE, &pictured(1, vec![]));
        let older = apply(&mut m, &marker(1000));
        let made = apply(&mut m, &make);
        let taken = apply(&mut m, &take);
        let step = |m: &ProjectModel| m.undo_step(ACTOR.id, NONE).map(|s| (s.edit, s.stepped_over));
        assert_eq!(step(&m), Some((taken, vec![])), "{what}");
        apply_as(&mut m, STORE, &drop_blob(1));
        assert_eq!(step(&m), Some((older, vec![taken, made])), "{what}");
        assert_eq!(m.undo_next(ACTOR.id), Some(undo(older)), "{what}");
        assert_eq!(refused(&m, ACTOR, &undo(taken)), None, "{what}: by its name the rest still comes back");
        apply_as(&mut m, STORE, &put_blob(1));
        assert_eq!(step(&m), Some((taken, vec![])), "{what}");
    }
}

/// A redo likewise. An edit that finds the picture named and lost already takes nothing away, so it is undone.
#[test]
fn a_redo_whose_bytes_are_missing_waits_for_them() {
    let mut m = closed();
    apply_as(&mut m, STORE, &put_blob(1));
    let first = apply(&mut m, &pictured(1, vec![blob(1)]));
    let edited = apply(&mut m, &pictured(1, vec![blob(1)]));
    apply_as(&mut m, STORE, &drop_blob(1));
    for edit in [edited, first] {
        let step = m.undo_step(ACTOR.id, NONE).expect("each goes");
        assert_eq!((step.edit, step.stepped_over), (edit, vec![]));
        apply(&mut m, &step.call);
    }
    assert_eq!(m.redo_step(ACTOR.id, NONE), None);
    apply_as(&mut m, STORE, &put_blob(1));
    assert_eq!(m.redo_step(ACTOR.id, NONE).map(|s| s.edit), Some(first));
}

/// The bytes a project beneath holds are not missing, nor is anything told missing while that project is not found.
#[test]
fn bytes_of_a_project_beneath_are_not_missing() {
    let base = ProjectId([9; 16]);
    let mut m = ProjectModel::new(PROJECT);
    apply_as(
        &mut m,
        STORE,
        &CallOwned::Create(CreateOwned {
            project: PROJECT,
            base: Some(base),
            version: crate::round_trip::version(),
        }),
    );
    let mut beneath = ProjectModel::new(base);
    apply_as(&mut beneath, STORE, &put_blob(1));
    apply(&mut m, &pictured(1, vec![blob(1)]));
    let taken = apply(&mut m, &CallOwned::DeleteItem(DeleteItem { id: id(1) }));
    let offered = |m: &ProjectModel| m.undo_step(ACTOR.id, NONE).map(|s| s.edit) == Some(taken);
    assert!(offered(&m), "the base is not found");
    m.offer(base, Some(std::sync::Arc::new(beneath.clone())));
    assert!(offered(&m), "the base holds them");
    apply_as(&mut beneath, STORE, &drop_blob(1));
    m.offer(base, Some(std::sync::Arc::new(beneath)));
    assert!(!offered(&m), "nobody holds them");
}

/// The undo that puts an item back on a clock whose run is gone, and whose keeping a compact forgot.
#[test]
fn an_undo_onto_a_forgotten_clock_is_stepped_over() {
    let elsewhere = run(9);
    let mut m = closed();
    let older = apply(&mut m, &marker(1000));
    let mut on_clock = comment(1, None, "on a clock of a run elsewhere");
    for a in &mut on_clock.anchors {
        (a.clock, a.run) = (ClockKey(1), Some(elsewhere));
    }
    let kept = [crate::slots::kept_clock(elsewhere)];
    let (made, _) = m.apply_keeping(Tick(0), ACTOR, &CallOwned::PutItem(on_clock), &kept).expect("a comment");
    let taken = apply(&mut m, &CallOwned::DeleteItem(DeleteItem { id: id(1) }));
    assert_eq!(m.undo_step(ACTOR.id, NONE).map(|s| s.edit), Some(taken));
    apply_as(&mut m, STORE, &delete(1));
    let forget = CompactOwned { runs: vec![run(1)], clocks: vec![], forgets: vec![elsewhere] };
    apply_as(&mut m, STORE, &CallOwned::Compact(forget));
    let step = m.undo_step(ACTOR.id, NONE).expect("the older one");
    assert_eq!((step.edit, step.stepped_over), (older, vec![taken, made]));
}
