//! The kinds of what an entry changed (CORE-239), and the undo that steps over some.

use eventfull_core::*;

use crate::entries::{ACTOR, PROJECT, every_call};
use crate::model::begun;
use crate::paths::{edit, put, remove};
use crate::round_trip::{item_at, run};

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
