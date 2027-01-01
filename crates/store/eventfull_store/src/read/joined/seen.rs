//! What a reader kept by place saw last of a track, so it drops what moved since and no more ([LateSeen]).

use super::JoinedReads;
use crate::error::StoreError;

/// The late items a reader that keeps things by place saw last.
///
/// It tells the first place whose item may be another one now because late items came or went. What the run adds at its
/// open end is beside it: [JoinedReads::settled_end].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LateSeen {
    /// The version of the late items joined, and the run's first ordinal then: late items before it move with it
    late: Option<(u64, Option<u64>)>,
}

impl LateSeen {
    /// The tick of the run's clock from which on the items' places changed since the last call; None when none did.
    pub fn changed_tick(&mut self, reads: &JoinedReads<'_>) -> Option<i64> {
        let now = reads.joins().map(|l| (l.version(), reads.own().first_ordinal()));
        let was = core::mem::replace(&mut self.late, now);
        match (was, now) {
            (None, None) => None,
            (Some((was, first)), Some((_, now))) if first == now => reads.joins()?.changed_since(was),
            _ => Some(i64::MIN),
        }
    }

    /// The first place that changed since the last call; None when none did.
    ///
    /// # Errors
    ///
    /// The run's chunk around it does not read: the next call tells it again.
    pub fn changed_place(&mut self, reads: &JoinedReads<'_>) -> Result<Option<u64>, StoreError> {
        let was = *self;
        let found = self.changed_tick(reads).map(|t| reads.lower_bound(t)).transpose();
        if found.is_err() {
            *self = was;
        }
        found
    }
}
