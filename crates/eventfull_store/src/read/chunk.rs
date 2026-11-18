//! Items of one chunk block decoded into columns, for reads that hand items out in order.

use eventfull_time::TickSpan;
use ww_tape::Block;
use ww_tape::payloads::Payloads;
use ww_tape::times::EventTimes;

use super::{EventItem, overlaps};
use crate::error::{CodecError, StoreError};

/// The items of chunk block `block` from item `skip` on that overlap `range`, into `out`.
pub(crate) fn read_items(block: &Block<'_>, skip: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) -> Result<(), StoreError> {
    let from = usize::try_from(skip).unwrap_or(usize::MAX);
    let items = decode_items(block, from, range, &|_| true)?;
    out.extend((0..items.len()).map(|i| items.item(i)));
    Ok(())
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

/// The items of chunk block `block` from its item `from` on that overlap `range` and whose start `shows`, as
/// columns. Only those items are decoded: an intact chunk is entered at the first item that may overlap `range`,
/// found by binary search where its ends allow, and left at the first starting past it; a payload is read only for
/// an item kept. An lz4 payloads column is still decoded whole: its bytes count in [ItemColumns::decode_bytes]. Each
/// column is allocated once, for every item up to the first past the range; most of it unused, it is shrunk.
pub(crate) fn decode_items(
    block: &Block<'_>,
    from: usize,
    range: Option<TickSpan>,
    shows: &dyn Fn(i64) -> bool,
) -> Result<ItemColumns, StoreError> {
    let Some(chunk) = block.chunk() else {
        return Ok(ItemColumns::default());
    };
    let intact = block.is_intact();
    let first_item = chunk.head().first_item;
    let mut out = ItemColumns::default();
    let times = if intact {
        EventTimes::read(&chunk)
    } else {
        EventTimes::salvage(&chunk)
    };
    let times = match times {
        Ok(t) => t,
        Err(_) if !intact => return Ok(out),
        Err(e) => return Err(StoreError::Codec(CodecError::TimesRead(e))),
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
    let payloads = match if intact {
        Payloads::read(&chunk)
    } else {
        Payloads::salvage(&chunk)
    } {
        Ok(p) => Some(p),
        Err(_) if !intact => None,
        Err(e) => return Err(StoreError::Codec(CodecError::PayloadsRead(e))),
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
    let payload_of = |i: usize| match &payloads {
        Some(Some(p)) => match p.get(i) {
            Some(bytes) => (bytes, p.is_suspect(i)),
            // a chunk whose payload columns hold fewer items than its times
            None => (&[][..], true),
        },
        Some(None) => (&[][..], false),
        None => (&[][..], true),
    };
    // room for every item up to `to`, each with its share of the chunk's payload bytes: an ordered read keeps them
    // all, and no column grows or is copied
    let span = to - at;
    let payload_share = payload_column_bytes(&chunk).checked_mul(span).map_or(0, |b| b.checked_div(n).unwrap_or(0));
    out.reserve_exact(span, payload_share);
    for i in at..to {
        let (start, end) = (times.start(i), times.end(i));
        if !overlaps(start, end, range) || !shows(start) {
            continue;
        }
        let (payload, payload_suspect) = payload_of(i);
        out.push(i, first_item + i as u64, start, end, times.flag(i), times.is_suspect(i) || payload_suspect, payload);
    }
    // most of the room unused, items left out or payloads smaller than their share: given back, so a held part
    // counts about what it holds
    if out.bytes() > 2 * out.used_bytes() {
        out.shrink();
    }
    out.lz4_bytes = lz4_bytes(&chunk);
    Ok(out)
}

/// The bytes of `chunk`'s payloads, decoded: an lz4 column's decoded length, a raw one's length, 0 for none.
fn payload_column_bytes(chunk: &ww_tape::Chunk<'_>) -> usize {
    match chunk.columns().find(|c| c.kind == ww_tape::ColumnKind::Payloads) {
        Some(c) if c.codec == ww_tape::Codec::LZ4 => lz4_bytes(chunk),
        Some(c) => c.bytes.len(),
        None => 0,
    }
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
