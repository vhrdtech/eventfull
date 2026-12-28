//! [SealedChunk]: one sealed chunk of an events track read whole, its items' bytes lent for as long as a reader wants them.
//!
//! It is what a reader takes that hands an item's bytes on without a copy, to a decoder for instance, where the chunk lies in
//! memory and there is no file to map.

use std::sync::Arc;

use eventfull_core::TrackId;

use crate::error::StoreError;
use crate::live::{ChunkCache, ChunkLoc};
use crate::read::check::{Copy, Fetched, Keep};
use crate::read::chunk::ParsedChunk;

/// A sealed chunk of an events track, checked, its bytes held apart from its piece: a piece dropped later changes nothing.
#[derive(Clone)]
pub struct SealedChunk {
    chunk: Arc<ParsedChunk>,
}

/// The bytes of one item of a [SealedChunk], and the chunk that holds them.
#[derive(Clone)]
pub struct ItemBytes {
    chunk: Arc<ParsedChunk>,
    at: usize,
}

impl core::fmt::Debug for SealedChunk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SealedChunk").field("bytes", &self.chunk.bytes_len()).finish_non_exhaustive()
    }
}

impl core::fmt::Debug for ItemBytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ItemBytes").field("len", &self.len()).finish_non_exhaustive()
    }
}

impl SealedChunk {
    /// The chunk `c` of track `track`, read from its piece with one copy and not kept in `cache`.
    ///
    /// # Errors
    ///
    /// [StoreError::NoLongerHeld] once the piece was dropped, [StoreError::Damaged] for bytes that are no chunk of items.
    pub fn read(cache: &ChunkCache, track: TrackId, c: &ChunkLoc) -> Result<Self, StoreError> {
        let damaged = || StoreError::Damaged(c.damage());
        let Fetched::Parsed(chunk) = cache.copy((track, c), Copy::Backing, Keep::No)? else {
            return Err(damaged());
        };
        let items = usize::try_from(c.count).ok();
        let reads = chunk.times().and_then(Result::ok).map(|t| t.len()) == items && chunk.payloads().is_some_and(|p| p.is_ok());
        if reads { Ok(Self { chunk }) } else { Err(damaged()) }
    }

    /// The items' starts, in order.
    pub fn starts(&self) -> Vec<i64> {
        let times = self.chunk.times().and_then(Result::ok);
        times.map(|t| (0..t.len()).map(|i| t.start(i)).collect()).unwrap_or_default()
    }

    /// The bytes of the chunk's item `at`, counted from its first; None past its last.
    pub fn item(&self, at: usize) -> Option<ItemBytes> {
        payload(&self.chunk, at)?;
        Some(ItemBytes { chunk: Arc::clone(&self.chunk), at })
    }
}

/// The payload of item `at` of `chunk`; empty where the chunk's items have none.
fn payload(chunk: &ParsedChunk, at: usize) -> Option<&[u8]> {
    match chunk.payloads()?.ok()? {
        Some(p) => p.get(at),
        None => Some(&[]),
    }
}

impl core::ops::Deref for ItemBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        payload(&self.chunk, self.at).expect("an item looked up when its bytes were taken")
    }
}
