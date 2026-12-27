//! The entries before the slots an open started from, read when they are first asked for (CORE-248).
//!
//! An open of a project in one file starts from the slots its newest piece carries ([super::state]): the model holds the
//! state and none of the entries before. The first question they answer (an undo, a redo or a revert of one of them, the
//! call one made) has them read, once: every entry is applied from the project's first, and the model made takes the
//! place of the other when it is the same project at the same place. Where the entries don't give that state (some are
//! lost), the model stays as it is and the call is refused ([Missing::BeforeSnapshot]).
//!
//! [Missing::BeforeSnapshot]: eventfull_core::Missing::BeforeSnapshot

use eventfull_core::{CallOwned, EntryRef, ProjectModel};

use super::{Home, ProjectInner, Written, state};
use crate::error::StoreError;
use crate::files::away;

impl ProjectInner {
    /// What `ask` finds in the model; asked again with every entry held where it finds nothing in a model that lacks
    /// some. A project open to read reads no entry for it: only a writer acts on the answer, and a view that asks at each
    /// frame would read the whole file.
    pub(crate) fn ask_history<R>(&self, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        let mut w = self.lock();
        let found = ask(&w.model);
        // entries that don't read are told by the check; the answer stays none
        if found.is_some() || self.read_only || !self.read_history(&mut w).unwrap_or(false) {
            return found;
        }
        ask(&w.model)
    }

    /// What `ask` finds of entry `at` alone: nothing is read where it doesn't lie before the slots of the open, as for an
    /// entry the project never held.
    pub(crate) fn ask_entry<R>(&self, at: EntryRef, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        let mut w = self.lock();
        let found = ask(&w.model);
        if found.is_some() || !w.model.is_before_slots(at) || !self.read_history(&mut w).unwrap_or(false) {
            return found;
        }
        ask(&w.model)
    }

    /// Have every entry held where the model lacks that which `call` takes back.
    pub(super) fn history_for(&self, w: &mut Written, call: &CallOwned) -> Result<(), StoreError> {
        match call.of() {
            Some(of) if w.model.is_before_slots(of) => self.read_history(w).map(drop),
            _ => Ok(()),
        }
    }

    /// Have every entry held that an undo can reach: what it needs is not let go of.
    pub(super) fn hold_history(&self) -> Result<(), StoreError> {
        self.read_history(&mut self.lock()).map(drop)
    }

    /// Read the entries before the slots the model of `w` started from; false where it lacks none, or they don't give
    /// this state.
    fn read_history(&self, w: &mut Written) -> Result<bool, StoreError> {
        let Home::File(path) = &self.home else { return Ok(false) };
        if w.history_ended || !w.model.starts_from_slots() {
            return Ok(false);
        }
        if !self.read_only {
            // the entries of this open are in the file before it is read
            self.mux()?.flush().map_err(StoreError::Mux)?;
        }
        let r = super::entries_through(&self.files, path)?;
        let start = state::Start::first(self.id);
        let until = w.model.next_place();
        let read = away::whole(|| super::replay(&r, (start, Some(until)), None, self.resolver.as_deref()))?;
        let took = read.refused.is_empty() && read.missing.is_empty() && w.model.take_history(read.model);
        w.history_ended = !took;
        Ok(took)
    }
}
