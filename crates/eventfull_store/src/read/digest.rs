//! A track's content as a chain holds it, hashed: what a copy of a project is checked by against its source
//! ([crate::Store::self_contain]), and two runs are proven to hold the same data by ([crate::Store::track_digest]).

use ww_tape::{Block, TrackHash, UnitHash};

use super::{ChainReader, PieceSources};
use crate::error::StoreError;
use eventfull_core::TrackId;

impl<P: PieceSources> ChainReader<P> {
    /// The hash of track `track` as this chain holds it: each chunk's unit in item order ([TrackHash::chunk_unit]),
    /// then each record's in the order found. Two chains of the same items hash alike whatever their pieces, block
    /// numbers or repeat blocks; a chunk that doesn't read stands as its bytes' hash, so it never matches a good one.
    pub fn track_digest(&self, track: TrackId) -> Result<TrackHash, StoreError> {
        let mut hash = TrackHash::START;
        let mut buf = Vec::new();
        for c in self.chunks(track)? {
            self.chunk_bytes(c, &mut buf)?;
            let unit = match Block::read(&buf).ok().and_then(|b| b.chunk()) {
                Some(chunk) => TrackHash::chunk_unit(&chunk, &ww_tape::piece::payload_hash(chunk.payload())),
                None => UnitHash(*blake3::hash(&buf).as_bytes()),
            };
            hash = hash.then(&unit);
        }
        if let Some(number) = self.described().number_of(track) {
            for (ticks, item) in self.records(number) {
                hash = hash.record(*ticks, item);
            }
        }
        Ok(hash)
    }
}
