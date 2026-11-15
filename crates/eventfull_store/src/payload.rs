//! The payload columns of an events chunk: each item's length (u32) and the payloads back to back, both
//! [Codec::RAW](ww_tape::chunk::Codec::RAW).
//!
//! TODO(CORE-19): ww_tape's own payload codec (`ww_tape::payloads`, encoder and salvaging reader) replaces this
//! module once it is on wire_weaver's master; nothing outside it knows these bytes.

use ww_tape::chunk::{Chunk, Codec, ColumnKind, ColumnSpec};

/// The payload columns of a chunk's items, in item order.
pub(crate) struct EncodedPayloads {
    lengths: Vec<u8>,
    bytes: Vec<u8>,
}

impl EncodedPayloads {
    /// The columns of payloads whose lengths are `lengths` and whose bytes are `bytes` back to back.
    pub fn encode(lengths: &[u32], bytes: &[u8]) -> Self {
        debug_assert_eq!(lengths.iter().map(|l| *l as usize).sum::<usize>(), bytes.len(), "lengths add up to the bytes");
        EncodedPayloads {
            lengths: lengths.iter().flat_map(|l| l.to_le_bytes()).collect(),
            bytes: bytes.to_vec(),
        }
    }

    /// The two columns with their bytes.
    pub fn columns(&self) -> [(ColumnSpec, &[u8]); 2] {
        let spec = |kind, len| ColumnSpec { kind, codec: Codec::RAW, param: 0, len };
        [
            (spec(ColumnKind::PayloadLengths, self.lengths.len()), &self.lengths),
            (spec(ColumnKind::Payloads, self.bytes.len()), &self.bytes),
        ]
    }
}

/// The payloads of a chunk read in place.
pub(crate) struct Payloads<'b> {
    bytes: &'b [u8],
    /// Start of each item's payload in `bytes`, and the end after the last
    starts: Vec<usize>,
    /// Every item is suspect: the columns were damaged or don't agree
    suspect: bool,
}

impl<'b> Payloads<'b> {
    /// The payloads of `chunk` with `count` items; None when the chunk has no payload columns. Columns that are
    /// damaged ([Chunk::column_damaged]) or don't agree with each other give empty payloads, all suspect.
    pub fn read(chunk: &Chunk<'b>, count: usize) -> Option<Self> {
        let lengths = chunk.find(ColumnKind::PayloadLengths, 0)?;
        let bytes = chunk.find(ColumnKind::Payloads, 0)?;
        let raw = lengths.codec == Codec::RAW && bytes.codec == Codec::RAW;
        let damaged = chunk.column_damaged(&lengths) || chunk.column_damaged(&bytes);
        let starts = (raw && !damaged).then(|| starts(lengths.bytes, count, bytes.bytes.len())).flatten();
        Some(match starts {
            Some(starts) => Payloads { bytes: bytes.bytes, starts, suspect: false },
            None => Payloads { bytes: &[], starts: vec![0; count + 1], suspect: true },
        })
    }

    /// Item `i`'s payload; empty past the last item.
    pub fn get(&self, i: usize) -> &'b [u8] {
        let range = self.starts.get(i).zip(self.starts.get(i + 1));
        range.and_then(|(a, b)| self.bytes.get(*a..*b)).unwrap_or(&[])
    }

    /// Whether item `i`'s payload may be damaged.
    pub fn is_suspect(&self, _i: usize) -> bool {
        self.suspect
    }
}

/// Where each of `count` payloads starts in `total` bytes, from their u32 lengths; None when the lengths are not
/// `count` of them or don't add up to `total`.
fn starts(lengths: &[u8], count: usize, total: usize) -> Option<Vec<usize>> {
    if lengths.len() != count.checked_mul(4)? {
        return None;
    }
    let mut starts = Vec::with_capacity(count + 1);
    let mut at = 0usize;
    starts.push(0);
    for l in lengths.chunks_exact(4) {
        let l = u32::from_le_bytes(l.try_into().ok()?) as usize;
        at = at.checked_add(l)?;
        starts.push(at);
    }
    (at == total).then_some(starts)
}
