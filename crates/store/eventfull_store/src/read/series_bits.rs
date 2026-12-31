//! The samples of a series of bits as they lie in its chunks (CORE-274): packed, the bits of a sample side by side,
//! so a reader looks at 64 samples at once and copies none.
//!
//! What can't be given is named instead of ending the read: a reader that tells of changes says "not known" there and
//! goes on.

use std::ops::{ControlFlow, Range};

use eventfull_core::TrackId;
use ww_tape::chunk::Codec;
use ww_tape::{Element, ElementDesc, SampleShape, Samples};

use super::{ChainReader, ChunkParsed, ChunkRef, Damage, ParsedChunk, chunk_list};
use crate::error::{Refused, StoreError};
use crate::sources::PieceSources;

/// Samples of open frames packed at once.
const OPEN_ITEMS: u64 = 1 << 14;

/// A part of a series of bits, as [ChainReader::visit_bits] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BitsPart<'a> {
    /// Samples, each its channels' bits side by side from the first channel on, the lowest bit of a byte first.
    Held {
        /// The samples' indexes.
        items: Range<u64>,
        /// The bytes that hold them.
        bytes: &'a [u8],
        /// The bit of the first channel of the first sample, counted from the lowest bit of the first byte.
        first_bit: usize,
    },
    /// Samples that are not given.
    Missing {
        /// The samples' indexes.
        items: Range<u64>,
        /// The chunk that should hold them and doesn't read; None where no chunk has them.
        damage: Option<Damage>,
    },
}

impl<P: PieceSources> ChainReader<P> {
    /// The samples of `range` of series track `track`, whose element is [Element::Bool], to `f`: parts in order that leave none
    /// out, until `f` breaks. Sealed chunks and the open frames given ([Self::set_open_series]) read alike.
    ///
    /// Unlike [Self::visit_samples] it goes on behind a chunk that doesn't read, whatever the reader's mode, and gives
    /// its samples as [BitsPart::Missing]: those of a chunk that was damaged and only salvaged too. The chunks come from
    /// those the reader keeps; bits are not copied but for open frames.
    ///
    /// # Errors
    ///
    /// Refused for a track that is unknown, no series or of another element. A failure to read bytes, those of another
    /// PC that are not here among them, after `f` got what lies before.
    pub fn visit_bits(
        &self,
        track: TrackId,
        range: Range<u64>,
        f: &mut dyn FnMut(BitsPart<'_>) -> ControlFlow<()>,
    ) -> Result<(), StoreError> {
        let (shape, lanes) = self.sample_shape(track)?;
        let (number, ..) = self.series_def(track)?;
        if shape.element != ElementDesc::of(Element::Bool) {
            return Err(StoreError::Refused(Refused::WrongKind { number }));
        }
        if range.is_empty() {
            return Ok(());
        }
        let series = self.series_read_to(track, range.end)?;
        let mut scratch = chunk_list::Scratch::take(&self.range_scratch);
        self.chunks_in_to(track, range.clone(), &mut scratch)?;
        let mut next = range.start;
        for c in &scratch.chunks {
            // a copy of samples read already gives nothing new
            let from = c.first_item.max(next);
            let items = from..c.end_item().min(range.end);
            if items.is_empty() {
                continue;
            }
            let damage = self.chunk_damage(c);
            let read = if series.refused.contains(&(damage.source, damage.offset)) {
                ChunkParsed::Skip
            } else {
                self.parsed_chunk(track, c)?
            };
            if from > next && f(BitsPart::Missing { items: next..from, damage: None }).is_break() {
                return Ok(());
            }
            next = items.end;
            let chunk = match read {
                ChunkParsed::Read(chunk) => Ok(chunk),
                ChunkParsed::Stop(damage) => Err(damage),
                ChunkParsed::Skip => Err(damage),
            };
            let flow = match chunk.as_deref().map(|chunk| packed(chunk, c, (shape, lanes), &items)) {
                Ok(Some(part)) => f(part),
                Ok(None) => f(BitsPart::Missing { items, damage: Some(self.chunk_damage(c)) }),
                Err(damage) => f(BitsPart::Missing { items, damage: Some(*damage) }),
            };
            if flow.is_break() {
                return Ok(());
            }
        }
        if let Some(open) = self.open.get(&track).filter(|_| series.open) {
            let mut bytes = Vec::new();
            loop {
                let items = open.pack_bits(next..next.saturating_add(OPEN_ITEMS).min(range.end), &mut bytes);
                if items.is_empty() {
                    break;
                }
                if items.start > next && f(BitsPart::Missing { items: next..items.start, damage: None }).is_break() {
                    return Ok(());
                }
                next = items.end;
                if f(BitsPart::Held { items, bytes: &bytes, first_bit: 0 }).is_break() {
                    return Ok(());
                }
            }
        }
        if next < range.end && f(BitsPart::Missing { items: next..range.end, damage: None }).is_break() {
            return Ok(());
        }
        Ok(())
    }
}

/// The samples `items` of chunk `c`, as they lie in it; None where they are not all as they were written.
fn packed<'c>(chunk: &'c ParsedChunk, c: &ChunkRef, (shape, lanes): (SampleShape, usize), items: &Range<u64>) -> Option<BitsPart<'c>> {
    let (head, (column, is_damaged)) = (chunk.head()?, chunk.samples()?);
    if !chunk.is_intact() || is_damaged || column.codec != Codec::RAW {
        return None;
    }
    // the length and the shape checked
    Samples::of(&column, shape, usize::try_from(head.count).ok()?).ok()?;
    let first_bit = usize::try_from(items.start.checked_sub(c.first_item)?).ok()?.checked_mul(lanes)?;
    Some(BitsPart::Held { items: items.clone(), bytes: column.bytes, first_bit })
}
