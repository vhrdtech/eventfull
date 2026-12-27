//! The tracks of closed runs that have stream files of their own, defined in the project file too (CORE-248).
//!
//! What a run says of clocks takes the clock of each of its tracks. Without these definitions an opening reads every
//! stream file for the clock of its one track. The close of a run writes them ([Shared::end_whole]); for closed runs
//! that an older build wrote, a gather does ([super::gather]). The stream file stays where the track is read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{ChainRef, RunId, TrackId};
use shrink_wrap::{DeserializeShrinkWrap, SerializeShrinkWrapOwned};
use ww_tape::{Describe, DescribeOwned, OwnerId, TrackDef, TrackDefOwned};
use ww_tape_mux::TapeMux;

use super::{ModelRead, ProjectInner};
use crate::describe::{Described, TrackOwner};
use crate::error::StoreError;
use crate::files::FileSystem;
use crate::read::project_index::ProjectIndex;
use crate::read::{ChainReader, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, PieceFiles, ProjectPieces};

/// Tracks that only their stream files define, by run.
pub(super) type OnlyInStreams = BTreeMap<RunId, Vec<TrackId>>;

/// The definitions of a stream file, with the track it holds.
pub(super) struct Told {
    run: RunId,
    track: TrackId,
    said: Arc<Described>,
}

/// Whether the manifest of `d` says that track `track` has a stream file of its own: that is where it is read and
/// written, its definition in the project file or not.
pub(crate) fn has_stream(d: &Described, track: TrackId) -> bool {
    let in_shared = d.manifest.get(&ChainRef::Shared).is_some_and(|ids| ids.contains(&track));
    !in_shared && d.manifest.contains_key(&ChainRef::Stream(track))
}

/// The tracks of the closed runs of `read`, the project file whose index is `index`, that only their stream files
/// define.
pub(super) fn only_in_streams(index: &ProjectIndex, read: &ModelRead) -> OnlyInStreams {
    let closed = |(run, r): &(&RunId, &eventfull_core::RunState)| {
        r.is_closed() && crate::clock_graph::can_tell_clocks(r) && !read.model.is_foreign(**run)
    };
    let runs = read.model.state.runs.iter().filter(closed);
    runs.filter_map(|(run, _)| Some((*run, index.clocks_of(run.to_tape())?.1)))
        .filter(|(_, tracks)| !tracks.is_empty())
        .collect()
}

/// What the stream files of `tracks`, of the project file at `path`, say of them. One that is gone or does not read is
/// left out: an opening goes on to look at it.
pub(super) fn told(path: &Path, tracks: &OnlyInStreams) -> Vec<Told> {
    if tracks.is_empty() {
        return Vec::new();
    }
    let dir = crate::layout::files_dir(path);
    let files = FileSystem::shared();
    let open = crate::sources::open_files_over(&files);
    let each = tracks.iter().flat_map(|(run, tracks)| tracks.iter().map(|t| (*run, *t)));
    each.filter_map(|(run, track)| {
        let file = crate::layout::stream_file(&dir, run, track);
        files.is_file(&file).then_some(())?;
        let said = described(file, &open, run.to_tape()).ok()?;
        said.track_by_id(track)?;
        Some(Told { run, track, said })
    })
    .collect()
}

/// The definitions of the stream file at `file`, a run's of `owner`.
pub(crate) fn described(file: std::path::PathBuf, open: &Arc<OpenFiles>, owner: OwnerId) -> Result<Arc<Described>, StoreError> {
    let pieces = PieceFiles::new(vec![file], Arc::clone(open));
    // of one owner: read as it is, no index of it filed for other readers
    let stream = ChainReader::open_indexed(ProjectPieces::File(pieces), ReadMode::Prefix, TrackOwner::Of(owner), &[None])?;
    Ok(stream.described_shared())
}

impl ProjectInner {
    /// Define each track of `told` in the project file, with its clock and the types it names, as its run's. The runs
    /// whose tracks are all defined then.
    pub(super) fn define_stream_tracks(&self, mux: &TapeMux<RunTapes>, told: &[Told]) -> Result<BTreeSet<RunId>, StoreError> {
        let mut numbers = Vec::with_capacity(told.len());
        for t in told {
            let owner = t.run.to_tape().0;
            let Some(def) = t.said.track_by_id(t.track) else { continue };
            let Some(clock) = t.said.clocks.get(&def.clock.get()) else { continue };
            for (hash, bytes) in &t.said.bundles {
                crate::write::check_bundle(hash, bytes)?;
                let bundle = DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.to_vec() };
                let bundle = bundle.to_ww_bytes_owned().map_err(StoreError::Encode)?;
                mux.define_all(&[Describe::from_ww_bytes(&bundle).map_err(StoreError::Encode)?])
                    .map_err(StoreError::Mux)?;
            }
            let clock = crate::describe::clock_to_tape(def.clock.get(), clock);
            let clock = mux.define_clock(super::run::clock_spec(&clock, owner)).map_err(StoreError::Mux)?;
            numbers.push(define_owned(mux, def, clock, owner)?);
        }
        mux.put_definitions(&numbers).map_err(StoreError::Mux)?;
        Ok(told.iter().map(|t| t.run).collect())
    }
}

/// Define track `def` on clock `clock` of the project file as `owner`'s, not put into the file yet; its number there.
pub(super) fn define_owned(
    mux: &TapeMux<RunTapes>,
    def: &TrackDefOwned,
    clock: ww_tape::ClockNum,
    owner: [u8; 32],
) -> Result<ww_tape::TrackNum, StoreError> {
    let bytes = def.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let mut spec = TrackDef::from_ww_bytes(&bytes).map_err(StoreError::Encode)?.spec();
    spec.clock = clock;
    spec.owner = owner;
    mux.define_track(spec).map_err(StoreError::Mux)
}
