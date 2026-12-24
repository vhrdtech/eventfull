//! What one question may read, and how it is stopped.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::QueryError;

/// The most items decoded for one answer.
pub const ITEMS_READ_MAX: u64 = 2_000_000;
/// The most values read for one answer.
pub const VALUES_READ_MAX: u64 = 50_000_000;

/// How much one question may read, and a flag that stops it.
///
/// An answer that stopped at a limit says where, so that the question can go on from there.
#[derive(Debug, Clone)]
pub struct Budget {
    /// The most items decoded, [ITEMS_READ_MAX] at most.
    pub items_max: u64,
    /// The most values of samples read, [VALUES_READ_MAX] at most.
    pub values_max: u64,
    /// Stops the question where it is set, between two pieces of data.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            items_max: ITEMS_READ_MAX,
            values_max: VALUES_READ_MAX,
            cancel: None,
        }
    }
}

impl Budget {
    pub(crate) fn items(&self) -> u64 {
        self.items_max.clamp(1, ITEMS_READ_MAX)
    }

    /// Samples of `width` values that may be read.
    pub(crate) fn samples(&self, width: usize) -> u64 {
        (self.values_max.min(VALUES_READ_MAX) / (width as u64).max(1)).max(1)
    }

    /// Refuses to go on once the question is stopped.
    pub(crate) fn go_on(&self) -> Result<(), QueryError> {
        match &self.cancel {
            Some(stop) if stop.load(Ordering::Relaxed) => Err(QueryError::Cancelled),
            _ => Ok(()),
        }
    }
}
