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
use crate::read::{ChainReader, ChunkRef};
use crate::sources::PieceSources;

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
        Self::checked(chunk, c.count).ok_or_else(damaged)
    }

    /// The chunk `c` of track `track` that `chain` lists ([ChainReader::chunks]), read whole and not kept in the chain's cache:
    /// what a closed run's reader takes where no file can be mapped.
    ///
    /// # Errors
    ///
    /// [StoreError::NotHere] while its bytes are away, [StoreError::Damaged] for bytes that are no chunk of items.
    pub fn of_chain<P: PieceSources>(chain: &ChainReader<P>, track: TrackId, c: &ChunkRef) -> Result<Self, StoreError> {
        let chunk = chain.chunk_apart(track, c)?;
        Self::checked(chunk, c.count).ok_or_else(|| StoreError::Damaged(chain.chunk_damage(c)))
    }

    /// `chunk` where its times and payloads read and it holds `count` items.
    pub(crate) fn checked(chunk: Arc<ParsedChunk>, count: u64) -> Option<Self> {
        let items = usize::try_from(count).ok();
        let reads = chunk.times().and_then(Result::ok).map(|t| t.len()) == items && chunk.payloads().is_some_and(|p| p.is_ok());
        reads.then_some(Self { chunk })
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
