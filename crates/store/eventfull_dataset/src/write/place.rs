//! The path a table or a grid is put at, and the run that has its cells.

use eventfull_core::{
    Actor, EntryRef, PATH_VALUE_BYTES_MAX, PathContentOwned, PathEditOwned, PathRoot, PathValueOwned, ProjectModel, PutPathOwned, RunId,
    RunRecordOwned,
};
use eventfull_store::{CallMadeError, CloseAs, Refused, RunOptions, Store, StoreError, StoreWriter};
use eventfull_time::ClockKey;
use exact_units::Bytes;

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
    by: Actor,
}

impl Place {
    /// The place `path` for a dataset with `note`. Refused: a path that is none or not under `data/`, a note that is too
    /// long, a path another writer writes now.
    pub(super) fn new(store: &Store, path: String, note: &str, by: Actor) -> Result<Self, DatasetError> {
        match PathRoot::of(&path) {
            Ok(PathRoot::Data) => {}
            Ok(_) => return Err(WriteError::Path { path, fault: None }.into()),
            Err(fault) => return Err(WriteError::Path { path, fault: Some(fault) }.into()),
        }
        check_bytes("note", note.len(), NOTE_BYTES_MAX)?;
        if store.path_value(&path).as_ref().and_then(run_of).is_some_and(|run| store.is_run_open(run)) {
            return Err(WriteError::Writing { path }.into());
        }
        Ok(Self { path, by })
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
                begun => return Ok(OpenRun { writer: begun?, closed: false }),
            }
        }
        Ok(OpenRun { writer: store.begin_run(record, options)?, closed: false })
    }

    /// Put `value` at the path, through the writer of `run`. Refused where another writer writes there by now: asked and put
    /// with no other call between.
    pub(super) fn put(&self, run: &OpenRun, value: PathValueOwned) -> Result<EntryRef, DatasetError> {
        self.edit(run, value, |model| {
            let there = model.state.paths.get(&self.path).and_then(run_of);
            let is_open = |id| model.state.runs.get(&id).is_some_and(|r| !r.is_closed());
            if there.is_some_and(is_open) {
                return Err(WriteError::Writing { path: self.path.clone() });
            }
            Ok(self.path.clone())
        })
    }

    /// Put `value` over the description of `run`, at the path it is at by now: the table may have been moved.
    pub(super) fn put_again(&self, run: &OpenRun, value: PathValueOwned) -> Result<EntryRef, DatasetError> {
        let id = run.writer.id();
        self.edit(run, value, |model| {
            let is_it = |path: &&str| model.state.paths.get(*path).and_then(run_of) == Some(id);
            let at = Some(self.path.as_str()).filter(is_it).or_else(|| model.paths_of_run(id).find(is_it));
            at.map(str::to_owned).ok_or_else(|| WriteError::Gone { path: self.path.clone() })
        })
    }

    fn edit(
        &self,
        run: &OpenRun,
        value: PathValueOwned,
        path: impl FnOnce(&ProjectModel) -> Result<String, WriteError>,
    ) -> Result<EntryRef, DatasetError> {
        let made = run.writer.edit_paths_made_as(self.by, |model| {
            let put = PutPathOwned { path: path(model)?, value, moved_from: None };
            Ok(vec![PathEditOwned::Put(put)])
        });
        made.map_err(|e| match e {
            CallMadeError::Maker(e) => DatasetError::Write(e),
            CallMadeError::Store(e) => e.into(),
        })
    }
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
    let item = dataset.to_item()?;
    check_bytes("description of its columns", item.value.len(), PATH_VALUE_BYTES_MAX)?;
    Ok(PathValueOwned { content: PathContentOwned::Typed(item), runs, blobs: Vec::new() })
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
}

impl OpenRun {
    /// Close the run as whole; every handle of a track is dropped before.
    pub(super) fn close(&mut self) -> Result<(), StoreError> {
        self.writer.close(CloseAs::Closed)?;
        self.closed = true;
        Ok(())
    }
}

impl Drop for OpenRun {
    fn drop(&mut self) {
        if !self.closed {
            // no caller is left to tell: a run that does not close here is closed by the next open of the project
            drop(self.writer.close(CloseAs::Aborted { why: WRITER_GONE }));
        }
    }
}
