//! The kinds of what an entry changed (CORE-239), and the undo that steps over some.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::*;
use exact_units::Bytes;
use exact_units::Ratio64;
use shrink_wrap::prelude::*;

use crate::entries::{ACTOR, PROJECT, every_call};
use crate::model::{assert_same, begun};
use crate::paths::{edit, put, remove, typed_value};
use crate::round_trip::{item_at, run, span, typed};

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
        withheld: false,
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
    let next = if redo {
        redo_over(m, actor, over)
    } else {
        undo_over(m, actor, over)
    };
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

/// A cut of ticks 0 to 9 of run 2's track 5, and a keep on it of each of `keeps`, their first and last ticks.
fn cut_and_keeps(m: &mut ProjectModel, keeps: &[(i64, i64)]) -> FactRef {
    let stretch = |start, end| Stretch {
        track: TrackId(5),
        reach: Reach { start: Tick(start), end: Some(Tick(end)) },
        frontier: None,
    };
    let of = fact_of(apply(m, &CallOwned::Cut(CutOwned { run: run(2), stretches: vec![stretch(0, 9)], why: None })));
    for (from, to) in keeps {
        apply(m, &CallOwned::Keep(KeepOwned { of, stretches: vec![stretch(*from, *to)] }));
    }
    of
}

/// The ticks of 0 to 9 that are cut.
fn cut_ticks(m: &ProjectModel) -> Vec<i64> {
    (0..10).filter(|t| m.state.removed(run(2), TrackId(5), Tick(*t), 0).is_some()).collect()
}

/// What a keep brought back is removed by the same cut once the keep is undone: the undo of the cut brings all back.
#[test]
fn a_keep_undone_joins_its_cut_which_brings_all_back() {
    let mut full = begun();
    let mut carried = full.compacted();
    for m in [&mut full, &mut carried] {
        let of = cut_and_keeps(m, &[(3, 5), (5, 7)]);
        let cuts = m.state.cuts.len();
        let left: [&[i64]; 4] = [&[0, 1, 2, 8, 9], &[0, 1, 2, 6, 7, 8, 9], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], &[]];
        assert_eq!(cut_ticks(m), left[0]);
        for round in 0..3 {
            for (undone, want) in left.iter().enumerate().skip(1) {
                step(m, ACTOR, UndoKinds::NONE, false);
                assert_eq!(cut_ticks(m), *want, "round {round}, {undone} undone");
                assert_eq!(cut_ticks(&m.compacted()), *want, "round {round}, {undone} undone, from the slots");
            }
            for (undone, want) in left.iter().enumerate().rev().skip(1) {
                step(m, ACTOR, UndoKinds::NONE, true);
                assert_eq!(cut_ticks(m), *want, "round {round}, {undone} undone still");
                assert_eq!(cut_ticks(&m.compacted()), *want, "round {round}, {undone} undone still, from the slots");
            }
            assert_eq!(m.state.cuts.len(), cuts, "no other cut is made");
            assert_eq!(m.state.cuts.get(&of).map(|c| c.keeps.len()), Some(2));
        }
    }
    assert_same(&full.state, &carried.state, "from slots");
}

/// `call` as an older build wrote it, on the state `m` has.
fn older_entry(m: &ProjectModel, call: CallOwned) -> EntryOwned {
    let mut entry = EntryOwned {
        wall: Tick(0),
        actor: ACTOR,
        open: OpenId(1),
        call,
        inverse: Vec::new(),
        place: Some(m.next_place()),
        clocks: Vec::new(),
    };
    entry.inverse = m.clone().apply_as_older_builds(Tick(0), &entry).expect("an older build took it").1;
    entry
}

/// An older build took a keep back by a cut of its own, which later entries may name: read back, it is made again.
#[test]
fn an_undo_an_older_build_wrote_is_applied_as_it_was() {
    let mut m = begun();
    let of = cut_and_keeps(&mut m, &[(3, 5)]);
    let undo = older_entry(&m, m.undo_next(ACTOR.id).expect("the keep"));
    let (at, inverse) = m.apply_written(Tick(0), &undo).expect("read back");
    assert_eq!(inverse, undo.inverse);
    let own = fact_of(at);
    assert!(m.state.cuts.contains_key(&own), "the cut it made");
    assert_eq!(m.state.cuts.get(&of).map(|c| c.keeps.len()), Some(1), "the first cut keeps what it kept");
    assert_eq!(cut_ticks(&m).len(), 10);
    for round in 0..2 {
        step(&mut m, ACTOR, UndoKinds::NONE, true);
        assert_eq!(cut_ticks(&m), [0, 1, 2, 6, 7, 8, 9], "redone in round {round}");
        let again = step(&mut m, ACTOR, UndoKinds::NONE, false);
        assert_eq!(cut_ticks(&m).len(), 10, "undone in round {round}");
        assert!(m.changed_slots(again).contains(&SlotKey::Cut(own)), "the cut joined is written");
    }
}

/// Put the slots entry `at` changed in `m` to `written`, as a writer does; they are every slot of the model then.
fn put_slots(written: &mut BTreeMap<SlotKey, SlotOwned>, m: &ProjectModel, at: EntryRef, what: &str) {
    for k in m.changed_slots(at) {
        match m.slot(k) {
            Some(v) => _ = written.insert(k, v),
            None => _ = written.remove(&k),
        }
    }
    let all: BTreeMap<SlotKey, SlotOwned> = m.slots().into_iter().collect();
    assert_eq!(*written, all, "the slots after {what}");
}

/// An undo that finds its edit out of force changes only which entries are in force: the slot of a cut that one of
/// them made says so.
#[test]
fn an_undo_that_applies_nothing_writes_the_slots_of_its_chain() {
    let mut m = begun();
    let mut written: BTreeMap<SlotKey, SlotOwned> = m.slots().into_iter().collect();
    let of = EntryRef::Fact(cut_and_keeps(&mut m, &[]));
    put_slots(&mut written, &m, of, "the cut");
    let undo = step(&mut m, ACTOR, UndoKinds::NONE, false);
    put_slots(&mut written, &m, undo, "its undo");
    let redo = older_entry(&m, CallOwned::Redo(Redo { of: undo }));
    let (redone, _) = m.apply_written(Tick(0), &redo).expect("read back");
    put_slots(&mut written, &m, redone, "a redo that made a cut of its own");
    assert!(m.state.cuts.contains_key(&fact_of(redone)));
    let again = step(&mut m, ACTOR, UndoKinds::NONE, false);
    put_slots(&mut written, &m, again, "the undo again");
    let reverted = apply(&mut m, &CallOwned::Revert(Revert { of: redone }));
    put_slots(&mut written, &m, reverted, "a revert of the redo");
    assert_eq!(cut_ticks(&m), [0_i64; 0]);
}

/// A redo refused for a cause of its own names that cause, whatever else was undone since.
#[test]
fn a_redo_refused_for_a_hidden_run_says_so() {
    let mut m = begun();
    apply(&mut m, &edit(vec![put("data/a", 1)]));
    apply(&mut m, &edit(vec![put_table("data/a", None)]));
    let undo_table = step(&mut m, ACTOR, UndoKinds::NONE, false);
    step(&mut m, ACTOR, UndoKinds::NONE, false);
    apply(&mut m, &CallOwned::DeleteRun(RunOnly { run: run(1) }));
    refused(&mut m, ACTOR, &CallOwned::Redo(Redo { of: undo_table }), Refusal::Hidden { run: run(1) });
}

/// An entry of this build is read back as it was made, and by the rule of older builds a redone cut stays.
#[test]
fn what_undoes_a_written_entry_tells_how_it_was_made() {
    let mut m = begun();
    let mut read = m.clone();
    let mut older = m.clone();
    cut_and_keeps(&mut m, &[(3, 5)]);
    cut_and_keeps(&mut read, &[(3, 5)]);
    cut_and_keeps(&mut older, &[(3, 5)]);
    for redo in [false, false, true, true, false, false] {
        let next = if redo { m.redo_next(ACTOR.id) } else { m.undo_next(ACTOR.id) };
        let mut entry = older_entry(&older, next.expect("one more"));
        entry.inverse = m.apply(Tick(0), ACTOR, &entry.call).expect("made").1;
        read.apply_written(Tick(0), &entry).expect("read back");
        older.apply_as_older_builds(Tick(0), &entry).expect("applied");
        assert_eq!(read.state, m.state, "{entry:?}");
    }
    assert_eq!(cut_ticks(&m), [0_i64; 0]);
    assert_eq!(cut_ticks(&older).len(), 10, "an older build left the cut it made again");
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
    m.apply(Tick(0), OTHER, &CallOwned::DeleteItem(DeleteItem { id: parent }))
        .expect("the parent of the first");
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

/// Each call says its kinds by itself, but a delete of an item, whose inverse says what was deleted, and an undo, a redo
/// and a revert, which have those of the entry they name.
#[test]
fn each_call_has_its_kinds() {
    for call in every_call() {
        let want = match &call {
            CallOwned::PutItem(_) | CallOwned::PutItems(_) | CallOwned::EditItems(_) => kinds(&[UndoKind::Notes]),
            CallOwned::EditPaths(_) => kinds(&[UndoKind::Data]),
            CallOwned::ShowPuts(_) => kinds(&[UndoKind::Data, UndoKind::Notes, UndoKind::Timeline]),
            CallOwned::Put(_)
            | CallOwned::Withdraw(_)
            | CallOwned::Cut(_)
            | CallOwned::Keep(_)
            | CallOwned::DeleteRun(_)
            | CallOwned::RestoreRun(_)
            | CallOwned::Attach(_)
            | CallOwned::Relink(_)
            | CallOwned::Detach(_)
            | CallOwned::PutMapSegment(_)
            | CallOwned::DropMapSegment(_)
            | CallOwned::Pin(_)
            | CallOwned::Unpin(_)
            | CallOwned::SetMirror(_)
            | CallOwned::EndMirror(_)
            | CallOwned::Reference(_)
            | CallOwned::Dereference(_)
            | CallOwned::Absorb(_)
            | CallOwned::SetKeepRule(_)
            | CallOwned::KeptStretch(_)
            | CallOwned::HoldKept(_) => kinds(&[UndoKind::Timeline]),
            _ => UndoKinds::NONE,
        };
        assert_eq!(call.undo_kinds(), want, "{call:?}");
    }
    let clip = UserItemOwned {
        payload: typed(CLIP_PATH, Vec::new()),
        ..item_at(Place::At(Tick(4)))
    };
    let edits = vec![ItemEditOwned::Put(clip.clone()), ItemEditOwned::Put(item_at(Place::At(Tick(4))))];
    assert_eq!(CallOwned::PutItem(clip).undo_kinds(), kinds(&[UndoKind::Timeline]), "a clip is of the timeline");
    let both = CallOwned::EditItems(EditItemsOwned { edits }).undo_kinds();
    assert_eq!(both, kinds(&[UndoKind::Notes, UndoKind::Timeline]));
}

#[test]
fn a_later_entry_stepped_over_that_changed_the_same_is_named() {
    let mut m = begun();
    let over = UndoKind::Settings.into();
    let both = apply(&mut m, &edit(vec![put("settings/a", 1), put("files/a", 1)]));
    let settings = apply(&mut m, &edit(vec![put("settings/a", 2)]));
    let step = undo_over(&m, ACTOR, over);
    assert_eq!((step.edit, step.stepped_over), (both, vec![settings]));
    refused(&mut m, ACTOR, &step.call, Refusal::ChangedSince { of: both, by: settings });
    let undone = apply(&mut m, &CallOwned::Undo(Undo { of: settings }));
    assert_eq!(undo_over(&m, ACTOR, over).edit, both);
    let undo = apply(&mut m, &step.call);
    assert_eq!(paths(&m), holding(&[]), "with the later entry taken back it goes");
    let again = apply(&mut m, &edit(vec![put("settings/a", 3)]));
    let redo = redo_over(&m, ACTOR, over);
    assert_eq!((redo.edit, redo.stepped_over), (both, vec![again]));
    refused(&mut m, ACTOR, &redo.call, Refusal::ChangedSince { of: undo, by: again });
    assert!(m.in_force(undone));
}

#[test]
fn a_redo_of_what_rests_on_an_undone_entry_names_its_undo() {
    let mut m = begun();
    apply(&mut m, &edit(vec![put("settings/a", 1)]));
    let both = apply(&mut m, &edit(vec![remove("settings/a"), put("files/a", 1)]));
    let undo_both = step(&mut m, ACTOR, UndoKinds::NONE, false);
    let undo_first = step(&mut m, ACTOR, UndoKinds::NONE, false);
    let redo = redo_over(&m, ACTOR, UndoKind::Settings.into());
    assert_eq!((redo.edit, redo.stepped_over), (both, vec![undo_first]));
    refused(&mut m, ACTOR, &redo.call, Refusal::ChangedSince { of: undo_both, by: undo_first });
    for _ in 0..2 {
        step(&mut m, ACTOR, UndoKinds::NONE, true);
    }
    assert_eq!(paths(&m), holding(&[("files/a", 1)]), "in order both come back");
}

#[test]
fn a_list_may_change_between_undo_and_redo() {
    let mut m = begun();
    let data = apply(&mut m, &edit(vec![put("data/a", 1)]));
    let settings = apply(&mut m, &edit(vec![put("settings/a", 1)]));
    let undo_data = undo_over(&m, ACTOR, UndoKind::Settings.into()).call;
    let undo_data = apply(&mut m, &undo_data);
    assert_eq!(paths(&m), holding(&[("settings/a", 1)]));
    let undo_settings = undo_over(&m, ACTOR, UndoKinds::NONE);
    assert_eq!(undo_settings.edit, settings, "with an empty list the setting is next");
    let undo_settings = apply(&mut m, &undo_settings.call);
    let step = redo_over(&m, ACTOR, UndoKind::Settings.into());
    assert_eq!((step.edit, step.stepped_over), (data, vec![undo_settings]), "an undo is stepped over by its kinds");
    let step = redo_over(&m, ACTOR, UndoKind::Data.into());
    assert_eq!((step.edit, step.stepped_over.len()), (settings, 0));
    apply(&mut m, &step.call);
    let step = redo_over(&m, ACTOR, UndoKind::Settings.into());
    assert_eq!((step.edit, step.stepped_over), (data, vec![]), "the setting is older than the undo");
    assert_eq!(step.call, CallOwned::Redo(Redo { of: undo_data }));
    apply(&mut m, &step.call);
    assert_eq!(paths(&m), holding(&[("data/a", 1), ("settings/a", 1)]));
}

#[test]
fn a_list_never_reaches_the_entries_of_another_actor() {
    let mut m = begun();
    m.apply(Tick(0), OTHER, &edit(vec![put("data/theirs", 1)])).expect("theirs");
    let own = apply(&mut m, &edit(vec![put("settings/own", 1)]));
    m.apply(Tick(0), OTHER, &edit(vec![put("settings/theirs", 1)])).expect("theirs");
    let all: UndoKinds = UndoKind::ALL.into_iter().collect();
    assert_eq!(m.undo_step(ACTOR.id, all), None);
    assert_eq!(m.redo_step(ACTOR.id, all), None);
    let step = undo_over(&m, ACTOR, UndoKind::Data.into());
    assert_eq!((step.edit, step.stepped_over.len()), (own, 0), "theirs are not counted as stepped over");
    apply(&mut m, &step.call);
    assert_eq!(m.undo_step(ACTOR.id, UndoKinds::NONE), None);
    assert_eq!(m.redo_step(OTHER.id, UndoKinds::NONE), None);
}

/// Who made what the random edits start from.
const BASE: Actor = Actor { id: ActorId(9), session: 9 };
/// The items the random edits change.
const ITEMS: core::ops::Range<u64> = 1000..1004;
const SEEDS: u64 = 60;
const STEPS: usize = 100;

/// Numbers that look random, the same for a seed (splitmix64).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn small(&mut self, n: u8) -> u8 {
        u8::try_from(self.below(n.into())).expect("below a u8")
    }

    fn tick(&mut self, n: u64) -> i64 {
        i64::try_from(self.below(n)).expect("small")
    }

    fn one_of<T: Clone>(&mut self, all: &[T]) -> Option<T> {
        let n = self.below(all.len().max(1) as u64);
        all.get(usize::try_from(n).expect("small")).cloned()
    }

    fn list(&mut self) -> UndoKinds {
        let bits = self.below(32);
        UndoKind::ALL
            .into_iter()
            .enumerate()
            .filter(|(i, _)| (bits >> i) & 1 == 1)
            .map(|(_, k)| k)
            .collect()
    }
}

/// An entry made, as a naive replay needs it.
struct Made {
    at: EntryRef,
    actor: Actor,
    call: CallOwned,
    undoable: bool,
}

/// A model under random calls of two actors, with all of them.
struct Random {
    rng: Rng,
    base: ProjectModel,
    m: ProjectModel,
    log: Vec<Made>,
    /// The slots a writer put after each entry
    written: BTreeMap<SlotKey, SlotOwned>,
    /// Tells apart the ranges of the puts
    puts: i64,
}

impl Random {
    fn new(seed: u64) -> Self {
        let mut base = begun();
        let mut make = |call: &CallOwned| base.apply(Tick(0), BASE, call).expect("the base is made").0;
        for n in ITEMS {
            make(&CallOwned::PutItem(base_item(n, 0)));
        }
        // a keep on a cut without a frontier may fix one
        let cut = |track| {
            let frontier = (track != 6).then_some(Frontier { next: 50, backfill: None });
            let stretch = Stretch {
                track: TrackId(track),
                reach: Reach { start: Tick(0), end: None },
                frontier,
            };
            CallOwned::Cut(CutOwned { run: run(3), stretches: vec![stretch], why: None })
        };
        for track in 5..=7 {
            make(&cut(track));
        }
        let m = base.clone();
        let written = m.slots().into_iter().collect();
        Self { rng: Rng(seed), base, m, log: Vec::new(), written, puts: 0 }
    }

    /// An edit that the model may refuse; none where what it would change is not there.
    fn edit(&mut self) -> Option<CallOwned> {
        match self.rng.below(16) {
            0 => self.edit_of_runs(),
            1 => self.edit_of_cuts(),
            2 => Some(self.edit_of_files()),
            3 => Some(self.edit_of_segments_and_pins()),
            4 => Some(self.edit_of_mirrors_and_references()),
            5..=7 => self.edit_of_items(),
            8 | 9 => self.edit_of_puts_shown(),
            10 | 11 => self.edit_of_keep_rules(),
            _ => self.edit_of_paths(),
        }
    }

    fn edit_of_runs(&mut self) -> Option<CallOwned> {
        match self.rng.below(4) {
            0 => {
                let hidden = self.m.state.runs.get(&run(2)).is_some_and(|r| r.hidden);
                let only = RunOnly { run: run(2) };
                Some(if hidden {
                    CallOwned::RestoreRun(only)
                } else {
                    CallOwned::DeleteRun(only)
                })
            }
            1 => {
                let state = &self.m.state;
                let shown: Vec<_> = state
                    .puts
                    .iter()
                    .chain(&state.withheld)
                    .map(|(at, p)| (*at, p.tracks.iter().copied().collect::<Vec<_>>()))
                    .collect();
                let (put, tracks) = self.rng.one_of(&shown)?;
                Some(CallOwned::Withdraw(WithdrawOwned { put, tracks: vec![self.rng.one_of(&tracks)?] }))
            }
            _ => {
                self.puts += 1;
                Some(CallOwned::Put(PutOwned {
                    run: run(1),
                    tracks: vec![TrackId(5), TrackId(6)],
                    range: Some(ClockSpan { clock: ClockKey(1), span: span(0, self.puts) }),
                    over: Vec::new(),
                    from: None,
                    withheld: self.rng.below(2) == 0,
                }))
            }
        }
    }

    fn edit_of_cuts(&mut self) -> Option<CallOwned> {
        let start = self.rng.tick(10);
        let reach = Reach { start: Tick(start), end: Some(Tick(start + self.rng.tick(5))) };
        if self.rng.below(3) == 0 {
            let frontier = Some(Frontier { next: self.rng.below(60), backfill: None });
            let stretch = Stretch { track: TrackId(7), reach, frontier };
            return Some(CallOwned::Cut(CutOwned { run: run(1), stretches: vec![stretch], why: None }));
        }
        let there: Vec<FactRef> = self.m.state.cuts.keys().copied().filter(|of| self.m.in_force(EntryRef::Fact(*of))).collect();
        let of = self.rng.one_of(&there)?;
        let track = self.m.state.cuts.get(&of)?.stretches.first()?.track;
        let frontier = (self.rng.below(4) == 0).then(|| Frontier { next: self.rng.below(60), backfill: None });
        Some(CallOwned::Keep(KeepOwned { of, stretches: vec![Stretch { track, reach, frontier }] }))
    }

    /// A rule of a track, a stretch kept, or one let go or held again.
    fn edit_of_keep_rules(&mut self) -> Option<CallOwned> {
        let (run, track) = (run(3), TrackId(5 + self.rng.below(2)));
        match self.rng.below(3) {
            0 => {
                let window = KeepWindow { age: None, bytes: Some(Bytes::new(1 + self.rng.below(3))) };
                let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(0));
                let rule = (self.rng.below(4) > 0).then_some(rule);
                Some(CallOwned::SetKeepRule(SetKeepRule { run, track, rule }))
            }
            1 => {
                let start = self.rng.tick(50);
                let spans = vec![KeptSpan { track, span: span(start, start + 5) }];
                let by = NamedByOwned::Hand;
                Some(CallOwned::KeptStretch(KeptStretchOwned { run, spans, by, item: None, why: None, instead_of: None }))
            }
            _ => {
                let kept = &self.m.state.runs.get(&run)?.keep.kept;
                let there: Vec<_> = kept
                    .iter()
                    .map(|(of, k)| (*of, k.held))
                    .filter(|(of, _)| self.m.in_force(EntryRef::Fact(*of)))
                    .collect();
                let (of, held) = self.rng.one_of(&there)?;
                Some(CallOwned::HoldKept(HoldKept { of, held: !held }))
            }
        }
    }

    fn edit_of_files(&mut self) -> CallOwned {
        let file = FileId([self.rng.small(2); 32]);
        let path = format!("f{}.wwt", self.rng.below(50));
        match self.rng.below(3) {
            0 => CallOwned::Attach(AttachOwned { path, file, run: run(1), tracks: vec![TrackId(5)], extent: None }),
            1 => CallOwned::Relink(RelinkOwned { file, path }),
            _ => CallOwned::Detach(Detach { file }),
        }
    }

    fn edit_of_segments_and_pins(&mut self) -> CallOwned {
        let (from, to) = (ClockKey(1), ClockKey(2));
        let a0 = self.rng.tick(3) * 100;
        let track = TrackId(5 + self.rng.below(2));
        match self.rng.below(4) {
            0 => {
                let b0 = Tick(self.rng.tick(1000));
                let segment = MapSegment::new(Tick(a0), Some(Tick(a0 + 50)), b0, Ratio64::ONE, 0).expect("not empty");
                CallOwned::PutMapSegment(PutMapSegment { from, to, segment, one_way: false, from_run: None, to_run: None })
            }
            1 => CallOwned::DropMapSegment(DropMapSegment { from, to, a0: Tick(a0), from_run: None, to_run: None }),
            2 => {
                let range = Some(ClockSpan { clock: ClockKey(1), span: span(0, self.rng.tick(50)) });
                CallOwned::Pin(Pin { track, run: run(1), range })
            }
            _ => CallOwned::Unpin(Unpin { track, run: run(1) }),
        }
    }

    fn edit_of_mirrors_and_references(&mut self) -> CallOwned {
        let path = format!("m{}", self.rng.below(2));
        let project = ProjectId([50 + self.rng.small(2); 16]);
        match self.rng.below(4) {
            0 => CallOwned::SetMirror(SetMirrorOwned { path, tracks: Some(vec![TrackId(self.rng.below(9))]) }),
            1 => CallOwned::EndMirror(EndMirrorOwned { path }),
            2 => CallOwned::Reference(ReferenceOwned {
                project,
                path: format!("r{}.wwt", self.rng.below(50)),
                whole: false,
                extents: Vec::new(),
            }),
            _ => CallOwned::Dereference(Dereference { project }),
        }
    }

    fn edit_of_items(&mut self) -> Option<CallOwned> {
        let n = self.rng.below(4);
        let item = base_item(ITEMS.start + n, self.rng.tick(1000));
        let there: Vec<EntryRef> = self.m.state.items.keys().copied().collect();
        Some(match self.rng.below(5) {
            0 => CallOwned::DeleteItem(DeleteItem { id: self.rng.one_of(&there)? }),
            1 => {
                let at = self.m.next_ref(EntryTrack::Project);
                let new = |k| NewItemOwned {
                    item: UserItemOwned { id: at.item_id(k).expect("a small entry"), ..item.clone() },
                    credit: None,
                };
                CallOwned::PutItems(PutItemsOwned { items: vec![new(0), new(1)] })
            }
            2 => {
                let other = base_item(ITEMS.start + (n + 1) % 4, 0).id;
                let edits = vec![ItemEditOwned::Put(item), ItemEditOwned::Delete(DeleteItem { id: other })];
                CallOwned::EditItems(EditItemsOwned { edits })
            }
            _ => CallOwned::PutItem(item),
        })
    }

    /// Some puts shown and hidden, with an item and a path or without.
    fn edit_of_puts_shown(&mut self) -> Option<CallOwned> {
        let of = |puts: &BTreeMap<FactRef, PutState>| puts.keys().copied().collect::<Vec<_>>();
        let (withheld, shown) = (of(&self.m.state.withheld), of(&self.m.state.puts));
        let mut some = |all: Vec<FactRef>| all.into_iter().filter(|_| self.rng.below(3) == 0).collect::<Vec<_>>();
        let (show, hide) = (some(withheld), some(shown));
        if show.is_empty() && hide.is_empty() {
            return None;
        }
        let items = (self.rng.below(2) == 0).then(|| self.edit_of_items()).flatten();
        let paths = (self.rng.below(2) == 0).then(|| self.edit_of_paths()).flatten();
        Some(CallOwned::ShowPuts(ShowPutsOwned {
            show,
            hide,
            items: items.map(|c| c.item_edits().to_vec()).unwrap_or_default(),
            paths: paths.map(|c| c.path_edits().to_vec()).unwrap_or_default(),
        }))
    }

    fn edit_of_paths(&mut self) -> Option<CallOwned> {
        const NAMES: [&str; 6] = ["files/a", "data/a", "scripts/a", "settings/a", "settings/b", "settings/c"];
        let path = self.rng.one_of(&NAMES)?;
        let other = self.rng.one_of(&NAMES).filter(|o| *o != path)?;
        let n = self.rng.small(200);
        Some(match self.rng.below(6) {
            0 => edit(vec![remove(path)]),
            1 => {
                let value = self.m.state.paths.get(path)?.clone();
                let to = PutPathOwned { path: other.into(), value, moved_from: Some(path.into()) };
                edit(vec![PathEditOwned::Put(to), remove(path)])
            }
            2 | 3 => edit(vec![put(path, n), put(other, n)]),
            _ => edit(vec![put(path, n)]),
        })
    }

    /// Apply `call`: a refused one changes nothing, and after either the state is the one of the entries in force.
    fn make(&mut self, actor: Actor, call: CallOwned) -> Result<EntryRef, Refusal> {
        let before = self.m.clone();
        let bytes_max = before.undo_bytes_max(&call).expect("encodes");
        match self.m.apply(Tick(0), actor, &call) {
            Err(r) => {
                assert_eq!(format!("{:?}", self.m), format!("{before:?}"), "{call:?} refused as {r:?}");
                if let Refusal::ChangedSince { by, .. } = r {
                    assert!(self.m.in_force(by), "the entry named is in force: {call:?} refused as {r:?}");
                }
                Err(r)
            }
            Ok((at, inverse)) => {
                let what = format!("{call:?} at {at:?}");
                let bytes: usize = inverse.iter().map(|c| c.to_ww_bytes_owned().expect("encodes").len()).sum();
                assert!(bytes <= bytes_max, "{bytes} bytes undo {what}, {bytes_max} said");
                put_slots(&mut self.written, &self.m, at, &what);
                self.log.push(Made { at, actor, call, undoable: !inverse.is_empty() });
                let replayed = self.replayed();
                assert_same(&replayed.state, &self.m.state, &what);
                for (of, cut) in &replayed.state.cuts {
                    assert_eq!(self.m.state.cuts.get(of), Some(cut), "{what}: the cut {of:?} with its keeps");
                }
                Ok(at)
            }
        }
    }

    /// The base with the edits in force alone applied, in the order they were made.
    fn replayed(&self) -> ProjectModel {
        let mut m = self.base.clone();
        for e in &self.log {
            // a keep brought back by its actor while the cut of another is undone keeps nothing
            let on_no_cut = matches!(&e.call, CallOwned::Keep(k) if !self.m.in_force(EntryRef::Fact(k.of)));
            if e.call.of().is_none() && self.m.in_force(e.at) && !on_no_cut {
                let (at, _) = m.apply(Tick(0), e.actor, &e.call).unwrap_or_else(|r| panic!("{:?} replayed: {r:?}", e.call));
                assert_eq!(at, e.at, "it keeps its number");
            } else {
                m.pass_over(e.call.track());
            }
        }
        m
    }

    /// The next undo or redo of `actor` read off the log, with what it steps over.
    fn next(&self, actor: Actor, over: UndoKinds, redo: bool) -> Option<(CallOwned, Vec<EntryRef>)> {
        let mut stepped_over = Vec::new();
        for e in self.log.iter().rev().filter(|e| e.actor == actor && self.m.in_force(e.at)) {
            let is_undo = matches!(e.call, CallOwned::Undo(_));
            let is_edit = e.undoable && !is_undo && !matches!(e.call, CallOwned::Redo(_));
            if !(is_edit || redo && is_undo) {
                continue;
            }
            let kinds = self.m.undo_kinds(e.at);
            if !kinds.is_empty() && kinds.iter().all(|k| over.has(k)) {
                stepped_over.push(e.at);
                continue;
            }
            return match (redo, is_undo) {
                (true, true) => Some((CallOwned::Redo(Redo { of: e.at }), stepped_over)),
                (true, false) => None,
                (false, _) => Some((CallOwned::Undo(Undo { of: e.at }), stepped_over)),
            };
        }
        None
    }

    /// The undo or redo `actor` makes next, held against the log.
    fn step(&self, actor: Actor, over: UndoKinds, redo: bool) -> Option<UndoStep> {
        let step = if redo {
            self.m.redo_step(actor.id, over)
        } else {
            self.m.undo_step(actor.id, over)
        };
        let got = step.clone().map(|s| (s.call, s.stepped_over));
        assert_eq!(got, self.next(actor, over, redo), "redo {redo} over {over:?}");
        if over.is_empty() {
            let plain = if redo {
                self.m.redo_next(actor.id)
            } else {
                self.m.undo_next(actor.id)
            };
            assert_eq!(plain, step.clone().map(|s| s.call), "an empty list gives the order without one");
        }
        step
    }

    /// An edit, a revert, an undo or a redo by one of the actors.
    fn make_one(&mut self, tally: &mut Tally) {
        let actor = if self.rng.below(3) == 0 { OTHER } else { ACTOR };
        match self.rng.below(20) {
            0..=8 => {
                let Some(call) = self.edit() else { return };
                let name = name_of(&call);
                if self.make(actor, call).is_ok() {
                    tally.edits.insert(name);
                }
            }
            9 => {
                let made: Vec<EntryRef> = self.log.iter().map(|e| e.at).collect();
                let Some(of) = self.rng.one_of(&made) else { return };
                tally.reverted += usize::from(self.make(actor, CallOwned::Revert(Revert { of })).is_ok());
            }
            n => {
                let redo = n > 14;
                let over = self.rng.list();
                let Some(step) = self.step(actor, over, redo) else { return };
                tally.over += usize::from(!step.stepped_over.is_empty());
                match self.make(actor, step.call) {
                    Ok(_) if redo => tally.redone += 1,
                    Ok(_) => tally.undone += 1,
                    Err(Refusal::ChangedSince { .. }) => tally.changed_since += 1,
                    Err(_) => {}
                }
            }
        }
    }
}

fn fact_of(at: EntryRef) -> FactRef {
    match at {
        EntryRef::Fact(f) => f,
        EntryRef::Project(_) => panic!("on a facts track"),
    }
}

/// The variant's name.
fn name_of(call: &CallOwned) -> String {
    format!("{call:?}").split('(').next().expect("a name").to_owned()
}

/// How often the random calls came to what they are to try.
#[derive(Debug, Default)]
struct Tally {
    undone: usize,
    redone: usize,
    /// Undos and redos that stepped over an entry
    over: usize,
    /// Undos and redos refused for a change since
    changed_since: usize,
    reverted: usize,
    /// The edits made, by name
    edits: BTreeSet<String>,
}

/// After any edits, undos and redos of two actors under lists that change, the state is the one the entries in force
/// make, each applied in its order; what is refused changes nothing.
#[test]
fn the_state_is_what_the_entries_in_force_make() {
    let mut tally = Tally::default();
    for seed in 0..SEEDS {
        let mut r = Random::new(seed);
        for _ in 0..STEPS {
            r.make_one(&mut tally);
        }
    }
    let least = [tally.undone, tally.redone, tally.over, tally.changed_since, tally.reverted].into_iter().min();
    assert!(least > Some(10), "each was tried: {tally:?}");
    // a copy laid beside the project has a kind and nothing undoes it
    let by_kind = every_call()
        .into_iter()
        .filter(|c| !c.undo_kinds().is_empty() && !matches!(c, CallOwned::Absorb(_)));
    let mut want: BTreeSet<String> = by_kind.map(|c| name_of(&c)).collect();
    want.insert("DeleteItem".to_owned());
    assert_eq!(tally.edits, want, "an edit of each kind was made");
}

/// A table with run 1's data at `path`.
fn put_table(path: &str, moved_from: Option<&str>) -> PathEditOwned {
    let value = typed_value(1, vec![run(1)]);
    PathEditOwned::Put(PutPathOwned { path: path.into(), value, moved_from: moved_from.map(Into::into) })
}

/// Pieces trimmed away with run 1.
fn trim() -> CallOwned {
    CallOwned::Prune(PruneOwned { pieces: vec![0], runs: Some(vec![run(1)]), forgets: vec![] })
}

/// No undo and no redo brings back a table whose run a trim took, by the calls it applies and not by those of the
/// entry it names; an entry read back is applied all the same.
#[test]
fn a_table_whose_run_is_gone_does_not_come_back() {
    let gone = Err(Refusal::Missing(Missing::Run(run(1))));
    let mut m = begun();
    apply(&mut m, &edit(vec![put_table("data/a", None)]));
    apply(&mut m, &edit(vec![remove("data/a")]));
    let undo_remove = m.undo_next(ACTOR.id).expect("the removal");
    assert_eq!(m.check_attachments(&undo_remove), Ok(()), "while the run is there");
    let mut undone = m.clone();
    apply(&mut m, &trim());
    assert_eq!(m.check_attachments(&undo_remove), gone, "an undo");
    apply(&mut m, &undo_remove);

    for _ in 0..2 {
        step(&mut undone, ACTOR, UndoKinds::NONE, false);
    }
    apply(&mut undone, &trim());
    let redo_put = undone.redo_next(ACTOR.id).expect("the put");
    assert_eq!(undone.check_attachments(&redo_put), gone, "a redo");
}

/// A table whose run is lost while it is there keeps its undos: a move of it is taken back.
#[test]
fn a_table_there_without_its_run_is_moved_back() {
    let mut m = begun();
    apply(&mut m, &edit(vec![put_table("data/a", None)]));
    apply(&mut m, &edit(vec![put_table("data/b", Some("data/a")), remove("data/a")]));
    apply(&mut m, &trim());
    let undo = m.undo_next(ACTOR.id).expect("the move");
    assert_eq!(m.check_attachments(&undo), Ok(()));
    apply(&mut m, &undo);
    assert!(m.state.paths.contains_key("data/a"));
}

/// The bytes an undo needs are those of what it applies: after a redo that is not what the edit first took away.
#[test]
fn an_undo_needs_the_blobs_of_what_it_applies() {
    let mut m = begun();
    let blob = |n| BlobRef { hash: ContentHash([n; 32]), len: 10 };
    let with = |n| CallOwned::PutItem(UserItemOwned { attachments: vec![blob(n)], ..base_item(1, 0) });
    apply(&mut m, &with(1));
    let of = apply(&mut m, &with(2));
    let undo = CallOwned::Undo(Undo { of });
    assert_eq!(m.unheld_blobs(&undo), BTreeSet::from([blob(1), blob(2)]));
    let undone = apply(&mut m, &undo);
    step(&mut m, ACTOR, UndoKinds::NONE, false);
    apply(&mut m, &CallOwned::Redo(Redo { of: undone }));
    assert_eq!(m.unheld_blobs(&undo), BTreeSet::from([blob(2)]), "the first version is not put back");
}
