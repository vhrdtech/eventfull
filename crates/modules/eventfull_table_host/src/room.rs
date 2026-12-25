//! How much a module may give.

use eventfull_table_api::BlockOwned;
use exact_units::Bytes;

use crate::RunError;

/// The bytes of a result a run takes unless it is told otherwise. The contract alone would let a module fill the memory.
pub const RESULT_BYTES_MAX: Bytes<u64> = Bytes::new(1 << 30);

/// The bytes a module may still give.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Room {
    max: u64,
    left: u64,
}

impl Room {
    pub(crate) const fn new(max: Bytes<u64>) -> Self {
        Self { max: max.value, left: max.value }
    }

    /// Takes the bytes of `block` off.
    pub(crate) fn take(&mut self, block: &BlockOwned) -> Result<(), RunError> {
        let left = self.left.checked_sub(block.size());
        self.left = left.ok_or(RunError::TooMuch { max: self.max })?;
        Ok(())
    }
}
