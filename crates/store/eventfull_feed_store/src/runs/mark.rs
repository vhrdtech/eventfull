//! How an output says whose it is.
//!
//! The rows stand in the run's own description, as the origin of a track that no run defines. The description is written
//! as the run begins and comes back after a crash. The record of the run stays as the app wrote it, and with it the id.

use std::collections::BTreeSet;

use eventfull_core::{RunId, TRACK_ORIGIN_ROWS_MAX, TRACK_ORIGIN_VALUE_MAX, TrackId};
use eventfull_feed::RunsError;
use eventfull_store::describe::Described;
use eventfull_store::{Store, StoreError};

use super::runs;
use crate::numbers::source_row;

/// The track that the rows are of. No run defines it.
pub(super) const MARK: TrackId = TrackId(u64::from_be_bytes(*b"evfattch"));

/// The track that the rows of an import are of. No run defines it either.
pub(super) const IMPORT_MARK: TrackId = TrackId(u64::from_be_bytes(*b"evfimprt"));

/// The row with the name of the import.
const IMPORT_ROW: &str = "import";

/// The row with the name of the attachment.
const NAME_ROW: &str = "attachment";

/// Input runs named in one row: 48 digits each and a space between fit into [TRACK_ORIGIN_VALUE_MAX].
const ROW_RUNS_MAX: usize = 5;

/// The most input runs that an output of an attachment may have.
const INPUT_RUNS_MAX: usize = (TRACK_ORIGIN_ROWS_MAX - 1) * ROW_RUNS_MAX;

const _: () = assert!(ROW_RUNS_MAX * 49 <= TRACK_ORIGIN_VALUE_MAX + 1, "the runs of a row fit into it");

/// What an output of the attachment `name` over the runs `inputs` says. Equal for equal inputs.
pub(super) fn rows(name: &str, inputs: &BTreeSet<RunId>) -> Result<Vec<(String, String)>, RunsError> {
    if name.is_empty() || name.len() > TRACK_ORIGIN_VALUE_MAX {
        return Err(runs(format!("the name of an attachment has 1 to {TRACK_ORIGIN_VALUE_MAX} bytes")));
    }
    if inputs.len() > INPUT_RUNS_MAX {
        return Err(runs(format!("an attachment reads {INPUT_RUNS_MAX} runs at most, not {}", inputs.len())));
    }
    let ids: Vec<String> = inputs.iter().map(|run| source_row(*run).1).collect();
    let runs = ids.chunks(ROW_RUNS_MAX).enumerate().map(|(n, ids)| (format!("input_runs_{n}"), ids.join(" ")));
    Ok(std::iter::once((NAME_ROW.to_owned(), name.to_owned())).chain(runs).collect())
}

/// What a run of the import `name` says.
pub(super) fn import_rows(name: &str) -> Result<Vec<(String, String)>, RunsError> {
    if name.is_empty() || name.len() > TRACK_ORIGIN_VALUE_MAX {
        return Err(runs(format!("the name of an import has 1 to {TRACK_ORIGIN_VALUE_MAX} bytes")));
    }
    Ok(vec![(IMPORT_ROW.to_owned(), name.to_owned())])
}

/// The name of the import that a run is of.
pub(super) fn import_in(described: &Described) -> Option<&str> {
    let rows = described.track_origins.get(&IMPORT_MARK)?;
    rows.iter().find(|(row, _)| row == IMPORT_ROW).map(|(_, name)| name.as_str())
}

/// The runs of `store` that say `rows`, have no writer and were not closed by one, oldest first.
///
/// One that does not read says nothing, so it is not of this attachment.
pub(super) fn left_over(store: &Store, rows: &[(String, String)]) -> Result<Vec<RunId>, StoreError> {
    let project = store.project();
    // the description of a writer that just went is on its way to the pieces, where it is read from now on
    project.flush()?;
    let mut found: Vec<(u64, RunId)> = Vec::new();
    for (run, state) in project.state().runs {
        let unended = state.recovered || !state.is_closed();
        let is_own = project.data_in(run) == Some(project.id());
        if !unended || state.hidden || state.removed || !is_own || store.has_writer(run) {
            continue;
        }
        let says = store
            .described(run)
            .is_ok_and(|described| described.track_origins.get(&MARK).is_some_and(|said| said == rows));
        if says {
            found.push((state.began, run));
        }
    }
    found.sort_unstable();
    Ok(found.into_iter().map(|(_, run)| run).collect())
}
