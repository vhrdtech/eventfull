//! Where the tracks of runs closed by an older build end, stated by a gather (CORE-251).
//!
//! A run's close states its ends itself ([crate::run_ends]). A run closed before that has none, so each opening reads
//! the heads of its series' chunks. A gather that runs anyway states them: read once from the chunks, put as one more
//! describe item of the run, which the gather then carries with every other definition.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::RunId;
use shrink_wrap::DeserializeShrinkWrap as _;
use ww_tape::{Describe, OwnerId, TrackKindOwned};
use ww_tape_mux::TapeMux as Mux;

use super::ProjectInner;
use crate::describe::{DescribeState, TrackOwner, is_grid, track_def_id};
use crate::error::StoreError;
use crate::read::project_index::{self, ProjectIndex};
use crate::read::{ChainReader, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, PieceFiles, PieceSources as _, ProjectPieces};

/// Most runs whose ends the gather at a close states: the rest wait for the next one, so a close never waits long.
/// A run of a file of 1 GiB and 1,000 runs took 60 ms, as its reader lists the file's index: a second at most there.
/// [ProjectFile::gather](super::ProjectFile::gather) and [ProjectFile::gather_at](super::ProjectFile::gather_at) state all.
pub(super) const CLOSE_ENDS_RUNS_MAX: usize = 16;

/// The runs among `closed` that have a series in the project file's chain and no stated end, by the definitions
/// `records` in force.
pub(super) fn lacking<'a>(records: impl Iterator<Item = &'a Vec<u8>>, closed: &BTreeSet<RunId>) -> BTreeSet<RunId> {
    let (mut with_series, mut stated) = (BTreeSet::new(), BTreeSet::new());
    for record in records {
        let series = crate::describe::tracks_defined(record).into_iter().filter(|d| d.series);
        with_series.extend(series.filter_map(|d| RunId::from_tape(&OwnerId(d.owner))));
        stated.extend(crate::describe::ends_stated(record));
    }
    with_series.retain(|run| closed.contains(run) && !stated.contains(run));
    with_series
}

impl ProjectInner {
    /// Whether a run of `runs` has an end to state in the project file at `path`.
    pub(super) fn has_ends_to_state(&self, path: &Path, runs: &[RunId]) -> Result<bool, StoreError> {
        let open = crate::sources::open_files_over(&self.files);
        for run in runs {
            if ends_of(path, *run, &open)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// State where the series of each run of `runs` end in the project file at `path`, which holds all written: one
    /// describe item a run, put through `mux`. A run whose tracks give no entry gets none. How many were put.
    pub(super) fn state_ends(&self, mux: &Mux<RunTapes>, path: &Path, runs: impl Iterator<Item = RunId>) -> Result<usize, StoreError> {
        let open = crate::sources::open_files_over(&self.files);
        let mut put = 0;
        for run in runs {
            let Some(record) = ends_of(path, run, &open)? else { continue };
            if let Describe::Item(item) = Describe::from_ww_bytes(&record).map_err(StoreError::Encode)? {
                let mut held = self.held_items();
                let hash = held.put(mux, &item, run.to_tape())?;
                // of a run that is written no more: held while the mux has room
                held.run_ended(std::iter::once(hash));
                put += 1;
            }
        }
        Ok(put)
    }
}

/// The describe item that states where the series of `run` end in the project file at `path`, as a definition; None
/// for a run with damage and for one whose tracks give no entry.
fn ends_of(path: &Path, run: RunId, open: &Arc<OpenFiles>) -> Result<Option<Vec<u8>>, StoreError> {
    let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open))?;
    // the file's index, read once for all its runs
    let index = match files.pinned_id(true) {
        Some(id) => Some(project_index::kept(&id, || ProjectIndex::read_file(&files.open(0)?))?),
        None => None,
    };
    let owner = TrackOwner::Of(run.to_tape());
    let chain = ChainReader::open_indexed(ProjectPieces::File(files), ReadMode::Prefix, owner, &[index])?;
    if !chain.damage().is_empty() {
        return Ok(None);
    }
    let mut ends = Vec::new();
    for def in super::resume::producer_tracks(chain.described()) {
        if !matches!(def.kind, TrackKindOwned::Series(_)) || is_grid(&def) || def.repeat.state().is_some() {
            continue;
        }
        let id = track_def_id(&def);
        let Ok((timeline, damage)) = chain.series_timeline(id) else {
            continue;
        };
        let listed = chain.chunks(id).ok().and_then(|c| Some((c.first()?.first_item, c.last()?.end_item())));
        let end = crate::run_ends::series_end(id, &timeline).filter(|e| damage.is_empty() && listed == Some((e.first_item, e.end_item)));
        ends.extend(end);
    }
    let ends = crate::run_ends::within_bytes(ends);
    if ends.is_empty() {
        return Ok(None);
    }
    let described = chain.described();
    let Some(record) = described.run.clone() else { return Ok(None) };
    DescribeState::ends_item(run, record, described.owns_clocks(), ends).map(Some)
}
