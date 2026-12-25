//! How an edit of paths is made: checked and written with the project's writer held, and a move of a path or a folder.

use core::ops::Bound;

use eventfull_core::{
    Actor, CallOwned, EDIT_PATHS_MAX, EditPathsOwned, EntryRef, PATH_VALUE_BYTES_MAX, PathContentOwned, PathEditOwned, PathValueOwned,
    ProjectModel, PutPathOwned, RemovePathOwned,
};
use shrink_wrap::prelude::*;

use crate::project::ENTRY_BYTES_MAX;
use crate::{CallMadeError, Refused, Store, StoreError};

/// Paths one move takes: each is two edits of its entry.
const MOVE_PATHS_MAX: usize = EDIT_PATHS_MAX / 2;
/// Bytes of an entry beside its edits, at most: its head, its actor and its block's.
const ENTRY_EXTRA_BYTES: usize = 1024;
/// Bytes of one edit and of what undoes it beside their paths and values, at most: tags and lengths.
const EDIT_EXTRA_BYTES: usize = 32;

impl Store {
    /// Move the path `from`, and every path in a folder of that name, to `to` by one entry of the open's actor, all or none:
    /// `data/old/x` goes to `data/new/x`. Their versions stay with them ([Store::path_trail]), and one undo takes all back.
    ///
    /// A value at a path moved to is replaced, and stays as a version of that path.
    ///
    /// # Errors
    ///
    /// Nothing is changed then:
    ///
    /// - [PathFault::NotThere](eventfull_core::PathFault::NotThere): nothing is at `from` nor below it.
    /// - [PathFault::Twice](eventfull_core::PathFault::Twice): a path moved away from is moved to as well.
    /// - [Refusal::TooMany](eventfull_core::Refusal::TooMany): more than 2 048 paths, half of [EDIT_PATHS_MAX].
    /// - [Refused::TooMany]: the values take more than one entry holds ([Store::edit_paths]).
    pub fn move_paths(&self, from: &str, to: &str) -> Result<EntryRef, StoreError> {
        self.move_paths_as(self.inner.options.project.actor, from, to)
    }

    /// [Store::move_paths] by `actor`.
    pub fn move_paths_as(&self, actor: Actor, from: &str, to: &str) -> Result<EntryRef, StoreError> {
        self.edit_paths_made(actor, |m| moves(m, from.trim_end_matches('/'), to.trim_end_matches('/')))
    }

    /// One entry of `actor` with the edits `make` makes of the model as it is, with no other call between. Refused before
    /// anything is changed when the entry would be too large to write.
    pub(super) fn edit_paths_made(
        &self,
        actor: Actor,
        make: impl FnOnce(&ProjectModel) -> Result<Vec<PathEditOwned>, StoreError>,
    ) -> Result<EntryRef, StoreError> {
        let made = |m: &ProjectModel, _: EntryRef| {
            let edits = make(m)?;
            check_entry_fits(m, &edits)?;
            Ok(CallOwned::EditPaths(EditPathsOwned { edits }))
        };
        // a path's value names no clock, so the entry keeps none
        let at = self.inner.project.call_made_keeping(actor, None, made).map_err(|e| match e {
            CallMadeError::Maker(e) | CallMadeError::Store(e) => e,
        })?;
        self.inner.raise();
        Ok(at)
    }
}

/// Bytes of the typed value `value` holds; 0 for a blob.
fn typed_bytes(value: &PathValueOwned) -> usize {
    match &value.content {
        PathContentOwned::Typed(t) => t.value.len(),
        _ => 0,
    }
}

/// Refused when the entry of `edits`, with the values it replaces in `model`, is longer than [ENTRY_BYTES_MAX]. The model
/// takes a call before its entry is written, so one that can't be written would stop the open.
///
/// Edits the model refuses for a limit of their own are left to it: it names the edit at fault.
fn check_entry_fits(model: &ProjectModel, edits: &[PathEditOwned]) -> Result<(), StoreError> {
    if edits.len() > EDIT_PATHS_MAX {
        return Ok(());
    }
    let mut bytes = ENTRY_EXTRA_BYTES;
    for edit in edits {
        let Some(path) = edit.path() else { return Ok(()) };
        if edit.value().is_some_and(|v| typed_bytes(v) > PATH_VALUE_BYTES_MAX) {
            return Ok(());
        }
        let made = edit.to_ww_bytes_owned().map_err(StoreError::Encode)?.len();
        let replaced = match model.state.paths.get(path) {
            Some(old) => old.to_ww_bytes_owned().map_err(StoreError::Encode)?.len(),
            None => 0,
        };
        bytes = [made, path.len(), replaced, EDIT_EXTRA_BYTES].into_iter().fold(bytes, usize::saturating_add);
        if bytes > ENTRY_BYTES_MAX {
            return Err(StoreError::Refused(Refused::TooMany));
        }
    }
    Ok(())
}

/// The edits that move `from` and the paths below it in `model` to `to`: every value put, then every old path removed.
/// With nothing there the removal of `from`, which the model refuses. Of more than [MOVE_PATHS_MAX] paths one more, so the
/// model refuses their count.
fn moves(model: &ProjectModel, from: &str, to: &str) -> Result<Vec<PathEditOwned>, StoreError> {
    let folder = format!("{from}/");
    let own = model.state.paths.get_key_value(from);
    let after = model.state.paths.range::<str, _>((Bound::Excluded(folder.as_str()), Bound::Unbounded));
    let below = after.take_while(|(path, _)| path.starts_with(&folder));
    let (mut edits, mut removed) = (Vec::new(), Vec::new());
    let mut bytes = 0usize;
    for (path, value) in own.into_iter().chain(below).take(MOVE_PATHS_MAX + 1) {
        // each value is in the entry twice, put and put back: past half of it the copies are not made
        bytes = bytes.saturating_add(typed_bytes(value));
        if bytes > ENTRY_BYTES_MAX / 2 {
            return Err(StoreError::Refused(Refused::TooMany));
        }
        let rest = path.strip_prefix(from).unwrap_or_default();
        edits.push(PathEditOwned::Put(PutPathOwned {
            path: format!("{to}{rest}"),
            value: value.clone(),
            moved_from: Some(path.clone()),
        }));
        removed.push(PathEditOwned::Remove(RemovePathOwned { path: path.clone() }));
    }
    if edits.is_empty() {
        return Ok(vec![PathEditOwned::Remove(RemovePathOwned { path: from.to_owned() })]);
    }
    edits.append(&mut removed);
    Ok(edits)
}
