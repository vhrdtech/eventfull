//! An events track being written: its open chunk shared with readers ([LiveTrack]), its item tree, and the encoding
//! of sealed items into chunk blocks.

use std::sync::Arc;

use ww_tape::chunk::chunk_len;
use ww_tape::payloads::EncodedPayloads;
use ww_tape::summary::EventTree;
use ww_tape::times::EncodedTimes;
use ww_tape::{ColumnSpec, Ends, EventFields, EventRecord, EventsDef, MAX_BLOCK_LEN, TrackDefOwned};

use crate::chain::Chain;
use crate::error::{CodecError, ItemRule, Refused, StoreError};
use crate::live::{ChunkLoc, LiveTrack, OpenChunk, PieceLoc};

/// One events track being written.
pub(crate) struct EventTrack {
    pub id: u64,
    pub number: u32,
    pub clock: u32,
    pub kind: EventsDef,
    pub sticky: bool,
    /// The definition, for a backfill result's own copy of the track
    pub def: TrackDefOwned,
    /// Item number of the open chunk's first item
    pub next_item: u64,
    /// Start of the newest sealed item: an item starting before it is late
    pub sealed_last: Option<i64>,
    /// The open chunk and the sealed chunks, shared with readers
    pub live: Arc<LiveTrack>,
    /// The item tree of the current piece
    pub tree: EventTree,
    /// The start and record item ([EventRecord]) of the newest item in a sealed chunk, kept for a sticky track
    pub newest: Option<(i64, Vec<u8>)>,
    /// Its items go to the live log as they come
    pub logged: bool,
    /// When the open chunk last went from empty to holding items or was last sealed with items left (live log only)
    pub open_since: Option<std::time::Duration>,
}

impl EventTrack {
    pub fn fields(&self) -> EventFields {
        EventFields {
            flags: self.kind.flags,
            latest_end: self.kind.ends == Ends::Spans,
        }
    }

    /// Encode `batch`, the oldest items of the open chunk, as chunk blocks of the current piece of `chain` at `piece`:
    /// one, or halves of it where one would be longer than a block. Pushes each into the item tree, whose blocks go
    /// to the chain; returns where the chunks are.
    pub fn write_batch(&mut self, chain: &mut Chain, piece: &Arc<PieceLoc>, batch: &OpenChunk) -> Result<Vec<ChunkLoc>, StoreError> {
        let mut out = Vec::new();
        self.write_range(chain, piece, batch, 0, batch.len(), &mut out)?;
        Ok(out)
    }

    fn write_range(
        &mut self,
        chain: &mut Chain,
        piece: &Arc<PieceLoc>,
        batch: &OpenChunk,
        from: usize,
        to: usize,
        out: &mut Vec<ChunkLoc>,
    ) -> Result<(), StoreError> {
        let starts = batch.starts.get(from..to).expect("a range of the batch");
        let ends = batch.ends.get(from..to).expect("a range of the batch");
        let flags = batch.flags.get(from..to).expect("a range of the batch");
        let times = EncodedTimes::encode(starts, (self.kind.ends == Ends::Spans).then_some(ends), self.kind.flags.then_some(flags))
            .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
        let payloads = match EncodedPayloads::encode(batch.payloads().skip(from).take(to - from)) {
            Ok(p) => Some(p),
            Err(ww_tape::payloads::EncodeError::TooLong { .. }) => None,
            Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
        };
        let columns: Option<Vec<_>> = payloads.as_ref().map(|p| times.columns().chain(p.columns()).collect());
        let len = columns.as_ref().map(|c| {
            let specs: Vec<ColumnSpec> = c.iter().map(|(spec, _)| *spec).collect();
            chunk_len(&specs, 0)
        });
        let Some((columns, len)) = columns.zip(len).filter(|(_, len)| *len <= MAX_BLOCK_LEN) else {
            if to - from < 2 {
                // push checks every item that may not fit alone
                return Err(StoreError::Refused(Refused::BadItem { track: self.number, why: ItemRule::TooLarge { len: 0 } }));
            }
            let mid = from + (to - from) / 2;
            self.write_range(chain, piece, batch, from, mid, out)?;
            return self.write_range(chain, piece, batch, mid, to, out);
        };
        let first_item = self.next_item + from as u64;
        let head = times.head.chunk_head(self.id, self.number, first_item);
        // everything that can refuse the items passes before their chunk is written
        for ((s, e), f) in starts.iter().zip(ends).zip(flags) {
            self.tree.push(*s, *e, *f).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        }
        chain.chunks += 1;
        let writer = chain.writer()?;
        // the events chain is not aligned: the chunk block goes where the piece ends now
        let offset = writer.bytes();
        writer.write_chunk(&head, &columns)?;
        for b in self.tree.take_blocks() {
            writer.defer_block(b)?;
        }
        let latest_end = if self.kind.ends == Ends::Spans {
            ends.iter().copied().max()
        } else {
            None
        };
        out.push(ChunkLoc {
            piece: Arc::clone(piece),
            offset,
            len: u32::try_from(len).expect("a chunk block is at most MAX_BLOCK_LEN"),
            first_item,
            count: (to - from) as u64,
            first_tick: *starts.first().expect("a chunk holds an item"),
            last_tick: *starts.last().expect("a chunk holds an item"),
            latest_end: latest_end.unwrap_or(*starts.last().expect("a chunk holds an item")),
        });
        Ok(())
    }
}

/// Whether a chunk of this one item fits a block.
pub(crate) fn item_fits(kind: EventsDef, start: i64, end: i64, flags: u32, payload: &[u8]) -> Result<bool, StoreError> {
    let times = EncodedTimes::encode(&[start], (kind.ends == Ends::Spans).then_some(&[end][..]), kind.flags.then_some(&[flags][..]))
        .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
    let payloads = match EncodedPayloads::encode([payload]) {
        Ok(p) => p,
        Err(ww_tape::payloads::EncodeError::TooLong { .. }) => return Ok(false),
        Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
    };
    let specs: Vec<ColumnSpec> = times.columns().chain(payloads.columns()).map(|(spec, _)| spec).collect();
    Ok(chunk_len(&specs, 0) <= MAX_BLOCK_LEN)
}

/// The record item of an event: its end and flags as the track's kind says, then the payload ([EventRecord]).
pub(crate) fn event_record(kind: EventsDef, start: i64, end: i64, flags: u32, payload: &[u8]) -> Result<Vec<u8>, StoreError> {
    let r = EventRecord { end: (kind.ends == Ends::Spans).then_some(end), flags, payload };
    let len = r.encoded_len(kind, start).map_err(|e| StoreError::Codec(CodecError::EventRecord(e)))?;
    let mut out = vec![0u8; len];
    r.encode(kind, start, &mut out).map_err(|e| StoreError::Codec(CodecError::EventRecord(e)))?;
    Ok(out)
}
