//! What a store's unsaved run asks of the memory project that holds it (CORE-188): its bound changed while it runs,
//! what the bound dropped, and its pieces moved into a file when it is saved.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};

use super::ProjectInner;
use super::memory::{DroppedOf, MEMORY_BYTES_MIN, MemoryHeld};
use super::shared_bound::SharedBound;
use crate::error::{Refused, StoreError};

impl ProjectInner {
    /// The bytes the memory project's pieces may hold; None for a project with a file.
    pub(crate) fn ring_bytes_max(&self) -> Option<u64> {
        self.ring().map(|r| r.bytes_max())
    }

    /// Bound the memory project's pieces by `bytes_max` from now on, the oldest dropped at once past it and their
    /// drops written. Refused below [MEMORY_BYTES_MIN] and for a project with a file.
    pub(crate) fn set_ring_bytes_max(&self, bytes_max: u64) -> Result<(), StoreError> {
        if bytes_max < MEMORY_BYTES_MIN {
            return Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max }));
        }
        let Some(mut ring) = self.ring() else {
            return Err(StoreError::Refused(Refused::Layout { what: "a memory bound" }));
        };
        ring.set_bytes_max(bytes_max)?;
        drop(ring);
        self.write_evicted()
    }

    /// What the memory project's pieces hold now and dropped since it began; None for a project with a file.
    pub(crate) fn ring_held(&self) -> Option<Result<MemoryHeld, StoreError>> {
        self.ring().map(|r| r.held())
    }

    /// What the memory project's bound dropped of each track of run `run`, counted exactly.
    pub(crate) fn ring_dropped_of(&self, run: RunId) -> BTreeMap<TrackId, DroppedOf> {
        self.ring().map(|r| r.dropped_of(run)).unwrap_or_default()
    }

    /// The pieces that went of each track of run `run` in a memory chain of its own, whatever bound or rule let them go: a reader
    /// of the run reads it again when they change.
    pub(crate) fn drops_of(&self, run: RunId, out: &mut Vec<(TrackId, u64)>) {
        self.memory_tracks().drops_of(run, out);
        if let Some(ring) = self.ring() {
            out.extend(ring.own().of_run(run).map(|(track, c)| (track, c.dropped())));
        }
    }

    /// All the pieces that [Self::drops_of] counts.
    pub(crate) fn pieces_dropped(&self, run: RunId) -> u64 {
        let own = self.ring().map_or(0, |r| r.own().changes_of(run));
        self.memory_tracks().dropped_of(run) + own
    }

    /// The bound the memory project shares with others now, if any.
    pub(crate) fn shared_bound(&self) -> Option<Arc<SharedBound>> {
        self.shared_bound.reading("no panic holds the shared bound").clone()
    }

    /// Bound the memory project's pieces no more with the other projects it shared a bound with: it may join
    /// another bound from then on.
    pub(crate) fn leave_bound(&self) {
        let left = self.shared_bound.writing("no panic holds the shared bound").take();
        if let Some(bound) = left {
            bound.leave(self);
        }
    }

    /// Keep every piece of the memory project from now on, out of any bound it shares, and move its pieces into the
    /// new file `to`, writing its next pieces there ([ProjectInner::spill]).
    pub(crate) fn save_to(&self, to: &Path) -> Result<(), StoreError> {
        let Some(mut ring) = self.ring() else {
            return Err(StoreError::Refused(Refused::Layout { what: "a save of a run kept in memory" }));
        };
        ring.keep_all();
        drop(ring);
        self.leave_bound();
        self.move_pieces(to, super::spill::rename)
    }
}
