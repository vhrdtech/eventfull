//! What a track's writer leaves to a thread beside it (CORE-277), for a project in files: saying how far its items may be in memory,
//! and letting go of what its rules let go of. Both put entries and wait until the disk has them, under the model's lock.
//!
//! - **Numbers** are said ahead, and again once half of them are used ([crate::pieces_writer]): the writer waits where they are used up.
//!   They go before any look at what is to go.
//! - **Drops**: after a chunk the writer asks for a look where a batch is due. What it writes until that look is done is held beside
//!   the window: past [BEHIND_BYTES_MAX], or the window where that is less, it waits.
//!
//! An error is the writer's next call's, or its close's. With [deterministic](super::ProjectOptions::deterministic) options the writer
//! waits for each, as the same calls are to make the same bytes.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_time::Tick;

use super::ProjectInner;
use super::own_chains::{OwnKey, OwnTold};
use crate::beside::{Load, Turn, Worker};
use crate::error::StoreError;
use crate::held_pieces::HeldPieces;
use crate::syncs::{SyncLane, WaitsFor};

/// The most bytes written since what is past the window waits to go; the window of the rule where that is less.
const BEHIND_BYTES_MAX: u64 = 512 << 20;

/// Does this work for the tracks of a project, a lane for each.
pub(crate) type Keeper = Worker<OwnKey, StoreError>;

/// A look at what is to go, as the keeper counts it.
const LOOK: Load = Load { bytes: 0, pieces: 1 };

impl ProjectInner {
    /// Sync the files that the writer of the chain in folder `dir` makes beside it from now on, those of `held`.
    pub(crate) fn sync_beside(&self, dir: &std::path::Path, held: &HeldPieces, told: &OwnTold) {
        let lane = SyncLane::new(Arc::clone(&self.syncer), dir, Arc::clone(told.waits()), self.options.deterministic);
        held.sync_through(lane);
    }

    /// Have an entry say how far the items of the track `key` may be in memory ([Self::hold_in_memory]), for `told` to hear of.
    pub(crate) fn say_beside(
        self: &Arc<Self>,
        key: OwnKey,
        told: &Arc<OwnTold>,
        held: Option<(u64, Tick, Tick)>,
    ) -> Result<(), StoreError> {
        let (project, told) = (Arc::downgrade(self), Arc::clone(told));
        self.keeper.give(&key, (Turn::Soon, Load::default()), move || {
            let Some(project) = project.upgrade() else { return Ok(()) };
            let is_said = project.hold_in_memory(key, held)?;
            told.set_said_before(held.filter(|_| is_said).map_or(0, |(before, ..)| before));
            Ok(())
        })?;
        if self.options.deterministic {
            self.keeper.wait(&key)
        } else {
            Ok(())
        }
    }

    /// Have what the rules of the track `key` let go of go, where a batch is due.
    pub(super) fn drop_beside(self: &Arc<Self>, key: OwnKey) -> Result<(), StoreError> {
        if !self.own_chains().in_files() {
            return self.drop_due(key);
        }
        self.keeper.heard(&key)?;
        let now = self.options.wall_now();
        let (is_due, told, (written, window)) = {
            let mut own = self.own_chains();
            let is_due = own.needs_drop(key, now);
            let told = own.get(key).map(|c| Arc::clone(c.told()));
            (is_due, told, own.written(key))
        };
        let Some(told) = told else { return Ok(()) };
        if is_due && told.ask_drop() {
            if self.keeper.load(&key).pieces == 0 {
                told.set_drop_asked_at(written);
            }
            let (project, told) = (Arc::downgrade(self), Arc::clone(&told));
            self.keeper.give(&key, (Turn::InOrder, LOOK), move || {
                told.begin_drop();
                project.upgrade().map_or(Ok(()), |project| project.drop_due(key))
            })?;
        }
        if self.options.deterministic {
            return self.keeper.wait(&key);
        }
        if self.behind(key, &told, written) > window.map_or(BEHIND_BYTES_MAX, |w| w.min(BEHIND_BYTES_MAX)) {
            return told.waits().of(WaitsFor::Drops, |begins| self.keeper.wait_told(&key, begins));
        }
        Ok(())
    }

    /// Bytes of the track `key` written since the oldest look at what is to go that is not done, `written` in all.
    pub(super) fn behind(&self, key: OwnKey, told: &OwnTold, written: u64) -> u64 {
        if self.keeper.load(&key).pieces == 0 {
            return 0;
        }
        written.saturating_sub(told.drop_asked_at())
    }

    /// [Self::drop_beside] of each track of run `run`: what waited for its batch long enough goes.
    pub(crate) fn drop_due_of(self: &Arc<Self>, run: RunId) -> Result<(), StoreError> {
        let tracks: Vec<TrackId> = self.own_chains().of_run(run).map(|(t, _)| t).collect();
        tracks.into_iter().try_for_each(|t| self.drop_beside((run, t.0)))
    }
}
