//! What a read needs of a file of another PC, asked for at once before the first byte is read (CORE-247).
//!
//! An index names places a few KiB long and far apart. Read one after another, each costs a way to the other PC and back;
//! asked for together, they cost one ([StoreFile::bring_exact](crate::StoreFile::bring_exact)). A read inside a
//! [ReadView](crate::ReadView) meets the first place that isn't here and ends there: the others come for it all the same.
//! Nothing of this is done for files of this PC.

use std::any::Any;
use std::ops::Range;

use ww_tape::IndexPage;

use super::chunk::TIMES_PREFIX_FROM_BYTES;
use super::chunk_list::PagedPiece;
use super::{ChainReader, ChunkRef};
use crate::sources::PieceSources;

/// What was asked for: held until it is read, as nobody wants it any more after.
#[must_use = "what it asked for is dropped with it"]
#[derive(Default)]
pub(crate) struct Together(#[expect(dead_code, reason = "held for its drop alone")] Vec<Box<dyn Any + Send + Sync>>);

/// Bytes of a chunk's block that hold its head and, as far as one segment reaches, its times: a chunk whose times are
/// longer is asked for the rest once its head says so.
const TIMES_ASKED: u32 = (1 << ww_tape::chunk::SEGMENT_SHIFT) + (4 << 10);

/// Bytes asked for of the block of chunk `r` to read its times.
pub(super) fn times_len(r: &ChunkRef) -> u32 {
    if (r.len as usize) < TIMES_PREFIX_FROM_BYTES {
        r.len
    } else {
        r.len.min(TIMES_ASKED)
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// Whether what this chain reads may be on another PC: its files are all opened the same way.
    pub(crate) fn may_be_away(&self) -> bool {
        let first = self.sources.first();
        first < self.sources.count() && self.sources.file(first).is_some_and(|f| !f.is_here())
    }

    /// Ask for the blocks `refs`.
    pub(super) fn ask_blocks<'a>(&self, refs: impl IntoIterator<Item = &'a ChunkRef>) -> Together {
        if !self.may_be_away() {
            return Together::default();
        }
        self.ask(refs.into_iter().filter_map(|r| {
            let source = self.pieces.get(r.piece)?.source;
            Some((source, r.offset..r.offset.saturating_add(u64::from(r.len))))
        }))
    }

    /// Ask for the bytes a read of the times of the chunks `refs` takes, as far as is known of them.
    pub(super) fn ask_times(&self, refs: &[ChunkRef]) -> Together {
        self.ask_blocks(&refs.iter().map(|r| ChunkRef { len: self.times_known(r), ..*r }).collect::<Vec<_>>())
    }

    /// Bytes a read of the times of chunk `r` still lacks, as far as is known of them; None where they are here.
    pub(super) fn times_lacking(&self, r: &ChunkRef) -> Option<u64> {
        let first = times_len(r);
        let len = self.times_known(r);
        if self.has(r, len) {
            return None;
        }
        Some(u64::from(if self.has(r, first) { len.saturating_sub(first) } else { len }))
    }

    /// Whether the first `len` bytes of the block of chunk `r` are here.
    fn has(&self, r: &ChunkRef, len: u32) -> bool {
        let file = self.pieces.get(r.piece).and_then(|p| self.sources.file(p.source));
        file.is_none_or(|f| f.has(r.offset..r.offset.saturating_add(u64::from(len))))
    }

    /// Bytes from the start of the block of chunk `r` that hold its times: those asked for first, and once they are here
    /// what its head says, the whole block where a read takes that ([prefix_times](super::EventReads)).
    fn times_known(&self, r: &ChunkRef) -> u32 {
        let first = times_len(r);
        if first == r.len || !self.has(r, first) {
            return first;
        }
        let mut head = Vec::new();
        let mut read = |n: usize| self.chunk_prefix(r, n.min(first as usize), &mut head).ok().map(|()| head.clone());
        let stated = read(ww_tape::CHUNK_HEAD_PREFIX)
            .and_then(|b| ww_tape::ChunkHead::head_len(&b).ok())
            .and_then(&mut read)
            .and_then(|b| ww_tape::chunk::prefix_len(&b, super::chunk::is_time_column).ok());
        // a head that doesn't read sends the read to the body, which says what is wrong
        let stated = stated.and_then(|n| u32::try_from(n).ok()).filter(|n| n.saturating_mul(2) < r.len);
        stated.map_or(r.len, |n| n.max(first))
    }

    /// Ask for the bytes `inside` of the block of chunk `r`, read next.
    pub(super) fn ask_inside(&self, r: &ChunkRef, inside: Range<u64>) -> Together {
        if !self.may_be_away() || inside.is_empty() {
            return Together::default();
        }
        let source = self.pieces.get(r.piece).map(|p| p.source);
        self.ask(
            source
                .into_iter()
                .map(|s| (s, r.offset.saturating_add(inside.start)..r.offset.saturating_add(inside.end))),
        )
    }

    /// Ask for the bytes of index pages, each of a paged piece.
    pub(super) fn ask_pages<'a>(&self, pages: impl IntoIterator<Item = (&'a PagedPiece, &'a IndexPage)>) -> Together {
        if !self.may_be_away() {
            return Together::default();
        }
        self.ask(pages.into_iter().filter_map(|(pp, page)| {
            let (at, len) = page.span()?;
            let from = pp.start.saturating_add(at);
            Some((pp.source, from..from.saturating_add(len)))
        }))
    }

    /// Ask for `places`, each a source and its bytes, those of one source together.
    fn ask(&self, places: impl Iterator<Item = (usize, Range<u64>)>) -> Together {
        let mut places: Vec<_> = places.collect();
        places.sort_unstable_by_key(|(source, r)| (*source, r.start));
        let mut asked = Vec::new();
        for of_one in places.chunk_by(|a, b| a.0 == b.0) {
            let Some(file) = of_one.first().and_then(|(source, _)| self.sources.file(*source)) else {
                continue;
            };
            let ranges: Vec<Range<u64>> = of_one.iter().map(|(_, r)| r.clone()).collect();
            asked.extend(file.bring_exact(&ranges));
        }
        Together(asked)
    }
}
