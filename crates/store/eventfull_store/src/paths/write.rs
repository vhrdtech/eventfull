//! How an edit of paths is made: checked and written with the project's writer held, and a move of a path or a folder.

use core::ops::Bound;

use eventfull_core::{
    Actor, CallOwned, EDIT_PATHS_MAX, EditPathsOwned, EntryRef, PathContentOwned, PathEditOwned, PathValueOwned, ProjectModel,
    PutPathOwned, RemovePathOwned,
};

use crate::project::ENTRY_BYTES_MAX;
use crate::{CallMadeError, Refused, Store, StoreError};

/// Paths one move takes: each is two edits of its entry.
const MOVE_PATHS_MAX: usize = EDIT_PATHS_MAX / 2;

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
    /// - [Refused::TooManyPaths]: more than 8 192 paths, half of [EDIT_PATHS_MAX].
    /// - [Refused::EntryTooLong]: the names and values take more than one entry holds ([Store::edit_paths]).
    pub fn move_paths(&self, from: &str, to: &str) -> Result<EntryRef, StoreError> {
        self.move_paths_as(self.inner.options.project.actor, from, to)
    }

    /// [Store::move_paths] by `actor`.
    pub fn move_paths_as(&self, actor: Actor, from: &str, to: &str) -> Result<EntryRef, StoreError> {
        self.edit_paths_made(actor, |m| moves(m, from.trim_end_matches('/'), to.trim_end_matches('/')))
    }

    /// One entry of `actor` with the edits `make` makes of the model as it is, with no other call between.
    pub(super) fn edit_paths_made(
        &self,
        actor: Actor,
        make: impl FnOnce(&ProjectModel) -> Result<Vec<PathEditOwned>, StoreError>,
    ) -> Result<EntryRef, StoreError> {
        let made = |m: &ProjectModel, _: EntryRef| Ok(CallOwned::EditPaths(EditPathsOwned { edits: make(m)? }));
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

/// The edits that move `from` and the paths below it in `model` to `to`: every value put, then every old path removed.
/// With nothing there the removal of `from`, which the model refuses. Nothing is copied of a move one entry can't hold.
fn moves(model: &ProjectModel, from: &str, to: &str) -> Result<Vec<PathEditOwned>, StoreError> {
    let folder = format!("{from}/");
    let own = model.state.paths.get_key_value(from);
    let after = model.state.paths.range::<str, _>((Bound::Excluded(folder.as_str()), Bound::Unbounded));
    let below = after.take_while(|(path, _)| path.starts_with(&folder));
    let all = own.into_iter().chain(below);
    // each value is in the entry twice, put and put back
    let (paths, bytes) = all.clone().fold((0usize, 0usize), |(paths, bytes), (_, value)| {
        (paths + 1, bytes.saturating_add(typed_bytes(value).saturating_mul(2)))
    });
    if paths > MOVE_PATHS_MAX {
        return Err(StoreError::Refused(Refused::TooManyPaths { paths, paths_max: MOVE_PATHS_MAX }));
    }
    if bytes > ENTRY_BYTES_MAX {
        return Err(StoreError::Refused(Refused::EntryTooLong { bytes, bytes_max: ENTRY_BYTES_MAX }));
    }
    let (mut edits, mut removed) = (Vec::with_capacity(paths.saturating_mul(2)), Vec::with_capacity(paths));
    for (path, value) in all {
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
