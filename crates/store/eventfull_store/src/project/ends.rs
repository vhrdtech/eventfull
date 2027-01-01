//! Where the tracks of runs closed by an older build end, stated by a gather (CORE-251).
//!
//! A run's close states its ends itself ([crate::run_ends]). A run closed before that has none, so each opening reads
//! the heads of its series' chunks. A gather that runs anyway states them: read once from the chunks, put as one more
//! describe item of the run, which the gather then carries with every other definition. So are the ends of its tracks in
//! stream files, with the lengths of these: an opening then leaves the files unopened (CORE-254).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ChainRef, FileEnd, RunId, TrackEndOwned, TrackId};
use shrink_wrap::DeserializeShrinkWrap as _;
use ww_tape::piece::ChainEnd;
use ww_tape::{Describe, OwnerId, TrackDefOwned, TrackKindOwned};
use ww_tape_mux::TapeMux as Mux;

use super::ProjectInner;
use super::stream_tracks::OnlyInStreams;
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

/// Most stream files the gather at a close opens to state their ends, a few blocks each: runs past it wait for the next one.
/// A run of more is taken alone.
const CLOSE_ENDS_STREAMS_MAX: usize = 64;

/// The runs among `closed` that have a track no end is stated of, by the definitions `records` in force: a series in the
/// project file's chain and no end at all, or tracks in stream files, whose number is given. Those of `undefined` count for
/// nothing: an opening reads their files whatever is stated.
pub(super) fn lacking<'a>(
    records: impl Iterator<Item = &'a Vec<u8>>,
    closed: &BTreeSet<RunId>,
    undefined: Option<&OnlyInStreams>,
) -> BTreeMap<RunId, usize> {
    let mut with_series = BTreeSet::new();
    let mut streams: BTreeMap<RunId, BTreeSet<TrackId>> = BTreeMap::new();
    let mut stated: BTreeMap<RunId, BTreeSet<TrackId>> = BTreeMap::new();
    for record in records {
        let series = crate::describe::tracks_defined(record).into_iter().filter(|d| d.series);
        with_series.extend(series.filter_map(|d| RunId::from_tape(&OwnerId(d.owner))));
        let Some(run) = crate::describe::run_describe(record) else {
            continue;
        };
        streams.entry(run.id).or_default().extend(run.manifest.iter().filter_map(|e| stream_of(e.chain)));
        if !run.ends.is_empty() {
            stated.entry(run.id).or_default().extend(run.ends.iter().filter_map(|e| stream_of(e.chain)));
        }
    }
    let of = |run: &RunId| {
        let ends = stated.get(run);
        let undefined = undefined.and_then(|runs| runs.get(run));
        let unsaid = |t: &&TrackId| ends.is_none_or(|ends| !ends.contains(t)) && undefined.is_none_or(|tracks| !tracks.contains(t));
        let streams = streams.get(run).map_or(0, |tracks| tracks.iter().filter(unsaid).count());
        (streams > 0 || (ends.is_none() && with_series.contains(run))).then_some((*run, streams))
    };
    closed.iter().filter_map(of).collect()
}

/// The runs of `lacking` a gather looks at: all where it was `asked` for, else as many as a close has time for.
pub(super) fn looked_at(lacking: &BTreeMap<RunId, usize>, asked: bool) -> Vec<RunId> {
    if asked {
        return lacking.keys().copied().collect();
    }
    let mut opened = 0usize;
    let fits = |(_, streams): &(&RunId, &usize)| {
        let is_first = opened == 0;
        opened = opened.saturating_add(**streams);
        is_first || opened <= CLOSE_ENDS_STREAMS_MAX
    };
    lacking.iter().take(CLOSE_ENDS_RUNS_MAX).take_while(fits).map(|(run, _)| *run).collect()
}

/// The track whose stream file `chain` is.
fn stream_of(chain: ChainRef) -> Option<TrackId> {
    match chain {
        ChainRef::Stream(track) => Some(track),
        ChainRef::Shared | ChainRef::Unknown(_) => None,
    }
}

impl ProjectInner {
    /// Whether a run of `runs` has an end to state in the project file at `path`.
    pub(super) fn has_ends_to_state(&self, path: &Path, runs: &[RunId]) -> Result<bool, StoreError> {
        let open = self.open_files();
        for run in runs {
            if ends_of(path, *run, &open)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// State where the tracks of each run of `runs` end in the project file at `path`, which holds all written: one
    /// describe item a run, put through `mux`. A run whose tracks give no entry gets none. How many were put.
    pub(super) fn state_ends(&self, mux: &Mux<RunTapes>, path: &Path, runs: impl Iterator<Item = RunId>) -> Result<usize, StoreError> {
        let open = self.open_files();
        // all are read before the first is put: a put makes the file another one, whose index is then read again
        let mut records = Vec::new();
        for run in runs {
            records.extend(ends_of(path, run, &open)?.map(|record| (run, record)));
        }
        let mut put = 0;
        for (run, record) in records {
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

/// The describe item that states where the tracks of `run` end that it states no end of, series in the project file at `path`
/// and tracks in stream files, as a definition; None for a run with damage and for one whose tracks give no entry.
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
    let described = chain.described();
    let mut ends = Vec::new();
    if described.stated_ends().next().is_none() {
        for def in super::resume::producer_tracks(described) {
            ends.extend(series_end_of(&chain, &def));
        }
    }
    let streams = described.manifest.keys().filter_map(|c| stream_of(*c));
    for track in streams.filter(|t| described.stated_end(*t, ChainRef::Stream(*t)).is_none()) {
        ends.extend(stream_end_of(path, (run, track), open));
    }
    let ends = crate::run_ends::within_bytes(ends);
    if ends.is_empty() {
        return Ok(None);
    }
    let Some(record) = described.run.clone() else { return Ok(None) };
    DescribeState::ends_item(run, record, described.owns_clocks(), ends).map(Some)
}

/// Where series `def` of `chain` ends; None for a track that is no series, and for one that gives no entry.
fn series_end_of(chain: &ChainReader<ProjectPieces>, def: &TrackDefOwned) -> Option<TrackEndOwned> {
    if !matches!(def.kind, TrackKindOwned::Series(_)) || is_grid(def) || def.repeat.state().is_some() {
        return None;
    }
    let id = track_def_id(def);
    let (timeline, damage) = chain.series_timeline(id).ok()?;
    let listed = chain.chunks(id).ok().and_then(|c| Some((c.first()?.first_item, c.last()?.end_item())));
    crate::run_ends::series_end(id, &timeline).filter(|e| damage.is_empty() && listed == Some((e.first_item, e.end_item)))
}

/// Where `track` of `run` ends in its stream file beside the project file at `path`; None for a file that is gone, not
/// closed or damaged, and for a track that gives no entry: an opening goes on to look at it.
fn stream_end_of(path: &Path, (run, track): (RunId, TrackId), open: &Arc<OpenFiles>) -> Option<TrackEndOwned> {
    let place = crate::stream_place::find_stream(&**open.through(), &crate::layout::files_dir(path), run, track).ok()?;
    let len = place.newest(&**open.through()).stat.ok()?.len;
    let chain = super::stream_tracks::stream(&place, open, run.to_tape()).ok()?;
    if !chain.damage().is_empty() || !matches!(chain.end(), ChainEnd::Closed { .. }) {
        return None;
    }
    let mut numbers = chain.pieces().numbers().to_vec();
    if place.is_folder() {
        numbers.drain(..numbers.len().saturating_sub(1));
    }
    let pieces = numbers.into_iter().map(|i| chain.piece_info(i).map(|p| FileEnd { bytes: p.end }));
    let files: Vec<FileEnd> = pieces.collect::<Option<_>>()?;
    if files.last()?.bytes != len {
        return None;
    }
    let def = chain.described().track_by_id(track)?;
    let end = match def.kind {
        TrackKindOwned::Events(_) => {
            let first_item = chain.chunks(track).ok()?.first()?.first_item;
            let end = chain.sealed_end(track).ok()?;
            TrackEndOwned {
                track,
                chain: ChainRef::Shared,
                first_item,
                end_item: end.items,
                last_tick: end.last_tick,
                latest_end: end.latest_end,
                stretches: Vec::new(),
                files: Vec::new(),
            }
        }
        TrackKindOwned::Series(_) => series_end_of(&chain, def)?,
        // an opening looks at a bank's last chunk
        TrackKindOwned::Levels(_) | TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => return None,
    };
    Some(TrackEndOwned { chain: ChainRef::Stream(track), files, ..end })
}
