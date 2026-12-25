//! The chunks a read found damaged, as a lane reads around them (TL-232): from the directory and the verdicts, reading
//! nothing.

use std::ops::Range;

use super::EventReads;
use crate::error::StoreError;
use crate::read::{Damage, Ordinals};

/// A chunk a read found damaged: where it lies, its items and the ticks they start in, from its directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamagedChunk {
    /// The damage a read of it gives, its items' ordinals with it.
    pub damage: Damage,
    /// Its items' ordinals.
    pub items: Ordinals,
    /// The start of its first item.
    pub first_tick: i64,
    /// The start of its last item.
    pub last_tick: i64,
}

impl EventReads<'_> {
    /// The chunks holding items `ordinals` that a read found damaged, as a summary over them would say, in order, at
    /// most `max` of them: the first ones. Reads no chunk.
    ///
    /// A read of an item of one gives [StoreError::Damaged]; a read of the items before or after it does not, so a
    /// caller may read around it.
    ///
    /// # Errors
    ///
    /// A page of the directory did not read.
    pub fn found_damaged(&self, ordinals: Range<u64>, max: usize) -> Result<Vec<DamagedChunk>, StoreError> {
        let chunks = self.chunks_in(&ordinals)?;
        let mut out = Vec::new();
        let mut at = chunks.start;
        while out.len() < max {
            let Some(ci) = self.first_unreadable(at..chunks.end)? else { break };
            at = ci + 1;
            let Some(e) = self.chunk_entry(ci)? else { continue };
            out.push(DamagedChunk {
                damage: e.damage(),
                items: Ordinals { first: e.first_item, past: e.end_item() },
                first_tick: e.first_tick,
                last_tick: e.last_tick,
            });
        }
        Ok(out)
    }
}
