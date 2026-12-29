//! Paths changed through the writer of a run (CORE-236): what a producer puts at a path when its run is closed, without the
//! [Store] at hand.

use eventfull_core::{Actor, ActorId, CallOwned, EditPathsOwned, EntryRef, PathEditOwned, ProjectModel, RunId, RunOnly};

use crate::{CallMadeError, RunOptions, Store, StoreError, StoreWriter};

/// Who takes back what a producer left: no person, so no undo of one steps on it.
pub(crate) const STORE_ACTOR: Actor = Actor { id: ActorId(u64::from_be_bytes(*b"evfstore")), session: 0 };

impl StoreWriter {
    /// Change paths of the run's project by one entry of `actor`, as [Store::edit_paths_as] does, also once the run is
    /// closed. `make` tells the changes from the project as it is, with no other call between: a table moved while it was
    /// written is found at its new path.
    pub fn edit_paths_made_as<E>(
        &self,
        actor: Actor,
        make: impl FnOnce(&ProjectModel) -> Result<Vec<PathEditOwned>, E>,
    ) -> Result<EntryRef, CallMadeError<E>> {
        let names = self.inner.clock_names();
        let saved = |model: &ProjectModel, _next: EntryRef| -> Result<CallOwned, CallMadeError<E>> {
            let edits = make(model).map_err(CallMadeError::Maker)?;
            let mut call = CallOwned::EditPaths(EditPathsOwned { edits });
            names.save_call(&mut call, model).map_err(CallMadeError::Store)?;
            Ok(call)
        };
        let at = self.inner.project.call_made_keeping(actor, Some(&names), saved).map_err(|e| match e {
            CallMadeError::Maker(e) => e,
            CallMadeError::Store(e) => CallMadeError::Store(e),
        })?;
        self.inner.raise();
        Ok(at)
    }

    /// Hold the run for `path`, which does not name it yet: a memory project keeps its pieces as if the path did, and refuses
    /// data past its bound ([RunRefused::KeptByPath](crate::RunRefused::KeptByPath)). With no path it is let go again.
    /// Nothing in a project file, which drops no piece by itself.
    pub fn hold_for(&self, path: Option<&str>) -> Result<(), StoreError> {
        self.inner.project.inner().ring().map_or(Ok(()), |mut ring| ring.hold_for(self.id(), path))
    }

    /// Hide the run, as [Store::delete_run] does, by an entry of the store's own actor: a producer that stops takes back
    /// what nobody was shown, and nobody's undo brings it back. Refused before it is closed, and once a path or a put names
    /// it.
    pub fn hide(&self) -> Result<EntryRef, StoreError> {
        let at = self.inner.project.call_as(STORE_ACTOR, CallOwned::DeleteRun(RunOnly { run: self.id() }))?;
        self.inner.raise();
        Ok(at)
    }

    /// Wait until the disk holds everything written to the project so far ([ProjectFile::sync](crate::ProjectFile::sync)).
    /// Items and samples in open chunks are not written yet: seal their tracks first.
    pub fn sync_project(&self) -> Result<(), StoreError> {
        self.inner.project.sync()
    }
}

impl Store {
    /// Options for a run the application writes for itself, such as a table: [RunOptions::live], or
    /// [RunOptions::deterministic] in a project opened so. Then the nonce is the number of runs the project has had, so
    /// equal records give runs of their own.
    pub fn run_options(&self) -> RunOptions {
        if self.inner.project.is_deterministic() {
            RunOptions {
                nonce: self.inner.project.runs_len() as u64,
                ..RunOptions::deterministic()
            }
        } else {
            RunOptions::live()
        }
    }

    /// Whether a writer of run `id` is held in this process, also once the run is closed: it may still be listed or hidden.
    pub fn has_writer(&self, id: RunId) -> bool {
        self.inner.project.inner().has_writer(id)
    }

    /// Whether run `id` is being written: begun and not closed. A run whose writer was killed is closed by the next open.
    pub fn is_run_open(&self, id: RunId) -> bool {
        self.inner.run_state(id).is_some_and(|run| !run.is_closed())
    }
}
