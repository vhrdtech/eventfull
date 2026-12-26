//! The looks of a run's items ([RunLook](eventfull_look::RunLook)) among its typed items.

use std::collections::BTreeSet;

use eventfull_core::{RunId, TrackId};
use eventfull_look::{RunLookOwned, is_run_look};
use shrink_wrap::prelude::*;
use ww_tape::TypedItemOwned;

use crate::error::{Refused, StoreError};

/// Most looks of one run: a module has at most as many outputs. Each is in every piece of the run.
pub const RUN_LOOKS_MAX: usize = 64;

/// Most bytes that the looks of one run take, encoded.
///
/// 1 MiB is all that a module may say about itself, and 64 KiB are for what a run adds to each.
/// So a run holds the looks of every pipeline whose description an app takes.
pub const RUN_LOOKS_BYTES_MAX: usize = (1 << 20) + (64 << 10);

/// The looks a run holds, for its limits.
#[derive(Debug, Default)]
pub(super) struct Looks {
    /// The keys of the tracks that have one
    keys: BTreeSet<u64>,
    bytes: usize,
}

impl Looks {
    /// Counts the look of the tracks with `key`, `bytes` long; refused past the limits and for a key that has one.
    pub(super) fn count(&mut self, key: u64, bytes: usize) -> Result<(), StoreError> {
        if self.keys.contains(&key) {
            return Err(StoreError::Refused(Refused::HintedBefore { id: TrackId(key) }));
        }
        let all = self.bytes.saturating_add(bytes);
        if self.keys.len() >= RUN_LOOKS_MAX || all > RUN_LOOKS_BYTES_MAX {
            return Err(StoreError::Refused(Refused::TooMany));
        }
        self.keys.insert(key);
        self.bytes = all;
        Ok(())
    }
}

/// Whether `item` is the look of a run's items, on a wire line that this build reads.
pub(crate) fn is_look(item: &TypedItemOwned) -> bool {
    is_run_look(&item.ty.krate.crate_id, &item.ty.path, item.ty.wire)
}

/// The run whose look `item` is; None for another item and for one that does not read.
pub(super) fn run_of(item: &TypedItemOwned) -> Option<RunId> {
    let look = is_look(item).then(|| RunLookOwned::from_ww_bytes_owned(&item.value).ok()).flatten()?;
    Some(RunId { record: look.run_record, nonce: look.run_nonce })
}

/// The look `item` as one of run `run`, and the key of its tracks. Refused when it is another item or does not read.
pub(super) fn of_run(item: &TypedItemOwned, run: RunId) -> Result<(TypedItemOwned, u64), StoreError> {
    if !is_look(item) {
        return Err(StoreError::Refused(Refused::NotInProject { what: "a typed item that is no look of its items" }));
    }
    let look = RunLookOwned::from_ww_bytes_owned(&item.value).map_err(StoreError::Encode)?;
    let key = look.track_key;
    let look = RunLookOwned { run_record: run.record, run_nonce: run.nonce, ..look };
    let value = look.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    Ok((TypedItemOwned { ty: item.ty.clone(), value }, key))
}
