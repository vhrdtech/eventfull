//! The path a table or a grid is put at, and the run that has its cells.

use eventfull_core::{
    Actor, EntryRef, PATH_VALUE_BYTES_MAX, PathContentOwned, PathEditOwned, PathRoot, PathValueOwned, ProjectModel, PutPathOwned, RunId,
    RunRecordOwned,
};
use eventfull_store::{CallMadeError, CloseAs, Refused, RunOptions, Store, StoreError, StoreWriter};
use eventfull_time::ClockKey;
use exact_units::Bytes;
use ww_tape::TypedItemOwned;

use super::WriteError;
use crate::DatasetError;
use crate::stored::{DatasetOwned, NOTE_BYTES_MAX, bundle};

/// The key of the clock of rows. It is no time, and only the run's own tracks name it.
pub(super) const ROWS_CLOCK: ClockKey = ClockKey(0x726f_7773);

/// How often a run is begun under another nonce when one of an equal record is there already.
const NONCE_TRIES_MAX: usize = 16;

/// Why a run whose writer went says it was aborted.
const WRITER_GONE: &str = "its writer went before it was whole";

/// Where a dataset is put, and by whom.
pub(super) struct Place {
    path: String,
    replace: bool,
    by: Actor,
}

impl Place {
    /// The place `path` for a dataset with `note`. Refused: a path that is none or not under `data/`, a note too long,
    /// a path another writer writes now, one with something at it unless it is to `replace` that.
    pub(super) fn new(store: &Store, (path, replace): (String, bool), note: &str, by: Actor) -> Result<Self, DatasetError> {
        match PathRoot::of(&path) {
            Ok(PathRoot::Data) => {}
            Ok(_) => return Err(WriteError::Path { path, fault: None }.into()),
            Err(fault) => return Err(WriteError::Path { path, fault: Some(fault) }.into()),
        }
        check_note(note)?;
        let there = store.path_value(&path);
        if there.as_ref().and_then(run_of).is_some_and(|run| store.is_run_open(run)) {
            return Err(WriteError::Writing { path }.into());
        }
        if !replace && there.is_some() {
            return Err(WriteError::Taken { path }.into());
        }
        Ok(Self { path, replace, by })
    }

    /// The path.
    pub(super) fn path(&self) -> &str {
        &self.path
    }

    /// Begin the run of `record` for the cells, off the timeline: a row has no place in time.
    pub(super) fn begin(&self, store: &Store, record: &RunRecordOwned) -> Result<OpenRun, DatasetError> {
        let mut options = RunOptions {
            // rows come in order
            window: 0,
            live_log: None,
            kept_back: true,
            actor: self.by,
            ..store.run_options()
        };
        options.bundles.push((bundle::SOURCE_API_HASH.to_vec(), bundle::SOURCE_BUNDLE.to_vec()));
        for _ in 1..NONCE_TRIES_MAX {
            match store.begin_run(record, options.clone()) {
                Err(StoreError::Refused(Refused::Exists)) => options.nonce = options.nonce.wrapping_add(1),
                begun => return Ok(OpenRun::new(begun?)),
            }
        }
        Ok(OpenRun::new(store.begin_run(record, options)?))
    }

    /// Put `value` at the path, through the writer of `run`. Refused where another writer writes there by now, and where
    /// something is there that it does not replace.
    pub(super) fn put(&self, run: &OpenRun, value: PathValueOwned) -> Result<EntryRef, DatasetError> {
        edit(run, self.by, |model| Ok(vec![self.edit_for(model, value)?]))
    }

    /// The edit that puts `value` at the path of the project as `model` has it.
    fn edit_for(&self, model: &ProjectModel, value: PathValueOwned) -> Result<PathEditOwned, DatasetError> {
        let there = model.state.paths.get(&self.path);
        let is_open = |id| model.state.runs.get(&id).is_some_and(|r| !r.is_closed());
        if there.and_then(run_of).is_some_and(is_open) {
            return Err(WriteError::Writing { path: self.path.clone() }.into());
        }
        if !self.replace && there.is_some() {
            return Err(WriteError::Taken { path: self.path.clone() }.into());
        }
        Ok(PathEditOwned::Put(PutPathOwned { path: self.path.clone(), value, moved_from: None }))
    }

    /// Say that the table of `run` has `rows` and is whole, at the path it is at by now: it may have been moved, and its note
    /// and its conditions changed, which stay as they are now.
    pub(super) fn put_whole(&self, run: &OpenRun, rows: u64) -> Result<EntryRef, DatasetError> {
        let id = run.writer.id();
        edit(run, self.by, |model| {
            let table_at = |path: &str| {
                let value = model.state.paths.get(path)?;
                (run_of(value) == Some(id)).then(|| (path.to_owned(), value.clone()))
            };
            let at = table_at(&self.path).or_else(|| model.paths_of_run(id).find_map(table_at));
            let (path, mut value) = at.ok_or_else(|| WriteError::Gone { path: self.path.clone() })?;
            if let PathContentOwned::Typed(item) = &mut value.content
                && let DatasetOwned::Table(mut table) = DatasetOwned::from_item(item)?
            {
                table.rows = Some(rows);
                *item = item_of(&DatasetOwned::Table(table))?;
            }
            Ok(vec![PathEditOwned::Put(PutPathOwned { path, value, moved_from: None })])
        })
    }
}

/// Change paths as `make` says from the project as it is, with no other call between, through the writer of `run`.
fn edit(
    run: &OpenRun,
    by: Actor,
    make: impl FnOnce(&ProjectModel) -> Result<Vec<PathEditOwned>, DatasetError>,
) -> Result<EntryRef, DatasetError> {
    run.writer.edit_paths_made_as(by, make).map_err(|e| match e {
        CallMadeError::Maker(e) => e,
        CallMadeError::Store(e) => e.into(),
    })
}

/// Put each value at its place, all in one entry or none. Refused as [Place::put] is, and two of one path.
pub(super) fn put_all(all: &[(&Place, &OpenRun, &PathValueOwned)]) -> Result<Option<EntryRef>, DatasetError> {
    let Some((first, run, _)) = all.first() else { return Ok(None) };
    let put = edit(run, first.by, |model| {
        let mut paths = std::collections::BTreeSet::new();
        let edits = all.iter().map(|(place, _, value)| {
            if !paths.insert(&place.path) {
                return Err(WriteError::Taken { path: place.path.clone() }.into());
            }
            place.edit_for(model, (*value).clone())
        });
        edits.collect()
    });
    put.map(Some)
}

/// The run with the cells of the dataset that `value` describes; none for a value of another type, or one that does not
/// read.
fn run_of(value: &PathValueOwned) -> Option<RunId> {
    match &value.content {
        PathContentOwned::Typed(item) => DatasetOwned::from_item(item).ok()?.run(),
        _ => None,
    }
}

/// `dataset` as the value of a path that keeps `runs`.
pub(super) fn value_of(dataset: &DatasetOwned, runs: Vec<RunId>) -> Result<PathValueOwned, DatasetError> {
    Ok(PathValueOwned {
        content: PathContentOwned::Typed(item_of(dataset)?),
        runs,
        blobs: Vec::new(),
    })
}

/// `dataset` as an item no longer than a path keeps.
fn item_of(dataset: &DatasetOwned) -> Result<TypedItemOwned, DatasetError> {
    let item = dataset.to_item()?;
    check_bytes("description of its columns", item.value.len(), PATH_VALUE_BYTES_MAX)?;
    Ok(item)
}

/// Refuses a note longer than a project keeps.
pub(super) fn check_note(note: &str) -> Result<(), WriteError> {
    check_bytes("note", note.len(), NOTE_BYTES_MAX)
}

fn check_bytes(what: &'static str, has: usize, max: usize) -> Result<(), WriteError> {
    if has > max {
        let (has, max) = (Bytes::new(has as u64), Bytes::new(max as u64));
        return Err(WriteError::TooLong { what, has, max });
    }
    Ok(())
}

/// A run being written. Dropped before [Self::close], it is closed as aborted: what was written stays, and a reader in this
/// process learns at once that nothing more comes.
pub(super) struct OpenRun {
    pub(super) writer: StoreWriter,
    closed: bool,
    /// Nothing names it yet: dropped so, it is hidden
    unlisted: bool,
}

impl OpenRun {
    fn new(writer: StoreWriter) -> Self {
        Self { writer, closed: false, unlisted: false }
    }

    /// Nothing names the run until it is listed at `path`: dropped before, it is hidden, and a compact frees its bytes. A
    /// memory project keeps its cells until then.
    pub(super) fn hold_for(&mut self, path: &str) -> Result<(), StoreError> {
        self.unlisted = true;
        self.writer.hold_for(Some(path))
    }

    /// A path names the run by now.
    pub(super) fn set_listed(&mut self) {
        self.unlisted = false;
        self.let_go();
    }

    fn let_go(&self) {
        // what it answers is of the memory that other runs hold, which their next write tells
        drop(self.writer.hold_for(None));
    }

    /// Close the run as whole; every handle of a track is dropped before.
    pub(super) fn close(&mut self) -> Result<(), StoreError> {
        self.writer.close(CloseAs::Closed)?;
        self.closed = true;
        Ok(())
    }
}

impl Drop for OpenRun {
    fn drop(&mut self) {
        // no caller is left to tell of an error: a run that does not close here is closed by the next open of the project,
        // and one that is not hidden is only bytes that no path names
        if !self.closed {
            drop(self.writer.close(CloseAs::Aborted { why: WRITER_GONE }));
        }
        if self.unlisted {
            self.let_go();
            drop(self.writer.hide());
        }
    }
}
