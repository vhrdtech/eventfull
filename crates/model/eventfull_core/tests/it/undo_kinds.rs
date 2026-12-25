//! The kinds of what an entry changed (CORE-239), and the undo that steps over some.

use eventfull_core::*;

use crate::entries::{ACTOR, PROJECT, every_call};
use crate::model::{assert_same, begun};
use crate::paths::{edit, put, remove, typed_value};
use crate::round_trip::{item_at, run};

const OTHER: Actor = Actor { id: ActorId(2), session: 9 };

fn apply(m: &mut ProjectModel, call: &CallOwned) -> EntryRef {
    m.apply(Tick(0), ACTOR, call).unwrap_or_else(|r| panic!("{call:?} refused: {r:?}")).0
}

fn marker() -> CallOwned {
    let id = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 100 });
    CallOwned::PutItem(UserItemOwned { id, ..item_at(Place::At(Tick(4))) })
}

fn kinds(all: &[UndoKind]) -> UndoKinds {
    all.iter().copied().collect()
}

#[test]
fn an_entry_has_the_kinds_of_all_it_changed() {
    let mut m = begun();
    let put_run = CallOwned::Put(PutOwned {
        run: run(1),
        tracks: vec![TrackId(5)],
        range: None,
        over: Vec::new(),
        from: None,
    });
    let cases = [
        (edit(vec![put("files/a", 1)]), kinds(&[UndoKind::Data])),
        (edit(vec![put("data/a", 1)]), kinds(&[UndoKind::Data])),
        (edit(vec![put("scripts/a", 1)]), kinds(&[UndoKind::Scripts])),
        (edit(vec![put("settings/a", 1), remove("files/a")]), kinds(&[UndoKind::Settings, UndoKind::Data])),
        (marker(), kinds(&[UndoKind::Notes])),
        (put_run, kinds(&[UndoKind::Timeline])),
    ];
    for (call, want) in cases {
        let at = apply(&mut m, &call);
        assert_eq!(m.undo_kinds(at), want, "{call:?}");
        let undo = apply(&mut m, &CallOwned::Undo(Undo { of: at }));
        assert_eq!(m.undo_kinds(undo), want, "the undo of {call:?}");
        apply(&mut m, &CallOwned::Redo(Redo { of: undo }));
    }
    let item = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: 100 });
    let gone = apply(&mut m, &CallOwned::DeleteItem(DeleteItem { id: item }));
    assert_eq!(m.undo_kinds(gone), kinds(&[UndoKind::Notes]), "what a delete took away says its kind");
}

/// Each call an undo can take back has a kind, or its inverse has one.
#[test]
fn a_call_with_an_inverse_has_a_kind() {
    let by_inverse = |c: &CallOwned| matches!(c, CallOwned::DeleteItem(_));
    let by_name = |c: &CallOwned| matches!(c, CallOwned::Undo(_) | CallOwned::Redo(_) | CallOwned::Revert(_));
    let mut m = begun();
    for call in every_call().into_iter().filter(|c| !by_inverse(c) && !by_name(c)) {
        if let Ok((at, inverse)) = m.apply(Tick(0), ACTOR, &call) {
            assert_eq!(m.undo_kinds(at).is_empty(), inverse.is_empty(), "{call:?}");
        }
    }
}

#[test]
fn an_empty_list_steps_over_nothing() {
    let mut m = begun();
    apply(&mut m, &marker());
    let at = apply(&mut m, &edit(vec![put("settings/a", 1)]));
    let step = m.undo_step(ACTOR.id, UndoKinds::NONE).expect("an edit to undo");
    assert_eq!((step.edit, step.stepped_over.len()), (at, 0));
    assert_eq!(Some(step.call), m.undo_next(ACTOR.id));
}

#[test]
fn an_entry_is_stepped_over_only_when_each_of_its_kinds_is_on_the_list() {
    let mut m = begun();
    let note = apply(&mut m, &marker());
    let both = apply(&mut m, &edit(vec![put("settings/a", 1), put("files/a", 1)]));
    let settings = apply(&mut m, &edit(vec![put("settings/b", 1)]));
    let step = m.undo_step(ACTOR.id, UndoKind::Settings.into()).expect("an edit to undo");
    assert_eq!((step.edit, step.stepped_over), (both, vec![settings]));
    let over = kinds(&[UndoKind::Settings, UndoKind::Data]);
    let step = m.undo_step(ACTOR.id, over).expect("an edit to undo");
    assert_eq!((step.edit, step.stepped_over), (note, vec![settings, both]));
    let undo = apply(&mut m, &step.call);
    assert!(m.state.paths.contains_key("settings/b"), "what was stepped over stays");
    let later = apply(&mut m, &edit(vec![put("settings/b", 2)]));
    let redo = m.redo_step(ACTOR.id, over).expect("an undo to redo");
    assert_eq!((redo.call, redo.edit, redo.stepped_over), (CallOwned::Redo(Redo { of: undo }), note, vec![later]));
    assert_eq!(m.redo_step(ACTOR.id, UndoKinds::NONE), None, "an edit after the undo ends redo");
}

/// The names under the roots with what they hold, told apart by the value.
fn paths(m: &ProjectModel) -> Vec<(String, PathValueOwned)> {
    m.state.paths.iter().map(|(p, v)| (p.clone(), v.clone())).collect()
}

fn holding(all: &[(&str, u8)]) -> Vec<(String, PathValueOwned)> {
    all.iter().map(|(p, n)| ((*p).to_owned(), typed_value(*n, Vec::new()))).collect()
}

fn undo_over(m: &ProjectModel, actor: Actor, over: UndoKinds) -> UndoStep {
    m.undo_step(actor.id, over).expect("an edit to undo")
}

fn redo_over(m: &ProjectModel, actor: Actor, over: UndoKinds) -> UndoStep {
    m.redo_step(actor.id, over).expect("an undo to redo")
}

/// `call` by `actor` is refused as `want`, and nothing of the model is another.
fn refused(m: &mut ProjectModel, actor: Actor, call: &CallOwned, want: Refusal) {
    let before = format!("{m:?}");
    assert_eq!(m.apply(Tick(0), actor, call), Err(want));
    assert_eq!(format!("{m:?}"), before, "a refused {call:?} changes nothing");
}

fn base_item(n: u64, at: i64) -> UserItemOwned {
    let id = EntryRef::Project(ProjectRef { project: PROJECT, ordinal: n });
    UserItemOwned { id, ..item_at(Place::At(Tick(at))) }
}

/// Apply the next undo or redo of `actor`.
fn step(m: &mut ProjectModel, actor: Actor, over: UndoKinds, redo: bool) -> EntryRef {
    let next = if redo { redo_over(m, actor, over) } else { undo_over(m, actor, over) };
    m.apply(Tick(0), actor, &next.call).unwrap_or_else(|r| panic!("{next:?} refused: {r:?}")).0
}

fn is_cut(m: &ProjectModel) -> bool {
    m.state.removed(run(2), TrackId(5), Tick(4), 0).is_some()
}

/// A redo cuts again under a name of its own: the undo after it takes that cut back, not the first one.
#[test]
fn a_cut_redone_is_undone_again() {
    let mut full = begun();
    // a model made from slots takes them as the one that has every entry
    let mut carried = full.compacted();
    for m in [&mut full, &mut carried] {
        let reach = Reach { start: Tick(0), end: Some(Tick(9)) };
        let stretch = Stretch { track: TrackId(5), reach, frontier: None };
        apply(m, &CallOwned::Cut(CutOwned { run: run(2), stretches: vec![stretch], why: None }));
        assert!(is_cut(m));
        for round in 0..3 {
            step(m, ACTOR, UndoKinds::NONE, false);
            assert!(!is_cut(m), "undone in round {round}");
            assert!(!is_cut(&m.compacted()), "undone in the slots of round {round}");
            step(m, ACTOR, UndoKinds::NONE, true);
            assert!(is_cut(m), "redone in round {round}");
        }
    }
    assert_same(&full.state, &carried.state, "from slots");
}

/// An edit redone without the one before it is undone to the state the redo met, not to the one the edit met.
#[test]
fn an_edit_redone_over_an_undone_one_is_undone_to_what_was_there() {
    let mut full = begun();
    let mut carried = full.compacted();
    for m in [&mut full, &mut carried] {
        apply(m, &edit(vec![put("settings/a", 1)]));
        let both = apply(m, &edit(vec![put("settings/a", 2), put("files/b", 2)]));
        step(m, ACTOR, UndoKinds::NONE, false);
        step(m, ACTOR, UndoKinds::NONE, false);
        assert_eq!(paths(m), holding(&[]));
        step(m, ACTOR, UndoKind::Settings.into(), true);
        assert_eq!(paths(m), holding(&[("files/b", 2), ("settings/a", 2)]));
        assert_eq!(undo_over(m, ACTOR, UndoKinds::NONE).edit, both);
        step(m, ACTOR, UndoKinds::NONE, false);
        assert_eq!(paths(m), holding(&[]), "the first edit is not in force, nor is its value there");
    }
    assert_same(&full.state, &carried.state, "from slots");
}

#[test]
fn an_undo_refused_at_its_second_item_puts_back_none() {
    let mut m = begun();
    let child = |n, parent| UserItemOwned { parent: Some(base_item(parent, 0).id), ..base_item(n, 0) };
    for item in [base_item(1, 0), base_item(2, 0), child(3, 1), child(4, 2)] {
        apply(&mut m, &CallOwned::PutItem(item));
    }
    let delete = |n| ItemEditOwned::Delete(DeleteItem { id: base_item(n, 0).id });
    let of = apply(&mut m, &CallOwned::EditItems(EditItemsOwned { edits: vec![delete(3), delete(4)] }));
    let parent = base_item(1, 0).id;
    m.apply(Tick(0), OTHER, &CallOwned::DeleteItem(DeleteItem { id: parent })).expect("the parent of the first");
    // the second is put back first, then the first has no parent
    let gone = Refusal::User(UserRefusal::ParentGone { parent });
    refused(&mut m, ACTOR, &CallOwned::Undo(Undo { of }), gone);
}

/// An edit another actor reverted and its own actor undid is taken back once: whoever brings it back, it is there.
#[test]
fn an_edit_taken_back_twice_comes_back_once() {
    let mut m = begun();
    let none = UndoKinds::NONE;
    let of = apply(&mut m, &edit(vec![put("data/a", 1)]));
    m.apply(Tick(0), OTHER, &CallOwned::Revert(Revert { of })).expect("reverted");
    step(&mut m, OTHER, none, false);
    step(&mut m, ACTOR, none, false);
    assert_eq!(paths(&m), holding(&[]));
    step(&mut m, OTHER, none, true);
    assert_eq!(paths(&m), holding(&[]), "the revert again finds it gone");
    step(&mut m, ACTOR, none, true);
    assert_eq!(paths(&m), holding(&[("data/a", 1)]));
    step(&mut m, OTHER, none, false);
    assert_eq!(paths(&m), holding(&[("data/a", 1)]), "the revert undone finds it there");
    step(&mut m, OTHER, none, true);
    assert_eq!(paths(&m), holding(&[]), "and redone takes it back");
}
