//! The tracks of closed runs that have stream files of their own, defined in the project file too (CORE-248).
//!
//! What a run says of clocks takes the clock of each of its tracks. Without these definitions an opening reads every
//! stream file for the clock of its one track. A run's writer writes them as each track is added, so that their numbers
//! tell when that was ([ProjectRun::add_stream](super::run::ProjectRun::add_stream)); for closed runs
//! that an older build wrote, a gather does ([super::gather]). They have an owner of their own ([owner_of]): the run's
//! readers and writers pass them over, and the stream file stays where the track is read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use shrink_wrap::{DeserializeShrinkWrap, SerializeShrinkWrapOwned};
use ww_tape::{ClockDefOwned, ClockNum, Describe, DescribeOwned, OwnerId, TrackDef, TrackDefOwned, TrackNum};
use ww_tape_mux::TapeMux;

use super::{ModelRead, ProjectInner, ProjectOptions};
use crate::describe::{Described, TrackOwner};
use crate::error::StoreError;
use crate::files::FileSystem;
use crate::held_pieces::HeldPieces;
use crate::read::project_index::ProjectIndex;
use crate::read::{ChainReader, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, ProjectPieces};
use crate::stream_place::{StreamPlace, find_stream};

/// Tracks that only their stream files define, by run.
pub(super) type OnlyInStreams = BTreeMap<RunId, Vec<TrackId>>;

/// The definitions of a stream file, with the track it holds.
pub(super) struct Told {
    run: RunId,
    track: TrackId,
    said: Arc<Described>,
}

/// What an owner id ends with that names the tracks of a run's stream files: a run's own ends with zeros.
const BESIDE: [u8; 8] = *b"streams\0";

/// Who owns the definitions of run `run`'s stream tracks in the project file. It is not the run: to a reader or a writer
/// of the run, of an older build too, the project file defines the tracks it holds and no other.
pub(crate) fn owner_of(run: RunId) -> OwnerId {
    let mut owner = run.to_tape();
    let (_, end) = owner.0.split_at_mut(24);
    end.copy_from_slice(&BESIDE);
    owner
}

/// The owner of the run whose stream tracks `owner` owns ([owner_of]); None for any other owner.
pub(crate) fn run_of(owner: OwnerId) -> Option<OwnerId> {
    let mut run = owner;
    let (_, end) = run.0.split_at_mut(24);
    (*end == BESIDE).then(|| end.fill(0))?;
    RunId::from_tape(&run).map(|_| run)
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
/// left out: an opening goes on to look at it. Nothing where they are more than a piece has room for.
pub(super) fn told(path: &Path, tracks: &OnlyInStreams, options: &ProjectOptions) -> Vec<Told> {
    let count = tracks.values().map(Vec::len).sum();
    if count == 0 || !super::gather::has_room(options, count) {
        return Vec::new();
    }
    let dir = crate::layout::files_dir(path);
    let files = FileSystem::shared();
    let open = crate::sources::open_files_over(&files);
    let each = tracks.iter().flat_map(|(run, tracks)| tracks.iter().map(|t| (*run, *t)));
    let mut told: Vec<Told> = each
        .filter_map(|(run, track)| {
            let place = find_stream(&*files, &dir, run, track).ok()?;
            place.newest(&*files).stat.ok()?;
            let said = described(&place, &open, run.to_tape()).ok()?;
            said.track_by_id(track)?;
            Some(Told { run, track, said })
        })
        .collect();
    // a run's are numbered in the order a reader lists them in before ([take_stream_defs](crate::parts::take_stream_defs))
    told.sort_by_key(|t| (t.run, t.said.track_by_id(t.track).map(|def| def.number), t.track));
    told
}

/// The definitions of the chain at `place`, a run's of `owner`.
pub(crate) fn described(place: &StreamPlace, open: &Arc<OpenFiles>, owner: OwnerId) -> Result<Arc<Described>, StoreError> {
    Ok(stream(place, open, owner)?.described_shared())
}

/// The chain at `place`, a run's of `owner`, opened to read.
pub(super) fn stream(place: &StreamPlace, open: &Arc<OpenFiles>, owner: OwnerId) -> Result<ChainReader<ProjectPieces>, StoreError> {
    // of one owner: read as it is, no index of it filed for other readers
    ChainReader::open_indexed(place.pieces(open, HeldPieces::default())?, ReadMode::Prefix, TrackOwner::Of(owner), &[None])
}

impl ProjectInner {
    /// Define each track of `told` in the project file, with its clock and the types it names. The runs whose tracks are
    /// all defined then.
    pub(super) fn define_stream_tracks(mux: &TapeMux<RunTapes>, told: &[Told]) -> Result<BTreeSet<RunId>, StoreError> {
        for t in told {
            let Some(def) = t.said.track_by_id(t.track) else { continue };
            let Some(clock) = t.said.clocks.get(&def.clock.get()) else {
                continue;
            };
            for (hash, bytes) in &t.said.bundles {
                crate::write::check_bundle(hash, bytes)?;
                let bundle = DescribeOwned::Bundle { hash: hash.clone(), bytes: bytes.to_vec() };
                let bundle = bundle.to_ww_bytes_owned().map_err(StoreError::Encode)?;
                mux.define_all(&[Describe::from_ww_bytes(&bundle).map_err(StoreError::Encode)?])
                    .map_err(StoreError::Mux)?;
            }
            let clock = crate::describe::clock_to_tape(def.clock.get(), clock);
            Self::define_stream_track(mux, t.run, def, &clock)?;
        }
        Ok(told.iter().map(|t| t.run).collect())
    }

    /// Define track `def`, of a stream file of run `run`, on its clock `clock`, as [owner_of] the run's stream tracks, and
    /// put it into the file: one call each, so that a piece full of definitions is cut between two. The file states owned clocks before ([Self::state_owned_clocks]).
    pub(super) fn define_stream_track(
        mux: &TapeMux<RunTapes>,
        run: RunId,
        def: &TrackDefOwned,
        clock: &ClockDefOwned,
    ) -> Result<(), StoreError> {
        let owner = owner_of(run);
        let clock = mux.define_clock(super::run::clock_spec(clock, owner.0)).map_err(StoreError::Mux)?;
        let number = define_owned(mux, def, clock, owner)?;
        mux.put_definitions(&[number]).map_err(StoreError::Mux)
    }
}

/// Define track `def` on clock `clock` of the project file as `owner`'s, not put into the file yet; its number there.
pub(super) fn define_owned(mux: &TapeMux<RunTapes>, def: &TrackDefOwned, clock: ClockNum, owner: OwnerId) -> Result<TrackNum, StoreError> {
    let bytes = def.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let mut spec = TrackDef::from_ww_bytes(&bytes).map_err(StoreError::Encode)?.spec();
    spec.clock = clock;
    spec.owner = owner.0;
    mux.define_track(spec).map_err(StoreError::Mux)
}
