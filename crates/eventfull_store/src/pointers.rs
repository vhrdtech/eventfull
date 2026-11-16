//! Current pointers: per track identity, the layers of runs a reader of the track sees.
//!
//! Setting a pointer holds each run it names, checks that the run is whole and holds the tracks, and journals
//! the pointer, all before the holds are let go: this process's gc either finds the hold or the journal entry, and
//! no other process collects while this store is open.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{JournalKindOwned, Layer, RunId, RunRecordOwned, TrackId};

use crate::error::{RunRefused, StoreError};
use crate::holds::Hold;
use crate::journal::{LAYERS_MAX, POINTER_TRACKS_MAX};
use crate::layout::RunDir;
use crate::read::{ReadMode, RunReader};
use crate::store::{Inner, Store};

/// Whether a pointer may name an aborted run: one whose writer stopped on purpose, everything written good.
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
    /// The merge of layers with ranges on read is a later piece; the layers are kept as given.
    pub fn set_pointer(&self, tracks: &[TrackId], layers: &[Layer], aborted: Aborted) -> Result<(), StoreError> {
        if layers.len() > LAYERS_MAX {
            return Err(StoreError::Runs(RunRefused::TooMany));
        }
        let runs: BTreeSet<RunId> = layers.iter().map(|l| l.run).collect();
        let held = self.inner.check_readable(&runs, tracks, aborted)?;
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

impl Inner {
    /// The tracks of run `id`: of its files, and of its writer when this process writes it.
    pub(crate) fn tracks_of(&self, id: RunId) -> Result<BTreeSet<TrackId>, StoreError> {
        let _hold = self.holds.take(id)?;
        let mut tracks = self.read_checked(id, Aborted::Allow)?;
        tracks.extend(self.live_tracks(id).unwrap_or_default());
        Ok(tracks)
    }

    /// Hold each of `runs` and check that it reads and holds every one of `tracks`.
    pub(crate) fn check_readable(&self, runs: &BTreeSet<RunId>, tracks: &[TrackId], aborted: Aborted) -> Result<Vec<Hold>, StoreError> {
        let mut held = Vec::with_capacity(runs.len());
        for id in runs {
            held.push(self.holds.take(*id)?);
            let mut has = self.read_checked(*id, aborted)?;
            has.extend(self.live_tracks(*id).unwrap_or_default());
            if let Some(track) = tracks.iter().find(|t| !has.contains(t)) {
                return Err(StoreError::Runs(RunRefused::NoTrack { run: *id, track: *track }));
            }
        }
        Ok(held)
    }

    /// The tracks of run `id`'s files, refused when it is not whole (a chain failed or missing, no chain holding
    /// its run record) and, unless `aborted` allows it, when a chain was aborted. The caller holds it.
    fn read_checked(&self, id: RunId, aborted: Aborted) -> Result<BTreeSet<TrackId>, StoreError> {
        let r = RunReader::open_with(&RunDir::new(&self.roots.runs, id), ReadMode::Prefix, std::sync::Arc::clone(self.files()))?;
        if !r.failed.is_empty() || !r.missing.is_empty() || run_of(&r).is_none() {
            return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
        }
        let was_aborted = std::iter::once(&r.events)
            .chain(r.series.values())
            .any(|c| c.finish_state() == Some(ww_tape::FinishState::Aborted));
        if was_aborted && aborted == Aborted::Refuse {
            return Err(StoreError::Runs(RunRefused::Aborted { run: id }));
        }
        self.lock_inputs()
            .entry(id)
            .or_insert_with(|| run_of(&r).map(|run| run.inputs.iter().map(|i| i.run).collect()).unwrap_or_default());
        Ok(r.manifest.values().flatten().copied().collect())
    }
}
