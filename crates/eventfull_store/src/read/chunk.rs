//! A chunk block parsed once, and its items decoded into columns for reads that hand items out in order.
//!
//! [ParsedChunk::parse] checks a block (every CRC: [Block::read]) or salvages it, and parses its times and payload
//! columns in place over its bytes. A [ChunkCache](crate::ChunkCache) keeps chunks in this form, so a chunk it holds
//! is checked once however many snapshots read it.

use std::sync::Arc;

use eventfull_time::TickSpan;
use ww_tape::payloads::{Payloads, PayloadsError};
use ww_tape::times::{EventTimes, TimesError};
use ww_tape::{Block, ChunkHead};

use super::{EventItem, overlaps};
use crate::error::{CodecError, StoreError};

/// The columns of a chunk block, parsed over its bytes.
struct Columns<'b> {
    head: ChunkHead,
    times: Result<EventTimes<'b>, TimesError>,
    /// None when the chunk has no payload columns: every payload is empty
    payloads: Result<Option<Payloads<'b>>, PayloadsError>,
    /// The payloads' bytes, decoded: an lz4 column's decoded length, a raw one's length
    payload_bytes: usize,
    /// The bytes an lz4 payloads column decodes to; 0 for a raw one or none
    lz4_bytes: usize,
}

/// A block read from its bytes, checked or salvaged.
#[derive(yoke::Yokeable)]
struct Views<'b> {
    /// None for a block that is not a chunk this reader reads
    columns: Option<Columns<'b>>,
    /// False for a block a salvage took: its items may be suspect
    intact: bool,
}

/// A chunk block, checked (or salvaged) once and its columns parsed in place over its bytes, held side by side.
pub(crate) struct ParsedChunk(yoke::Yoke<Views<'static>, Arc<[u8]>>);

impl core::fmt::Debug for ParsedChunk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ParsedChunk")
            .field("bytes", &self.bytes_len())
            .field("intact", &self.is_intact())
            .finish_non_exhaustive()
    }
}

impl ParsedChunk {
    /// Check block `bytes` and parse its columns; a block that fails its check is salvaged with `salvage`. None when
    /// it doesn't read.
    pub(crate) fn parse(bytes: Arc<[u8]>, salvage: bool) -> Option<Self> {
        yoke::Yoke::try_attach_to_cart(bytes, |b: &[u8]| {
            let block = match Block::read(b) {
                Ok(block) => block,
                Err(_) if salvage => Block::salvage(b).map_err(|_e| ())?,
                Err(_) => return Err(()),
            };
            Ok(views(&block))
        })
        .ok()
        .map(ParsedChunk)
    }

    /// `bytes` as a block that is not a chunk, not checked: for tests of what holds chunks.
    #[cfg(test)]
    pub(crate) fn bare(bytes: Arc<[u8]>) -> Self {
        ParsedChunk(yoke::Yoke::attach_to_cart(bytes, |_b: &[u8]| Views { columns: None, intact: true }))
    }

    fn views(&self) -> &Views<'_> {
        self.0.get()
    }

    /// Bytes of the block.
    pub(crate) fn bytes_len(&self) -> usize {
        self.0.backing_cart().len()
    }

    /// False for a block a salvage took.
    pub(crate) fn is_intact(&self) -> bool {
        self.views().intact
    }

    /// The chunk's head; None for a block that is not a chunk.
    pub(crate) fn head(&self) -> Option<ChunkHead> {
        self.views().columns.as_ref().map(|c| c.head)
    }

    /// The times column; None for a block that is not a chunk.
    pub(crate) fn times(&self) -> Option<Result<&EventTimes<'_>, TimesError>> {
        self.views().columns.as_ref().map(|c| c.times.as_ref().map_err(|e| *e))
    }

    /// The payload columns (None inside: the chunk has none); None for a block that is not a chunk.
    pub(crate) fn payloads(&self) -> Option<Result<Option<&Payloads<'_>>, PayloadsError>> {
        self.views().columns.as_ref().map(|c| c.payloads.as_ref().map(Option::as_ref).map_err(|e| *e))
    }
}

/// The views of `block`: its chunk's columns, parsed as checked or salvaged.
fn views<'b>(block: &Block<'b>) -> Views<'b> {
    let intact = block.is_intact();
    let columns = block.chunk().map(|chunk| {
        let lz4_bytes = lz4_bytes(&chunk);
        Columns {
            head: chunk.head(),
            times: if intact {
                EventTimes::read(&chunk)
            } else {
                EventTimes::salvage(&chunk)
            },
            payloads: if intact {
                Payloads::read(&chunk)
            } else {
                Payloads::salvage(&chunk)
            },
            payload_bytes: match chunk.columns().find(|c| c.kind == ww_tape::ColumnKind::Payloads) {
                Some(c) if c.codec == ww_tape::Codec::LZ4 => lz4_bytes,
                Some(c) => c.bytes.len(),
                None => 0,
            },
            lz4_bytes,
        }
    });
    Views { columns, intact }
}

/// The bytes an lz4 payloads column of `chunk` decodes to; 0 for a raw one, read in place, or none.
fn lz4_bytes(chunk: &ww_tape::Chunk<'_>) -> usize {
    chunk
        .columns()
        .find(|c| c.kind == ww_tape::ColumnKind::Payloads && c.codec == ww_tape::Codec::LZ4)
        // a length that doesn't read decodes nothing: the read refuses the column, a salvage marks it suspect
        .and_then(|c| ww_tape::lz4::lz4_decoded_len(c.bytes).ok())
        .unwrap_or(0)
}

/// Where decoded items go.
pub(crate) trait ItemSink {
    /// Room for `items` more items holding `payload_bytes` more payload bytes.
    fn reserve(&mut self, items: usize, payload_bytes: usize);

    /// Item at place `place` of its chunk.
    fn push(&mut self, place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]);
}

impl ItemSink for Vec<EventItem> {
    fn reserve(&mut self, items: usize, _payload_bytes: usize) {
        Vec::reserve(self, items);
    }

    fn push(&mut self, _place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]) {
        let (ordinal, start, end, flags) = item;
        Vec::push(self, EventItem { ordinal, start, end, flags, payload: payload.to_vec(), suspect });
    }
}

/// The items of chunk `parsed` from item `skip` on that overlap `range`, into `out`.
pub(crate) fn read_items(parsed: &ParsedChunk, skip: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) -> Result<(), StoreError> {
    let from = usize::try_from(skip).unwrap_or(usize::MAX);
    decode_into(parsed, from, range, &|_| true, out)
}

/// Some items of one chunk as columns, in order: a part of a read decoded once, each item made when handed out
/// ([Self::item]). It holds [Self::bytes] bytes, as allocated; its decode took [Self::decode_bytes] more for a while.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ItemColumns {
    /// Each item's place in its chunk: a decode from there gives it first
    places: Vec<u32>,
    ordinals: Vec<u64>,
    starts: Vec<i64>,
    ends: Vec<i64>,
    flags: Vec<u32>,
    suspect: Vec<bool>,
    /// Where each item's payload ends in `payload`
    payload_ends: Vec<usize>,
    payload: Vec<u8>,
    /// Bytes of the block its decode read, let go after it; 0 for one shared through a cache
    pub(crate) block_bytes: usize,
    /// Bytes its decode decompressed, an lz4 payloads column, let go after it
    pub(crate) lz4_bytes: usize,
}

impl ItemColumns {
    /// Items read some other way, as columns, the first at place `first_place`, the others after it.
    pub(crate) fn from_items(items: Vec<EventItem>, first_place: usize) -> Self {
        let mut c = ItemColumns::default();
        c.reserve_exact(items.len(), items.iter().map(|i| i.payload.len()).sum());
        for (place, i) in (first_place..).zip(items) {
            c.push(place, i.ordinal, i.start, i.end, i.flags, i.suspect, &i.payload);
        }
        c
    }

    /// Mark the items numbered as in `ordinals` (sorted) suspect.
    pub(crate) fn mark_suspect(&mut self, ordinals: &[u64]) {
        for (o, suspect) in self.ordinals.iter().zip(self.suspect.iter_mut()) {
            if ordinals.binary_search(o).is_ok() {
                *suspect = true;
            }
        }
    }

    #[expect(clippy::too_many_arguments, reason = "one per column")]
    fn push(&mut self, place: usize, ordinal: u64, start: i64, end: i64, flags: u32, suspect: bool, payload: &[u8]) {
        self.places.push(u32::try_from(place).expect("a chunk counts its items in u32"));
        self.ordinals.push(ordinal);
        self.starts.push(start);
        self.ends.push(end);
        self.flags.push(flags);
        self.suspect.push(suspect);
        self.payload.extend_from_slice(payload);
        self.payload_ends.push(self.payload.len());
    }

    pub(crate) fn len(&self) -> usize {
        self.starts.len()
    }

    /// Room for `items` more items holding `payload_bytes` more payload bytes, and no more.
    fn reserve_exact(&mut self, items: usize, payload_bytes: usize) {
        self.places.reserve_exact(items);
        self.ordinals.reserve_exact(items);
        self.starts.reserve_exact(items);
        self.ends.reserve_exact(items);
        self.flags.reserve_exact(items);
        self.suspect.reserve_exact(items);
        self.payload_ends.reserve_exact(items);
        self.payload.reserve_exact(payload_bytes);
    }

    /// The start and ordinal of item `i`, None past the last.
    pub(crate) fn key(&self, i: usize) -> Option<(i64, u64)> {
        Some((*self.starts.get(i)?, *self.ordinals.get(i)?))
    }

    /// The place in its chunk of item `i`: what a decode from there gives first.
    pub(crate) fn place(&self, i: usize) -> usize {
        *self.places.get(i).expect("i is within the items") as usize
    }

    /// Item `i`, made now.
    ///
    /// # Panics
    ///
    /// When `i` is past the last item.
    pub(crate) fn item(&self, i: usize) -> EventItem {
        let from = i.checked_sub(1).map_or(0, |p| *self.payload_ends.get(p).expect("i is within the items"));
        let to = *self.payload_ends.get(i).expect("i is within the items");
        EventItem {
            ordinal: *self.ordinals.get(i).expect("i is within the items"),
            start: *self.starts.get(i).expect("i is within the items"),
            end: *self.ends.get(i).expect("i is within the items"),
            flags: *self.flags.get(i).expect("i is within the items"),
            payload: self.payload.get(from..to).expect("payload ends rise").to_vec(),
            suspect: *self.suspect.get(i).expect("i is within the items"),
        }
    }

    /// The bytes it holds, as allocated: each column's capacity.
    pub(crate) fn bytes(&self) -> usize {
        use core::mem::size_of;
        self.places.capacity() * size_of::<u32>()
            + self.ordinals.capacity() * size_of::<u64>()
            + self.starts.capacity() * size_of::<i64>()
            + self.ends.capacity() * size_of::<i64>()
            + self.flags.capacity() * size_of::<u32>()
            + self.suspect.capacity() * size_of::<bool>()
            + self.payload_ends.capacity() * size_of::<usize>()
            + self.payload.capacity()
    }

    /// The bytes its items use: [Self::bytes] with no spare room.
    fn used_bytes(&self) -> usize {
        use core::mem::size_of;
        self.len() * (size_of::<u32>() * 2 + size_of::<u64>() + size_of::<i64>() * 2 + size_of::<bool>() + size_of::<usize>())
            + self.payload.len()
    }

    /// Give back what the columns allocated past their items.
    fn shrink(&mut self) {
        self.places.shrink_to_fit();
        self.ordinals.shrink_to_fit();
        self.starts.shrink_to_fit();
        self.ends.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.suspect.shrink_to_fit();
        self.payload_ends.shrink_to_fit();
        self.payload.shrink_to_fit();
    }

    /// Bytes the decode that made it allocated and let go: the block read and an lz4 payloads column.
    pub(crate) fn decode_bytes(&self) -> usize {
        self.block_bytes + self.lz4_bytes
    }
}

impl ItemSink for ItemColumns {
    fn reserve(&mut self, items: usize, payload_bytes: usize) {
        self.reserve_exact(items, payload_bytes);
    }

    fn push(&mut self, place: usize, item: (u64, i64, i64, u32), suspect: bool, payload: &[u8]) {
        let (ordinal, start, end, flags) = item;
        ItemColumns::push(self, place, ordinal, start, end, flags, suspect, payload);
    }
}

/// The items of chunk `parsed` from its item `from` on that overlap `range` and whose start `shows`, as columns.
/// Only those items are decoded: an intact chunk is entered at the first item that may overlap `range`, found by
/// binary search where its ends allow, and left at the first starting past it; a payload is read only for an item
/// kept. An lz4 payloads column was decoded whole when the chunk was parsed:
/// its bytes count in [ItemColumns::decode_bytes]. Each column is allocated once, for every item up to the first past
/// the range; most of it unused, it is shrunk.
pub(crate) fn decode_items(
    parsed: &ParsedChunk,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
) -> Result<ItemColumns, StoreError> {
    let mut out = ItemColumns::default();
    decode_into(parsed, from, range, shows, &mut out)?;
    // most of the room unused, items left out or payloads smaller than their share: given back, so a held part
    // counts about what it holds
    if out.bytes() > 2 * out.used_bytes() {
        out.shrink();
    }
    out.lz4_bytes = parsed.views().columns.as_ref().map_or(0, |c| c.lz4_bytes);
    Ok(out)
}

/// The items of chunk `parsed` from its item `from` on that overlap `range` and whose start `shows`, into `out`, see
/// [decode_items].
fn decode_into(
    parsed: &ParsedChunk,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
    out: &mut impl ItemSink,
) -> Result<(), StoreError> {
    let v = parsed.views();
    let Some(c) = &v.columns else { return Ok(()) };
    let intact = v.intact;
    let first_item = c.head.first_item;
    let times = match &c.times {
        Ok(t) => t,
        Err(_) if !intact => return Ok(()),
        Err(e) => return Err(StoreError::Codec(CodecError::TimesRead(*e))),
    };
    let n = times.len();
    let mut at = from.min(n);
    if let Some(r) = range
        && intact
    {
        let first = times.starts().lower_bound(r.start().0);
        let first = match times.ends() {
            ww_tape::times::Ends::Absent => first,
            // an item ends where the next starts: the one before the first starting there may reach into it
            ww_tape::times::Ends::NextStart { .. } => first.saturating_sub(1),
            ww_tape::times::Ends::Durations(_) => 0,
        };
        at = at.max(first);
    }
    // None when the payload columns don't read in a salvaged chunk: every item suspect, no payload
    let payloads = match &c.payloads {
        Ok(p) => Some(p.as_ref()),
        Err(_) if !intact => None,
        Err(e) => return Err(StoreError::Codec(CodecError::PayloadsRead(*e))),
    };
    // the items kept end at the first starting past the range, found by binary search in an intact chunk
    let past = |r: TickSpan| {
        if r.is_instant() {
            r.start().0.checked_add(1)
        } else {
            Some(r.end().0)
        }
    };
    let to = match range.filter(|_| intact).map(past) {
        Some(Some(tick)) => times.starts().lower_bound(tick).max(at),
        Some(None) | None => n,
    };
    // room for every item up to `to`, each with its share of the chunk's payload bytes: an ordered read keeps them
    // all, and no column grows or is copied
    let span = to - at;
    let payload_share = c.payload_bytes.checked_mul(span).map_or(0, |b| b.checked_div(n).unwrap_or(0));
    out.reserve(span, payload_share);
    for i in at..to {
        let (start, end) = (times.start(i), times.end(i));
        if !overlaps(start, end, range) || !shows(start) {
            continue;
        }
        let (payload, payload_suspect) = match payloads {
            Some(Some(p)) => match p.get(i) {
                Some(bytes) => (bytes, p.is_suspect(i)),
                // a chunk whose payload columns hold fewer items than its times
                None => (&[][..], true),
            },
            Some(None) => (&[][..], false),
            None => (&[][..], true),
        };
        out.push(
            i,
            (first_item + i as u64, start, end, times.flag(i)),
            times.is_suspect(i) || payload_suspect,
            payload,
        );
    }
    Ok(())
}
