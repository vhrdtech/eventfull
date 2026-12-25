//! Parts put together.

use eventfull_feed_api::{Limits, Part};
use exact_units::Bytes;

use crate::error::{Place, Wrong};

/// A definition or a block of which some parts came.
#[derive(Debug)]
pub(super) struct Assembly {
    len: usize,
    bytes: Vec<u8>,
}

impl Assembly {
    /// Takes the next `part`. The buffer at most doubles and never passes the length of the whole, so it holds less than
    /// twice what came.
    fn push(&mut self, part: &[u8]) {
        let have = self.bytes.len();
        let need = have.saturating_add(part.len());
        if need > self.bytes.capacity() {
            let room = self.bytes.capacity().saturating_mul(2).min(self.len).max(need);
            self.bytes.reserve_exact(room.saturating_sub(have));
        }
        self.bytes.extend_from_slice(part);
    }
}

/// The bytes held in assemblies, over all tracks: what came, never what a frame only announces.
#[derive(Debug, Default)]
pub(super) struct Unfinished {
    held: usize,
}

impl Unfinished {
    /// Adds the part `bytes`, which goes to `at` of the `len` of a `what`, to `slot`; the whole once it is complete.
    pub fn add(
        &mut self,
        (what, slot): (Part, &mut Option<Assembly>),
        (at, len): (Bytes<u32>, Bytes<u32>),
        bytes: Vec<u8>,
        limits: &Limits,
    ) -> Result<Option<Vec<u8>>, Wrong> {
        let (at, len) = (size(at), size(len));
        let have = slot.as_ref().map_or(0, |a| a.bytes.len());
        if at != have {
            return Err(Wrong::OutOfPlace { what: Place::Byte, expected: wide(have), got: wide(at) });
        }
        if slot.as_ref().is_some_and(|a| a.len != len) {
            return Err(Wrong::Mismatch("the length its first part said"));
        }
        if slot.is_none() && bytes.len() == len {
            return Ok(Some(bytes));
        }
        let held = self.held.saturating_add(bytes.len());
        if held > size(limits.unfinished) {
            return Err(Wrong::TooMuch { part: what, at_most: u64::from(limits.unfinished.get()) });
        }
        self.held = held;
        let assembly = slot.get_or_insert(Assembly { len, bytes: Vec::new() });
        assembly.push(&bytes);
        if assembly.bytes.len() < len {
            return Ok(None);
        }
        self.held -= assembly.bytes.len();
        Ok(slot.take().map(|a| a.bytes))
    }
}

pub(super) fn size(n: Bytes<u32>) -> usize {
    usize::try_from(n.get()).unwrap_or(usize::MAX)
}

pub(super) fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}
