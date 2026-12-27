//! Undo and redo that step over entries of some kinds (CORE-239).
//!
//! A person may choose that undo leaves settings alone, say. The kinds only choose which of the actor's own entries is
//! next ([ProjectModel::undo_step], [ProjectModel::redo_step]); the undo itself is the one of [ProjectFile::undo_as],
//! refused whole where a later entry changed the same, one stepped over among them
//! ([ChangedSince](eventfull_core::Refusal::ChangedSince)).
//!
//! The choice and the entry are made under one lock: what [Undone] tells is what was written.

use eventfull_core::{Actor, ActorId, CallOwned, EntryRef, ProjectModel, UndoKinds, UndoStep};

use crate::error::{Refused, StoreError};
use crate::{CallMadeError, ProjectFile, Store};

/// An undo or a redo made, and what it passed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    /// The entry of the undo or the redo itself
    pub at: EntryRef,
    /// The entry whose change it took back or brought back; `at` itself where a hook made another call of it that
    /// takes nothing back
    pub edit: EntryRef,
    /// The actor's newer entries in force it stepped over, the newest first: edits, and for a redo undos too. None where
    /// a hook made another call of it
    pub stepped_over: Vec<EntryRef>,
}

/// The choice of an actor's next undo or redo where some kinds are stepped over.
type Next = fn(&ProjectModel, ActorId, UndoKinds) -> Option<UndoStep>;

impl ProjectFile {
    /// Undo `actor`'s newest edit in force that `over` does not step over, made by `actor`, through the hook as
    /// [ProjectFile::call]. An entry is stepped over only when each of its kinds is in `over`; with none in it this is
    /// [ProjectFile::undo_as]. Another actor's entries are neither undone nor counted as stepped over.
    ///
    /// # Errors
    ///
    /// [Refused::NothingToUndo] when no edit is left, and
    /// [Refusal::ChangedSince](eventfull_core::Refusal::ChangedSince) naming the later entry in force that changed the
    /// same. Nothing changes then.
    pub fn undo_by(&self, actor: Actor, over: UndoKinds) -> Result<Undone, StoreError> {
        self.step_by(actor, over, ProjectModel::undo_step, Refused::NothingToUndo)
    }

    /// Redo `actor`'s newest undo in force that `over` does not step over, made after its last edit in force that `over`
    /// does not step over either; made by `actor`, through the hook as [ProjectFile::call]. With no kind in `over` this
    /// is [ProjectFile::redo_as].
    ///
    /// # Errors
    ///
    /// [Refused::NothingToRedo] when there is no such undo, and
    /// [Refusal::ChangedSince](eventfull_core::Refusal::ChangedSince) naming the later entry in force that changed the
    /// same. Nothing changes then.
    pub fn redo_by(&self, actor: Actor, over: UndoKinds) -> Result<Undone, StoreError> {
        self.step_by(actor, over, ProjectModel::redo_step, Refused::NothingToRedo)
    }

    /// The undo [ProjectFile::undo_by] would make now, and what it would step over; none when no edit is left. Whether it
    /// would be refused is not told.
    pub fn undo_next_by(&self, actor: Actor, over: UndoKinds) -> Option<UndoStep> {
        self.inner().ask_history_to_write(|m| m.undo_step(actor.id, over))
    }

    /// The redo [ProjectFile::redo_by] would make now, and what it would step over; none when there is none. Whether it
    /// would be refused is not told.
    pub fn redo_next_by(&self, actor: Actor, over: UndoKinds) -> Option<UndoStep> {
        self.inner().ask_history_to_write(|m| m.redo_step(actor.id, over))
    }

    fn step_by(&self, actor: Actor, over: UndoKinds, next: Next, nothing: Refused) -> Result<Undone, StoreError> {
        // where no entry held is next, those before the slots of the open are read first
        self.inner().ask_history_to_write(|m| next(m, actor.id, over));
        let mut chosen = None;
        let made = self.call_made_as(actor, |model, _| -> Result<CallOwned, Refused> {
            let UndoStep { call, edit, stepped_over } = next(model, actor.id, over).ok_or(nothing)?;
            chosen = Some((call.clone(), edit, stepped_over));
            Ok(call)
        });
        let at = made.map_err(|e| match e {
            CallMadeError::Maker(refused) => StoreError::Refused(refused),
            CallMadeError::Store(e) => e,
        })?;
        let (call, edit, stepped_over) = chosen.expect("a call is made only of a step chosen");
        // a hook may have put another call in its place
        let instead = self.inner().with_model(|m| (m.call_of(at) != Some(&call)).then(|| edit_of(m, at)));
        Ok(match instead {
            None => Undone { at, edit, stepped_over },
            Some(edit) => Undone { at, edit, stepped_over: Vec::new() },
        })
    }
}

/// The edit that entry `at` takes back or brings back; `at` for an edit.
fn edit_of(model: &ProjectModel, at: EntryRef) -> EntryRef {
    let named = |x: &EntryRef| model.call_of(*x).and_then(CallOwned::of);
    std::iter::successors(Some(at), named).last().unwrap_or(at)
}

impl Store {
    /// [ProjectFile::undo_by]. Subscribers hear of it.
    pub fn undo_by(&self, actor: Actor, over: UndoKinds) -> Result<Undone, StoreError> {
        let undone = self.inner.project.undo_by(actor, over)?;
        self.inner.raise();
        Ok(undone)
    }

    /// [ProjectFile::redo_by]. Subscribers hear of it.
    pub fn redo_by(&self, actor: Actor, over: UndoKinds) -> Result<Undone, StoreError> {
        let redone = self.inner.project.redo_by(actor, over)?;
        self.inner.raise();
        Ok(redone)
    }

    /// [ProjectFile::undo_next_by].
    pub fn undo_next_by(&self, actor: Actor, over: UndoKinds) -> Option<UndoStep> {
        self.inner.project.undo_next_by(actor, over)
    }

    /// [ProjectFile::redo_next_by].
    pub fn redo_next_by(&self, actor: Actor, over: UndoKinds) -> Option<UndoStep> {
        self.inner.project.redo_next_by(actor, over)
    }
}
