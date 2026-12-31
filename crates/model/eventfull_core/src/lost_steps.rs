//! Undos and redos that can't be made because a compact removed what they need (CORE-262, CORE-267), and the answers of the
//! questions which one is next.
//!
//! What takes an edit back is known: the calls that undo its last turn. One of them that shows, hides, restores or names
//! a removed run is refused for good, and so is the undo of the edit. One that brings back an item or a path's value
//! without its bytes, or on a clock nothing knows any more, is not offered while they are missing: whoever names the edit
//! still gets the rest. What waits on such an edit is lost with it: an older change of the same, and a call that needs an
//! item, a path or a put as only that edit leaves it.
//!
//! It is worked out from the entries and the state, so it says the same of a project opened again, of a follower, and of a
//! compact that an older build made. An app asks for the next step at every frame, so the answers are kept until the next
//! entry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::vec::Vec;

use crate::entry::{CallOwned, DeleteItem, Dereference, EntryRef, FactRef};
use crate::ids::RunId;
use crate::model::{ProjectModel, Subject, facts_of, subjects};
use crate::paths::PathKey;
use crate::undo_kinds::{UndoKinds, UndoStep};
use crate::user::ActorId;
use crate::{PathEditOwned, UserItemOwned};

/// Answers kept of one state of a project: an app asks for an undo and a redo of a person or two.
const STEPS_KEPT_MAX: usize = 16;

/// Which way a step goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    Undo,
    Redo,
}

/// A question for the next step: whose, which way, and what is stepped over.
type Question = (ActorId, Way, UndoKinds);

/// What is known of a model's next undos and redos until it changes.
#[derive(Default)]
pub(crate) struct KeptSteps(Mutex<Vec<(Question, Option<Arc<UndoStep>>)>>);

/// What was asked of a model is no part of what it is.
impl core::fmt::Debug for KeptSteps {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KeptSteps").finish_non_exhaustive()
    }
}

/// A copy asks anew: it is made to be changed.
impl Clone for KeptSteps {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl KeptSteps {
    fn held(&self) -> MutexGuard<'_, Vec<(Question, Option<Arc<UndoStep>>)>> {
        self.0.lock().expect("nothing panics while it holds the kept steps")
    }

    /// The model changed.
    pub(crate) fn forget(&mut self) {
        self.0.get_mut().expect("nothing panics while it holds the kept steps").clear();
    }

    /// The answer to `question`, by `find` where it is not kept. Two that ask at once may both find it.
    pub(crate) fn step(&self, question: Question, find: impl FnOnce() -> Option<UndoStep>) -> Option<Arc<UndoStep>> {
        if let Some((_, step)) = self.held().iter().find(|(q, _)| *q == question) {
            return step.clone();
        }
        let found = find().map(Arc::new);
        let mut kept = self.held();
        if kept.len() >= STEPS_KEPT_MAX {
            kept.remove(0);
        }
        kept.push((question, found.clone()));
        found
    }
}

/// Which edits can't be turned as the project is, found as they are asked for in one state of a model.
pub(crate) struct LostSteps<'a> {
    model: &'a ProjectModel,
    known: BTreeMap<EntryRef, bool>,
    /// The newest entry in force on each subject asked for
    writers: BTreeMap<Subject, Option<EntryRef>>,
}

/// What turning an edit now would meet.
enum Turn {
    /// A call for a removed run, or for bytes or a clock that are gone
    Lost,
    /// It goes once these edits are turned, or right away where there is none
    After(Vec<EntryRef>),
}

/// Where a user item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    Gone,
    /// It has no parent
    Root,
    Under(EntryRef),
}

impl Standing {
    fn of(item: &UserItemOwned) -> Self {
        item.parent.map_or(Self::Root, Self::Under)
    }
}

/// The user items as the calls applied so far leave them.
struct Items<'a> {
    model: &'a ProjectModel,
    changed: BTreeMap<EntryRef, Standing>,
}

impl Items<'_> {
    fn standing(&self, id: EntryRef) -> Standing {
        let in_state = || self.model.state.items.get(&id).map_or(Standing::Gone, Standing::of);
        self.changed.get(&id).copied().unwrap_or_else(in_state)
    }

    /// The items the state holds under `id` that are still there.
    fn children(&self, id: EntryRef) -> Vec<EntryRef> {
        self.model.children(id).filter(|c| self.standing(*c) == Standing::Under(id)).collect()
    }

    /// Put `item`; the items that stand in the way as they are.
    fn put(&mut self, item: &UserItemOwned) -> Vec<EntryRef> {
        let mut wrong = Vec::new();
        if let Some(parent) = item.parent {
            if self.standing(parent) != Standing::Root {
                wrong.push(parent);
            }
            wrong.extend(self.children(item.id));
        }
        self.changed.insert(item.id, Standing::of(item));
        wrong
    }

    /// Delete item `id` with its children; the item where it is not there.
    fn delete(&mut self, id: EntryRef) -> Option<EntryRef> {
        let wrong = (self.standing(id) == Standing::Gone).then_some(id);
        for child in self.children(id) {
            self.changed.insert(child, Standing::Gone);
        }
        self.changed.insert(id, Standing::Gone);
        wrong
    }
}

impl<'a> LostSteps<'a> {
    pub(crate) fn of(model: &'a ProjectModel) -> Self {
        Self { model, known: BTreeMap::new(), writers: BTreeMap::new() }
    }

    /// Whether taking entry `of` back, by an undo or a redo, needs what a compact removed.
    pub(crate) fn is_lost(&mut self, of: EntryRef) -> bool {
        let (edit, leaves) = self.model.turned_by(of);
        if self.model.in_force(edit) == leaves {
            return self.is_stuck(edit);
        }
        // the state is as wanted: only a later change of the same is in the way
        let mut later = Vec::new();
        self.later(edit, &mut later);
        later.into_iter().any(|by| self.is_stuck(by))
    }

    /// Whether edit `edit` stays as it is, in force or out of it: its turn, or that of an edit it waits on, is lost.
    fn is_stuck(&mut self, edit: EntryRef) -> bool {
        // depth first without recursion: a chain of changes is as long as the project is old
        let mut from: BTreeMap<EntryRef, EntryRef> = BTreeMap::from([(edit, edit)]);
        let mut open = vec![edit];
        while let Some(at) = open.pop() {
            let turn = match self.known.get(&at) {
                Some(false) => continue,
                Some(true) => Turn::Lost,
                None => self.turn(at),
            };
            match turn {
                Turn::Lost => {
                    // all on the way here wait on it; the first asked for is its own `from`
                    let mut x = Some(at);
                    while let Some(on_way) = x {
                        self.known.insert(on_way, true);
                        x = from.get(&on_way).copied().filter(|before| *before != on_way);
                    }
                    return true;
                }
                Turn::After(edits) => {
                    for next in edits {
                        from.entry(next).or_insert_with(|| {
                            open.push(next);
                            at
                        });
                    }
                }
            }
        }
        // none of those reached is lost
        self.known.extend(from.into_keys().map(|at| (at, false)));
        false
    }

    /// What turning edit `edit` meets now.
    fn turn(&mut self, edit: EntryRef) -> Turn {
        let model = self.model;
        let Some((_, calls)) = model.call_and_inverse(model.turns.last(edit)) else {
            return Turn::After(Vec::new());
        };
        if calls
            .iter()
            .any(|c| self.needs_removed(c) || model.puts_without_bytes(c) || model.puts_on_forgotten_clock(c))
        {
            return Turn::Lost;
        }
        let mut after = Vec::new();
        self.later(edit, &mut after);
        let place = model.place_of(edit).unwrap_or(0);
        for subject in wrong_for(model, calls) {
            after.extend(self.left_by(&subject, place));
        }
        if !after.is_empty() {
            // a later edit may leave there what is gone again once it is taken back
            let made_on = needed(calls).into_iter().filter_map(|s| made_on(model, &s, place));
            after.extend(made_on.filter(|at| !model.in_force(*at)));
        }
        Turn::After(after)
    }

    fn is_removed(&self, run: RunId) -> bool {
        self.model.state.runs.get(&run).is_some_and(|r| r.removed)
    }

    /// Whether `call` is refused for good for a run it shows, hides, restores or names.
    fn needs_removed(&self, call: &CallOwned) -> bool {
        match call {
            CallOwned::Put(p) => self.is_removed(p.run),
            CallOwned::Pin(p) => self.is_removed(p.run),
            CallOwned::DeleteRun(r) | CallOwned::RestoreRun(r) => self.is_removed(r.run),
            CallOwned::ShowPuts(s) => s.show.iter().chain(&s.hide).any(|put| self.is_removed(put.run)) || self.names_removed(&s.paths),
            CallOwned::EditPaths(e) => self.names_removed(&e.edits),
            CallOwned::SetKeepRule(s) => self.is_removed(s.run),
            CallOwned::HoldKept(h) => self.is_removed(h.of.run),
            // a withheld put of a removed run is still withdrawn; one that is gone is never put again
            CallOwned::Withdraw(w) => self.is_removed(w.put.run) && !has_tracks(self.model, w.put, &w.tracks),
            _ => false,
        }
    }

    fn names_removed(&self, edits: &[PathEditOwned]) -> bool {
        edits.iter().filter_map(PathEditOwned::value).flat_map(|v| &v.runs).any(|run| self.is_removed(*run))
    }

    /// Put the next entry in force after edit `edit` on each of its subjects in `out`: it is taken back first.
    fn later(&mut self, edit: EntryRef, out: &mut Vec<EntryRef>) {
        let model = self.model;
        let (Some((call, inverse)), Some(place)) = (model.call_and_inverse(edit), model.place_of(edit)) else {
            return;
        };
        for subject in subjects(edit, call, inverse) {
            if self.writer(&subject).and_then(|w| model.place_of(w)).is_none_or(|w| w <= place) {
                continue;
            }
            let changes = model.touched.get(&subject).map_or(&[][..], Vec::as_slice);
            let after = changes.partition_point(|at| model.place_of(*at).unwrap_or(0) <= place);
            out.extend(changes.iter().skip(after).find(|at| model.in_force(**at)));
        }
    }

    /// The edit whose turn makes `subject` what an edit at `place` left or met, where it is not: a later one still in
    /// force, or the earlier one it was made on: the newest that left force only since, else the first out of force.
    fn left_by(&mut self, subject: &Subject, place: u64) -> Option<EntryRef> {
        let model = self.model;
        let writer = self.writer(subject);
        let written = writer.and_then(|w| model.place_of(w));
        if written.is_some_and(|w| w > place) {
            return writer;
        }
        let changes = model.touched.get(subject)?;
        let after = changes.partition_point(|at| model.place_of(*at) <= written);
        let first = || changes.get(after).copied().filter(|at| model.place_of(*at).is_some_and(|p| p < place));
        made_on(model, subject, place).filter(|at| model.place_of(*at) > written).or_else(first)
    }

    /// [ProjectModel::writer], kept.
    fn writer(&mut self, subject: &Subject) -> Option<EntryRef> {
        if let Some(writer) = self.writers.get(subject) {
            return *writer;
        }
        let writer = self.model.writer(subject);
        self.writers.insert(subject.clone(), writer);
        writer
    }
}

/// The edit of `subject` that an edit at `place` was made on: the newest before it that was in force then, as far as its last
/// turn tells.
fn made_on(model: &ProjectModel, subject: &Subject, place: u64) -> Option<EntryRef> {
    let changes = model.touched.get(subject)?;
    let before = changes.partition_point(|at| model.place_of(*at) < Some(place));
    let was_in_force = |at: &&EntryRef| model.in_force(**at) || model.place_of(model.turns.last(**at)) > Some(place);
    changes.get(..before)?.iter().rev().find(was_in_force).copied()
}

/// What `calls` need to be as they met it: items and paths they remove, parents of items, puts they show, hide or withdraw,
/// runs they hide or restore.
fn needed(calls: &[CallOwned]) -> BTreeSet<Subject> {
    let mut needed = BTreeSet::new();
    for call in calls {
        match call {
            CallOwned::PutItem(item) => needed.extend(item.parent.map(Subject::Item)),
            CallOwned::DeleteItem(DeleteItem { id }) => _ = needed.insert(Subject::Item(*id)),
            CallOwned::Withdraw(w) => _ = needed.insert(Subject::Put(w.put)),
            CallOwned::DeleteRun(r) | CallOwned::RestoreRun(r) => _ = needed.insert(Subject::Run(r.run)),
            CallOwned::ShowPuts(s) => needed.extend(s.show.iter().chain(&s.hide).map(|put| Subject::Put(*put))),
            _ => {}
        }
        let removed = call.path_edits().iter().filter(|e| e.value().is_none()).filter_map(PathEditOwned::path);
        needed.extend(removed.map(|path| Subject::Path(PathKey::of(path))));
    }
    needed
}

/// Whether put `put` is there, shown or withheld, with each of `tracks`.
fn has_tracks(model: &ProjectModel, put: FactRef, tracks: &[crate::TrackId]) -> bool {
    let state = model.state.puts.get(&put).or_else(|| model.state.withheld.get(&put));
    state.is_some_and(|s| tracks.iter().all(|t| s.tracks.contains(t)))
}

/// What `calls`, applied in order, would find other than they need it: missing, or in the way.
fn wrong_for(model: &ProjectModel, calls: &[CallOwned]) -> BTreeSet<Subject> {
    let state = &model.state;
    let mut items = Items { model, changed: BTreeMap::new() };
    let mut wrong = BTreeSet::new();
    let is_hidden = |run: &RunId| state.runs.get(run).is_some_and(|r| r.hidden);
    for call in calls {
        match call {
            CallOwned::RestoreRun(r) if !is_hidden(&r.run) => _ = wrong.insert(Subject::Run(r.run)),
            CallOwned::PutItem(item) => wrong.extend(items.put(item).into_iter().map(Subject::Item)),
            CallOwned::DeleteItem(DeleteItem { id }) => wrong.extend(items.delete(*id).map(Subject::Item)),
            CallOwned::Withdraw(w) if !has_tracks(model, w.put, &w.tracks) => _ = wrong.insert(Subject::Put(w.put)),
            CallOwned::ShowPuts(s) => {
                let hidden = s.hide.iter().filter(|put| !state.puts.contains_key(put));
                let shown = s.show.iter().filter(|put| !state.withheld.contains_key(put));
                wrong.extend(hidden.chain(shown).map(|put| Subject::Put(*put)));
            }
            // it stays while something shows the run
            CallOwned::DeleteRun(r) => {
                wrong.extend(is_hidden(&r.run).then_some(Subject::Run(r.run)));
                wrong.extend(state.puts.range(facts_of(r.run)).map(|(put, _)| Subject::Put(*put)));
                wrong.extend(state.pins.keys().filter(|(_, run)| *run == r.run).map(|(t, run)| Subject::Pin(*t, *run)));
                wrong.extend(model.paths_of_run(r.run).map(|path| Subject::Path(PathKey::of(path))));
            }
            CallOwned::Dereference(Dereference { project }) => {
                let from = state.puts.iter().filter(|(_, p)| p.from == Some(*project));
                wrong.extend(from.map(|(put, _)| Subject::Put(*put)));
            }
            _ => {}
        }
        let gone = |e: &&PathEditOwned| e.value().is_none() && e.path().is_some_and(|p| !state.paths.contains_key(p));
        let gone = call.path_edits().iter().filter(gone).filter_map(PathEditOwned::path);
        wrong.extend(gone.map(|path| Subject::Path(PathKey::of(path))));
    }
    wrong
}
