//! A chunk's times for the reads that take no payload: kept apart from its body ([ChunkTimes]), read from a prefix
//! of its block, or taken from its body (CORE-149).
//!
//! Only a chunk of [TIMES_PREFIX_FROM_BYTES] or more is read for its times apart from its body: a smaller block costs
//! about what its head and first segment do, and the chunk cache holds many of them. Such a chunk's times come from
//! the times the cache keeps apart; else from its body when the cache holds that; else from a prefix of its block,
//! the head and the payload segments of its time columns, each checked against its CRC, and never its payloads.
//! Taken either way they are kept apart for the reads after this one. A prefix that doesn't read, or that holds most
//! of the block, sends the read to the body through the one check, which finds what is wrong.
//!
//! Times kept apart answer as the chunk's verdict does on each read, as the body would. Times read from a prefix,
//! or taken from those kept apart, move the chunk's verdict to times intact: what a count or a node says of it comes
//! from what was checked, so an overview no longer counts it unread. Strict checks read a chunk no read checked whole
//! yet whole first, as they do under leaf nodes.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use ww_tape::times::EventTimes;
use ww_tape::{CHUNK_HEAD_PREFIX, ChunkHead};

use super::Located;
use super::{ChunkChecks, EventReads, ItemTimes};
use crate::error::StoreError;
use crate::read::ParsedChunk;
use crate::read::check::head_matches;
use crate::read::chunk::{BlockSums, ChunkTimes, TIMES_PREFIX_FROM_BYTES, is_time_column};
use crate::verdicts::{Answer, Verdict, VerdictCell};

/// A chunk's times as a read of them takes them: from its body checked, or kept apart from it.
pub(super) enum Timed {
    Body(Arc<ParsedChunk>),
    Apart(Arc<ChunkTimes>),
}

impl Timed {
    pub(super) fn times(&self) -> &EventTimes<'_> {
        match self {
            Self::Body(p) => match p.times() {
                Some(Ok(t)) => t,
                _ => unreachable!("the chunk check found that the times read"),
            },
            Self::Apart(t) => t.times(),
        }
    }

    /// The sums of the chunk's ordinal-aligned blocks with its first item at `first_item`, made once and kept.
    pub(super) fn block_sums(&self, first_item: u64) -> Option<&BlockSums> {
        match self {
            Self::Body(p) => p.block_sums(first_item),
            Self::Apart(t) => t.block_sums(first_item),
        }
    }

    pub(super) fn item_times(&self, i: usize, ordinal: u64) -> ItemTimes {
        let t = self.times();
        ItemTimes { ordinal, start: t.start(i), end: t.end(i), flags: t.flag(i) }
    }
}

impl EventReads<'_> {
    /// Chunk `i`'s times, see the module docs of `read/events/timed.rs`: its damage when it doesn't read.
    pub(super) fn timed(&self, i: usize) -> Result<Timed, StoreError> {
        self.timed_at(&self.located(i)?)
    }

    /// [Self::timed] of chunk `c`.
    pub(super) fn timed_at(&self, c: &Located<'_>) -> Result<Timed, StoreError> {
        if c.entry.at.len < TIMES_PREFIX_FROM_BYTES as u64 {
            let _asked = self.ask_times(core::slice::from_ref(c));
            return self.chunk_at(c).map(|p| Timed::Body(p.0));
        }
        let kept = self.kept.as_ref().and_then(|cache| Some((cache, c.key()?)));
        let unchecked = self.checks() == ChunkChecks::Strict && !c.get().checked_whole();
        if !unchecked {
            if let Some((cache, key)) = &kept
                && let Some(t) = cache.times(key)
            {
                self.readable_at(c)?;
                c.advance(Verdict::TimesIntact);
                return Ok(Timed::Apart(t));
            }
            let held = kept.as_ref().is_some_and(|(cache, key)| cache.peek(key).is_some());
            if !held && let Some(t) = self.prefix_times(c)? {
                let t = Arc::new(t);
                if let Some((cache, key)) = kept {
                    cache.missed();
                    cache.keep_times((self.track, key), Arc::clone(&t));
                }
                return Ok(Timed::Apart(t));
            }
        }
        let body = self.chunk_at(c)?.0;
        if let Some((cache, key)) = kept
            && let Some(t) = ChunkTimes::of_body(&body)
        {
            cache.keep_times((self.track, key), Arc::new(t));
        }
        Ok(Timed::Body(body))
    }

    /// Chunk `c`'s times read from a prefix of its block, counted as a parse with the bytes fetched; None where the
    /// prefix doesn't read, holds most of the block or says other than the chunk's entry, or there is no prefix to
    /// fetch: the body is read then.
    fn prefix_times(&self, c: &Located<'_>) -> Result<Option<ChunkTimes>, StoreError> {
        let Some(prefix) = c.prefix() else { return Ok(None) };
        if c.get().answer(self.salvage) == Answer::Damage {
            return Ok(None);
        }
        let e = &c.entry;
        let len = usize::try_from(e.at.len).unwrap_or(usize::MAX);
        let mut buf = Vec::new();
        let fetch = |n: usize, buf: &mut Vec<u8>| prefix.fetch(n, buf);
        fetch(CHUNK_HEAD_PREFIX.min(len), &mut buf)?;
        let Some(head) = ChunkHead::head_len(&buf).ok().filter(|h| *h <= len) else {
            return Ok(None);
        };
        fetch(head, &mut buf)?;
        let Some(n) = ww_tape::chunk::prefix_len(&buf, is_time_column).ok().filter(|n| n.saturating_mul(2) < len) else {
            return Ok(None);
        };
        fetch(n, &mut buf)?;
        self.parses.fetch_add(1, Ordering::Relaxed);
        self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        let times = ChunkTimes::from_prefix(&buf, c.marks())
            .filter(|t| head_matches(&t.head(), self.track, e) && t.times().len() as u64 == e.count);
        if let Some(t) = &times {
            c.advance(Verdict::TimesIntact);
            // the first read of a chunk keeps its sums of 128 items apart, as a body's first parse does
            c.keep_group_sums(|| t.block_sums(e.first_item).map(BlockSums::chunk_sums));
        }
        Ok(times)
    }
}
