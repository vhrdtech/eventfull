//! Current pointers: per track identity, the layers of runs a reader of the track sees.
//!
//! Setting a pointer holds each run it names, checks that the run is whole and holds the tracks, and journals
//! the pointer, all before the holds are let go: this process's gc either finds the hold or the journal entry, and
//! no other process collects while this store is open.

use std::collections::{BTreeMap, BTreeSet};

use crate::journal::{JournalKindOwned, Layer};
use eventfull_core::{ChainRef, RunId, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::ClockKey;

use crate::error::{RunRefused, StoreError};
use crate::holds::Hold;
use crate::journal::{LAYERS_MAX, POINTER_TRACKS_MAX};
use crate::layout::RunDir;
use crate::read::{ReadMode, RunReader};
use crate::store::{Inner, Store};

/// Whether a pointer may name an aborted run.
///
/// A run is aborted when its last close was an abort (its writer stopped on purpose, everything written good) or a
/// recovery (its writer stopped without closing, open chunks may be lost).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aborted {
    /// Refused with [RunRefused::Aborted].
    #[default]
    Refuse,
    Allow,
}

impl Store {
    /// Set the current pointer of each of `tracks` to `layers`, oldest first: a reader of the track sees the newest
    /// layer over its range, the older ones where it has nothing. Empty `layers` clear the pointers.
    ///
    /// Refused when a layer names a run that is deleted, not whole (a chain missing or failed, no run record), or
    /// doesn't hold one of the tracks, and one that was aborted unless `aborted` allows it; then no pointer changes.
    /// Refused too when one of the tracks counts another clock in one layer's run than in another's, names a clock
    /// its run doesn't define, or a layer's range or what its run covers counts another clock than the track: a
    /// timeline merges ticks of one clock ([timeline](crate::timeline)).
    pub fn set_pointer(&self, tracks: &[TrackId], layers: &[Layer], aborted: Aborted) -> Result<(), StoreError> {
        if layers.len() > LAYERS_MAX {
            return Err(StoreError::Runs(RunRefused::TooMany));
        }
        let runs: BTreeSet<RunId> = layers.iter().map(|l| l.run).collect();
        let held = self.inner.check_readable(&runs, tracks, aborted)?;
        self.inner.check_clocks(layers, tracks, &held)?;
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        if let Some(run) = runs.iter().find(|r| state.is_deleted(**r)) {
            return Err(StoreError::Runs(RunRefused::Deleted { run: *run }));
        }
        for part in tracks.chunks(POINTER_TRACKS_MAX) {
            let kind = JournalKindOwned::SetPointer { tracks: part.to_vec(), layers: layers.to_vec() };
            self.inner.journal_locked(&mut state, kind)?;
        }
        drop(state);
        drop(held);
        self.inner.raise();
        Ok(())
    }

    /// Make `run` the one layer of the current pointer of every track it holds now: what a rerun does. Returns
    /// those tracks. Refused for an aborted run.
    pub fn set_current(&self, run: RunId) -> Result<Vec<TrackId>, StoreError> {
        let tracks: Vec<TrackId> = self.inner.tracks_of(run)?.into_iter().collect();
        self.set_pointer(&tracks, &[Layer { run, range: None }], Aborted::Refuse)?;
        Ok(tracks)
    }

    /// The layers of `track`'s current pointer, oldest first, with every session's journal read now.
    pub fn pointer(&self, track: TrackId) -> Result<Vec<Layer>, StoreError> {
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        Ok(state.layers(track).to_vec())
    }

    /// Every track's current pointer, with every session's journal read now.
    pub fn pointers(&self) -> Result<BTreeMap<TrackId, Vec<Layer>>, StoreError> {
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        Ok(state.pointers())
    }

    /// The run record of run `id`, as its files hold it.
    pub fn run_record(&self, id: RunId) -> Result<RunRecordOwned, StoreError> {
        let r = self.read_run(id)?;
        run_of(&r).cloned().ok_or(StoreError::Runs(RunRefused::Unreadable { run: id }))
    }
}

/// The run record of a run: every chain carries it, the first that has it gives it.
pub(crate) fn run_of(r: &RunReader) -> Option<&RunRecordOwned> {
    std::iter::once(&r.events).chain(r.series.values()).find_map(|c| c.described().run.as_ref())
}

/// The run a run is a backfill run of, as the store noted it in its files ([StoreNote::Backfill]); never inferred
/// from the run record, whose shape a producer controls.
pub(crate) fn backfill_of(r: &RunReader) -> Option<RunId> {
    std::iter::once(&r.events).chain(r.series.values()).find_map(|c| {
        c.described().notes.iter().find_map(|n| match n {
            StoreNote::Backfill { of } => Some(*of),
            StoreNote::FloatSeries { .. }
            | StoreNote::Straightened { .. }
            | StoreNote::OriginMap { .. }
            | StoreNote::OriginBySource { .. }
            | StoreNote::Began { .. }
            | StoreNote::Unknown(_) => None,
        })
    })
}

/// What [Inner::read_checked] gives: the tracks that take a pointer, each track's clock, the origin tracks, the
/// tracks its files define (a track without data has no definition).
type Readable = (BTreeSet<TrackId>, BTreeMap<TrackId, ClockKey>, BTreeSet<TrackId>, BTreeSet<TrackId>);

/// The runs a pointer names, held, and the clock of each of their tracks.
#[derive(Default)]
pub(crate) struct Checked {
    holds: Vec<Hold>,
    clocks: BTreeMap<RunId, BTreeMap<TrackId, ClockKey>>,
    /// The tracks each run defines in its files or its writer has
    defined: BTreeMap<RunId, BTreeSet<TrackId>>,
}

impl Inner {
    /// The tracks of run `id`: of its files, and of its writer when this process writes it.
    pub(crate) fn tracks_of(&self, id: RunId) -> Result<BTreeSet<TrackId>, StoreError> {
        let _hold = self.holds.take(id)?;
        let (mut tracks, _, _, _) = self.read_checked(id, Aborted::Allow)?;
        tracks.extend(self.live_tracks(id).unwrap_or_default());
        Ok(tracks)
    }

    /// Hold each of `runs` and check that it reads and holds every one of `tracks`.
    pub(crate) fn check_readable(&self, runs: &BTreeSet<RunId>, tracks: &[TrackId], aborted: Aborted) -> Result<Checked, StoreError> {
        let mut held = Checked::default();
        for id in runs {
            held.holds.push(self.holds.take(*id)?);
            let (mut has, mut clocks, origins, mut defined) = self.read_checked(*id, aborted)?;
            if let Some(track) = tracks.iter().find(|t| origins.contains(t)) {
                return Err(StoreError::Runs(RunRefused::OriginTrack { run: *id, track: *track }));
            }
            if let Some(live) = self.live_snapshot(*id) {
                for t in live.tracks.values() {
                    has.insert(t.id);
                    defined.insert(t.id);
                    if let Some(c) = t.clock {
                        clocks.insert(t.id, c);
                    }
                }
            }
            if let Some(track) = tracks.iter().find(|t| !has.contains(t)) {
                return Err(StoreError::Runs(RunRefused::NoTrack { run: *id, track: *track }));
            }
            held.clocks.insert(*id, clocks);
            held.defined.insert(*id, defined);
        }
        Ok(held)
    }

    /// Refused unless each of `tracks` counts one clock in every layer's run, and every layer's range, or else what
    /// its run covers, counts that clock.
    fn check_clocks(&self, layers: &[Layer], tracks: &[TrackId], checked: &Checked) -> Result<(), StoreError> {
        for track in tracks {
            let mut clock: Option<ClockKey> = None;
            for l in layers {
                let of_run = checked.clocks.get(&l.run).and_then(|c| c.get(track)).copied();
                // a track the run's files never define has no data there: it gives nothing and counts no clock
                let defined = checked.defined.get(&l.run).is_some_and(|d| d.contains(track));
                if of_run.is_none() && defined {
                    return Err(StoreError::Runs(RunRefused::UnknownClock { run: l.run, track: *track }));
                }
                let range = l.range.map(|r| r.clock).or_else(|| self.record_of(l.run).and_then(|r| r.covers).map(|c| c.clock));
                for c in of_run.into_iter().chain(range) {
                    match clock {
                        Some(k) if k != c => {
                            return Err(StoreError::Runs(RunRefused::OtherClock { run: l.run, track: *track, clock: c }));
                        }
                        _ => clock = Some(c),
                    }
                }
            }
        }
        Ok(())
    }

    /// The tracks of run `id`'s files that take a pointer, the key of each track's clock and the origin tracks
    /// ([StoreNote::OriginMap], [StoreNote::OriginBySource]), which take none; refused when it is not whole (a chain failed or missing, no chain holding
    /// its run record) and, unless `aborted` allows it, when a chain's last close was an abort or a recovery. The
    /// caller holds it.
    fn read_checked(&self, id: RunId, aborted: Aborted) -> Result<Readable, StoreError> {
        let r = RunReader::open_in(&RunDir::new(&self.roots.runs, id), ReadMode::Prefix, (self.files(), &self.cache), &self.verdicts)?;
        if !r.failed.is_empty() || !r.missing.is_empty() || run_of(&r).is_none() {
            return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
        }
        let was_aborted = std::iter::once(&r.events)
            .chain(r.series.values())
            .any(|c| c.end() == ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Aborted } || c.last_close().recovered);
        if was_aborted && aborted == Aborted::Refuse {
            return Err(StoreError::Runs(RunRefused::Aborted { run: id }));
        }
        self.lock_inputs()
            .entry(id)
            .or_insert_with(|| run_of(&r).map(|run| run.inputs.iter().map(|i| i.run).collect()).unwrap_or_default());
        if let Some(run) = run_of(&r) {
            self.learn_record(id, run);
        }
        if let Some(parent) = backfill_of(&r) {
            self.lock_backfills().insert(id, parent);
        }
        let mut clocks = BTreeMap::new();
        let mut defined = BTreeSet::new();
        for c in std::iter::once(&r.events).chain(r.series.values()) {
            for def in c.described().tracks.values() {
                defined.insert(crate::describe::track_def_id(def));
                if let Some(clock) = c.described().clocks.get(&def.clock.get()) {
                    clocks.insert(crate::describe::track_def_id(def), clock.key());
                }
            }
        }
        // a series track in a chain of its own is named by its chain, with no track list
        let own = r.manifest.keys().filter_map(|c| match c {
            ChainRef::Series(id) => Some(*id),
            ChainRef::Events | ChainRef::Unknown(_) => None,
        });
        let origins: BTreeSet<TrackId> = std::iter::once(&r.events)
            .chain(r.series.values())
            .flat_map(|c| c.described().notes.iter())
            .filter_map(|n| match n {
                StoreNote::OriginMap { map, .. } | StoreNote::OriginBySource { map, .. } => Some(*map),
                StoreNote::FloatSeries { .. }
                | StoreNote::Backfill { .. }
                | StoreNote::Straightened { .. }
                | StoreNote::Began { .. }
                | StoreNote::Unknown(_) => None,
            })
            .collect();
        let tracks = r.manifest.values().flatten().copied().chain(own).filter(|t| !origins.contains(t)).collect();
        Ok((tracks, clocks, origins, defined))
    }
}
