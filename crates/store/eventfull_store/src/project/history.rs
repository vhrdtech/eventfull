//! The entries before the slots an open started from, read when they are first asked for (CORE-248).
//!
//! An open of a project in one file starts from the slots its newest piece carries ([super::state]): the model holds the
//! state and none of the entries before. The first question they answer (an undo, a redo or a revert of one of them, the
//! call one made) has them read, once: every entry is applied from the project's first, and the model made takes the
//! place of the other when it is the same project at the same place. Where the entries don't give that state (some are
//! lost), the model stays as it is and the call is refused ([Missing::BeforeSnapshot]).
//!
//! [Missing::BeforeSnapshot]: eventfull_core::Missing::BeforeSnapshot

use eventfull_core::{CallOwned, ProjectModel};

use super::{Home, ProjectInner, Written, state};
use crate::error::StoreError;
use crate::files::away;

impl ProjectInner {
    /// What `ask` finds in the model; asked again with every entry held where it finds nothing in a model that lacks
    /// some.
    pub(crate) fn ask_history<R>(&self, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        let mut w = self.lock();
        if let Some(found) = ask(&w.model) {
            return Some(found);
        }
        // entries that don't read are told by the next open; the answer stays none
        let read = self.read_history(&mut w).unwrap_or(false);
        if read { ask(&w.model) } else { None }
    }

    /// [Self::ask_history] of what only a writer can act on: a project open to read reads no entry for it, as a view that
    /// asks at each frame would read the whole file.
    pub(crate) fn ask_history_to_write<R>(&self, ask: impl Fn(&ProjectModel) -> Option<R>) -> Option<R> {
        if self.read_only {
            return ask(&self.lock().model);
        }
        self.ask_history(ask)
    }

    /// Have every entry held where the model lacks that which `call` takes back.
    pub(super) fn history_for(&self, w: &mut Written, call: &CallOwned) -> Result<(), StoreError> {
        match call.of() {
            Some(of) if w.model.is_before_slots(of) => self.read_history(w).map(drop),
            _ => Ok(()),
        }
    }

    /// Read the entries before the slots the model of `w` started from; false where it lacks none, or they don't give
    /// this state.
    fn read_history(&self, w: &mut Written) -> Result<bool, StoreError> {
        let Home::File(path) = &self.home else { return Ok(false) };
        if w.history_lost || !w.model.starts_from_slots() {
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
        w.history_lost = !took;
        Ok(took)
    }
}
