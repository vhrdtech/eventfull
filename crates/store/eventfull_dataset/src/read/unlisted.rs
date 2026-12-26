//! Tables and grids whose cells a project holds and no path names: an import that a kill ended before it listed them, or a
//! creation taken back.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{RunReader, Store};

use crate::DatasetError;
use crate::write::is_first_track;

/// The runs with the cells of a table or a grid that no path names, nor an older version of one, in the order of their ids.
///
/// Ask once a project is open, and tell of them: [TableDraft](crate::TableDraft) hides what it does not list, but a killed
/// process can't. [Store::delete_run] hides one, and a compact then frees its bytes. Left out: hidden runs, those whose
/// writer is held here, an import before it is listed among them, and those whose cells were removed. A run whose tracks do not read is left out too.
pub fn unlisted_runs(store: &Store) -> Result<Vec<RunId>, DatasetError> {
    let project = store.project();
    let named = store.runs_of_paths();
    let state = project.state();
    let kept = state
        .runs
        .iter()
        .filter(|(id, run)| !named.contains(id) && !store.has_writer(**id) && run.is_closed() && !run.hidden && !run.removed);
    let mut unlisted = Vec::new();
    for (id, run) in kept {
        let Ok(reader) = store.read_run(*id) else { continue };
        if run.tracks.iter().any(|track| is_of_dataset(&reader, *track)) {
            unlisted.push(*id);
        }
    }
    Ok(unlisted)
}

/// Whether `track` of `run` is the first of a table or a grid: each has one.
fn is_of_dataset(run: &RunReader, track: TrackId) -> bool {
    run.chain_of(track).described().track_by_id(track).is_some_and(is_first_track)
}
