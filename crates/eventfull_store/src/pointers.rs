//! Current pointers: per track identity, the layers of results a reader of the track sees.
//!
//! Setting a pointer holds each result it names, checks that the result is whole and holds the tracks, and journals
//! the pointer, all before the holds are let go: this process's gc either finds the hold or the journal entry, and
//! no other process collects while this store is open.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{JournalKindOwned, Layer, ResultId, RunRecordOwned, TrackId};

use crate::error::{ResultRefused, StoreError};
use crate::holds::Hold;
use crate::journal::{LAYERS_MAX, POINTER_TRACKS_MAX};
use crate::layout::ResultDir;
use crate::read::{ReadMode, ResultReader};
use crate::store::{Inner, Store};

/// Whether a pointer may name an aborted result: one whose writer stopped on purpose, everything written good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Aborted {
    /// Refused with [ResultRefused::Aborted].
    #[default]
    Refuse,
    Allow,
}

impl Store {
    /// Set the current pointer of each of `tracks` to `layers`, oldest first: a reader of the track sees the newest
    /// layer over its range, the older ones where it has nothing. Empty `layers` clear the pointers.
    ///
    /// Refused when a layer names a result that is deleted, not whole (a chain missing or failed, no run record), or
    /// doesn't hold one of the tracks, and one that was aborted unless `aborted` allows it; then no pointer changes.
    /// The merge of layers with ranges on read is a later piece; the layers are kept as given.
    pub fn set_pointer(&self, tracks: &[TrackId], layers: &[Layer], aborted: Aborted) -> Result<(), StoreError> {
        if layers.len() > LAYERS_MAX {
            return Err(StoreError::Results(ResultRefused::TooMany));
        }
        let results: BTreeSet<ResultId> = layers.iter().map(|l| l.result).collect();
        let held = self.inner.check_readable(&results, tracks, aborted)?;
        let mut state = self.inner.lock_state();
        self.inner.refresh_journal(&mut state)?;
        if let Some(result) = results.iter().find(|r| state.is_deleted(**r)) {
            return Err(StoreError::Results(ResultRefused::Deleted { result: *result }));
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

    /// Make `result` the one layer of the current pointer of every track it holds now: what a rerun does. Returns
    /// those tracks. Refused for an aborted result.
    pub fn set_current(&self, result: ResultId) -> Result<Vec<TrackId>, StoreError> {
        let tracks: Vec<TrackId> = self.inner.tracks_of(result)?.into_iter().collect();
        self.set_pointer(&tracks, &[Layer { result, range: None }], Aborted::Refuse)?;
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

    /// The run record of result `id`, as its files hold it.
    pub fn run_record(&self, id: ResultId) -> Result<RunRecordOwned, StoreError> {
        let r = self.read_result(id)?;
        run_of(&r).cloned().ok_or(StoreError::Results(ResultRefused::Unreadable { result: id }))
    }
}

/// The run record of a result: every chain carries it, the first that has it gives it.
pub(crate) fn run_of(r: &ResultReader) -> Option<&RunRecordOwned> {
    std::iter::once(&r.events).chain(r.series.values()).find_map(|c| c.described().run.as_ref())
}

impl Inner {
    /// The tracks of result `id`: of its files, and of its writer when this process writes it.
    pub(crate) fn tracks_of(&self, id: ResultId) -> Result<BTreeSet<TrackId>, StoreError> {
        let _hold = self.holds.take(id)?;
        let mut tracks = self.read_checked(id, Aborted::Allow)?;
        tracks.extend(self.live_tracks(id).unwrap_or_default());
        Ok(tracks)
    }

    /// Hold each of `results` and check that it reads and holds every one of `tracks`.
    pub(crate) fn check_readable(
        &self,
        results: &BTreeSet<ResultId>,
        tracks: &[TrackId],
        aborted: Aborted,
    ) -> Result<Vec<Hold>, StoreError> {
        let mut held = Vec::with_capacity(results.len());
        for id in results {
            held.push(self.holds.take(*id)?);
            let mut has = self.read_checked(*id, aborted)?;
            has.extend(self.live_tracks(*id).unwrap_or_default());
            if let Some(track) = tracks.iter().find(|t| !has.contains(t)) {
                return Err(StoreError::Results(ResultRefused::NoTrack { result: *id, track: *track }));
            }
        }
        Ok(held)
    }

    /// The tracks of result `id`'s files, refused when it is not whole (a chain failed or missing, no chain holding
    /// its run record) and, unless `aborted` allows it, when a chain was aborted. The caller holds it.
    fn read_checked(&self, id: ResultId, aborted: Aborted) -> Result<BTreeSet<TrackId>, StoreError> {
        let r = ResultReader::open_with(&ResultDir::new(&self.roots.results, id), ReadMode::Prefix, std::sync::Arc::clone(self.files()))?;
        if !r.failed.is_empty() || !r.missing.is_empty() || run_of(&r).is_none() {
            return Err(StoreError::Results(ResultRefused::Unreadable { result: id }));
        }
        let was_aborted = std::iter::once(&r.events)
            .chain(r.series.values())
            .any(|c| c.finish_state() == Some(ww_tape::FinishState::Aborted));
        if was_aborted && aborted == Aborted::Refuse {
            return Err(StoreError::Results(ResultRefused::Aborted { result: id }));
        }
        self.lock_inputs()
            .entry(id)
            .or_insert_with(|| run_of(&r).map(|run| run.inputs.iter().map(|i| i.result).collect()).unwrap_or_default());
        Ok(r.manifest.values().flatten().copied().collect())
    }
}
