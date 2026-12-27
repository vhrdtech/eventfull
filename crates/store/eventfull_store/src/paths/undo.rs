//! An older version put back, and what an entry changed: for a person told that an undo is refused.
//!
//! An undo itself is [Store::undo] or [Store::undo_entry], as for every entry. Where a later entry in force changed one of the
//! paths it is refused and names that entry ([Refusal::ChangedSince]); [Store::paths_changed_by] of both tells the paths.

use eventfull_core::{Actor, CallOwned, EntryRef, Missing, PathEditOwned, PutPathOwned, Refusal, RemovePathOwned};

use crate::{Store, StoreError};

impl Store {
    /// Put back what entry `version` left at `path`, one of [Store::path_versions]: a new entry of the open's actor, so
    /// the versions since stay and one undo takes it back. A version that is a removal removes the path.
    ///
    /// # Errors
    ///
    /// [Missing::Entry] when `version` made no version of `path` in force. A version naming a run deleted since is refused as
    /// any edit naming it.
    pub fn restore_path(&self, path: &str, version: EntryRef) -> Result<EntryRef, StoreError> {
        self.restore_path_as(self.inner.options.project.actor, path, version)
    }

    /// [Store::restore_path] by `actor`.
    pub fn restore_path_as(&self, actor: Actor, path: &str, version: EntryRef) -> Result<EntryRef, StoreError> {
        self.edit_paths_made(actor, |m| {
            let missing = || StoreError::Project(Refusal::Missing(Missing::Entry(version)));
            let v = m.path_versions(path).find(|v| v.by.at == version).ok_or_else(missing)?;
            let path = path.to_owned();
            Ok(vec![match v.value {
                Some(value) => PathEditOwned::Put(PutPathOwned { path, value: value.clone(), moved_from: None }),
                None => PathEditOwned::Remove(RemovePathOwned { path }),
            }])
        })
    }

    /// The paths entry `at` changed, in the order of its edits; those of the edit it takes back or brings back for an undo, a
    /// redo or a revert. Empty for an entry that changes no path, and for one before the pieces held, whose call is not known.
    pub fn paths_changed_by(&self, at: EntryRef) -> Vec<String> {
        let project = self.inner.project.inner();
        let mut call = project.ask_entry(at, |m| m.call_of(at).cloned());
        // an entry names one applied before it, so this ends
        while let Some(of) = call.as_ref().and_then(CallOwned::of) {
            call = project.ask_entry(of, |m| m.call_of(of).cloned());
        }
        let edits = call.as_ref().map_or(&[][..], CallOwned::path_edits);
        edits.iter().filter_map(PathEditOwned::path).map(str::to_owned).collect()
    }
}
