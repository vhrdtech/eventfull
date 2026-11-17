//! Reads of one events track on its packed chunk bytes: lower bound, last at or before (CORE-55), get by item
//! number, iteration either way, counts in a range, and nodes of the item tree.
//!
//! An [EventReads] holds the track's chunk directory (first item, count, first and last tick, latest end per chunk)
//! and the items no chunk holds yet (a writer's open chunk, or a stopped writer's live log), and nothing decoded.
//! A query searches the directory, then the chunk in place through ww_tape's codecs: the group headers of the
//! starts column, one load per item. A chunk's block is checked and parsed once, the first time a query reaches it,
//! and kept parsed while the reads live, up to a byte budget; past it a chunk is parsed for the call and let go.
//!
//! Item numbers are the track's ordinals: a chunk's items are numbered from its first item, the open items after
//! the last sealed one. Ordinals that no chunk holds (damage a reader passed over) are skipped by iteration and
//! give None from [EventReads::get]. Reads need a track whose chunks follow each other in time, as a run's own
//! tracks do; a backfill run's track, whose chunks overlap, is read with the timeline's [Cursor](crate::Cursor).

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use eventfull_time::TickSpan;
use ww_tape::Block;
use ww_tape::bitpack::GROUP;
use ww_tape::payloads::Payloads;
use ww_tape::summary::EventNode;
use ww_tape::times::EventTimes;

use crate::error::{CodecError, Refused, StoreError};
use crate::live::OpenChunk;
use crate::read::{Damage, EventItem};

/// Default of [EventReads::with_budget]: 64 MiB of parsed chunk bytes kept.
pub const PARSED_BYTES_DEFAULT: usize = 64 << 20;

/// One chunk of the directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Entry {
    /// Where its block is, for the damage a bad one gives
    pub at: Damage,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
}

impl Entry {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// What a fetch of a chunk's bytes gives.
pub(crate) enum Fetched {
    /// The block's bytes.
    Bytes(Arc<[u8]>),
    /// The block doesn't read, and where it is.
    Bad(Damage),
}

/// Fetches the bytes of chunk `i` of the directory.
pub(crate) type Fetch<'a> = Box<dyn Fn(usize) -> Result<Fetched, StoreError> + Send + Sync + 'a>;

/// A chunk's columns, parsed in place over its bytes.
#[derive(yoke::Yokeable)]
struct Views<'b> {
    times: EventTimes<'b>,
    /// None when the chunk has no payload columns: every payload is empty
    payloads: Option<Payloads<'b>>,
    /// Read by salvage: items may be suspect
    salvaged: bool,
}

/// A chunk's bytes and its columns parsed over them, held side by side (no second allocation).
struct Parsed(yoke::Yoke<Views<'static>, Arc<[u8]>>);

impl Parsed {
    fn times(&self) -> &EventTimes<'_> {
        &self.0.get().times
    }

    fn payload(&self, i: usize) -> (&[u8], bool) {
        let v = self.0.get();
        match &v.payloads {
            Some(p) => match p.get(i) {
                Some(bytes) => (bytes, p.is_suspect(i)),
                // a chunk whose payload columns hold fewer items than its times
                None => (&[], true),
            },
            None => (&[], false),
        }
    }

    fn suspect(&self, i: usize) -> bool {
        let v = self.0.get();
        v.salvaged && v.times.is_suspect(i)
    }
}

/// A parsed chunk: kept by the reads, or parsed for one call past the budget.
enum Held<'r> {
    Kept(&'r Parsed),
    Own(Box<Parsed>),
}

impl core::ops::Deref for Held<'_> {
    type Target = Parsed;

    fn deref(&self) -> &Parsed {
        match self {
            Held::Kept(p) => p,
            Held::Own(p) => p,
        }
    }
}

/// The start, end and flags of one item, without its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemTimes {
    pub ordinal: u64,
    pub start: i64,
    /// The start for an instant.
    pub end: i64,
    pub flags: u32,
}

/// Reads of one ordered events track, see the [module docs](self).
pub struct EventReads<'a> {
    track: TrackId,
    dir: Vec<Entry>,
    fetch: Fetch<'a>,
    /// Past the last item of each chunk: what an ordinal is searched in
    ends: Vec<u64>,
    /// The last start of each chunk: what a tick is searched in
    last_ticks: Vec<i64>,
    /// Items of the chunks before each chunk, and of all of them last
    held: Vec<u64>,
    /// Each chunk once parsed, while within the budget
    parsed: Vec<OnceLock<Parsed>>,
    parsed_bytes: AtomicUsize,
    budget: usize,
    /// Items after the sealed ones, sorted by start
    open: Arc<OpenChunk>,
    /// Ordinal of the first open item
    open_first: u64,
    /// Whether a block that fails its check is salvaged instead of refused
    salvage: bool,
}

impl core::fmt::Debug for EventReads<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EventReads")
            .field("track", &self.track)
            .field("chunks", &self.dir.len())
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl<'a> EventReads<'a> {
    /// The reads of `track` over chunks `dir` (by first item), fetched by `fetch`, and `open` items numbered from
    /// `open_first`. Refuses chunks that don't follow each other in time, or open items starting before the last
    /// sealed start. A chunk whose items an earlier chunk numbered already (a copy damage left) is passed over.
    pub(crate) fn new(
        track: TrackId,
        mut dir: Vec<Entry>,
        fetch: Fetch<'a>,
        open: Arc<OpenChunk>,
        open_first: u64,
        salvage: bool,
    ) -> Result<Self, StoreError> {
        let mut end = 0u64;
        dir.retain(|e| {
            let keep = e.count > 0 && e.first_item >= end;
            if keep {
                end = e.end_item();
            }
            keep
        });
        let ordered = dir.windows(2).all(|w| matches!(w, [a, b] if a.last_tick <= b.first_tick));
        let open_after = match (dir.last(), open.starts.first()) {
            (Some(l), Some(f)) => l.last_tick <= *f && l.end_item() <= open_first,
            _ => true,
        };
        if !ordered || !open_after {
            return Err(StoreError::Refused(Refused::UnorderedTrack { id: track }));
        }
        let parsed = (0..dir.len()).map(|_| OnceLock::new()).collect();
        Ok(EventReads {
            track,
            ends: dir.iter().map(Entry::end_item).collect(),
            last_ticks: dir.iter().map(|e| e.last_tick).collect(),
            held: core::iter::once(0)
                .chain(dir.iter().scan(0u64, |n, e| {
                    *n += e.count;
                    Some(*n)
                }))
                .collect(),
            dir,
            fetch,
            parsed,
            parsed_bytes: AtomicUsize::new(0),
            budget: PARSED_BYTES_DEFAULT,
            open,
            open_first,
            salvage,
        })
    }

    /// Keep at most `bytes` of parsed chunk bytes (default [PARSED_BYTES_DEFAULT]).
    pub fn with_budget(mut self, bytes: usize) -> Self {
        self.budget = bytes;
        self
    }

    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The ordinal past the last item: the number of items when no chunk was lost.
    pub fn end_ordinal(&self) -> u64 {
        if self.open.is_empty() {
            self.dir.last().map_or(0, Entry::end_item)
        } else {
            self.open_first + self.open.len() as u64
        }
    }

    /// Items held: those of the chunks read and the open ones.
    pub fn len(&self) -> u64 {
        self.dir.iter().map(|e| e.count).sum::<u64>() + self.open.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The ordinal of the first item the reads hold; None when there is none.
    pub fn first_ordinal(&self) -> Option<u64> {
        self.dir
            .first()
            .map(|e| e.first_item)
            .or_else(|| (!self.open.is_empty()).then_some(self.open_first))
    }

    /// The first start and the last start of the track; None when empty.
    pub fn extent(&self) -> Option<(i64, i64)> {
        let first = self.dir.first().map(|e| e.first_tick).or_else(|| self.open.starts.first().copied())?;
        let last = self.open.starts.last().copied().or_else(|| self.dir.last().map(|e| e.last_tick))?;
        Some((first, last))
    }

    /// The largest end of any item; None when empty.
    pub fn latest_end(&self) -> Option<i64> {
        let sealed = self.dir.iter().map(|e| e.latest_end.max(e.last_tick)).max();
        let open = self.open.ends.iter().copied().max();
        sealed.max(open)
    }

    /// Chunk `i` of the directory, parsed.
    fn chunk(&self, i: usize) -> Result<Held<'_>, StoreError> {
        let slot = self.parsed.get(i).expect("i names a chunk of the directory");
        if let Some(p) = slot.get() {
            return Ok(Held::Kept(p));
        }
        let bytes = match (self.fetch)(i)? {
            Fetched::Bytes(bytes) => bytes,
            Fetched::Bad(d) => return Err(StoreError::Damaged(d)),
        };
        let len = bytes.len();
        let salvage = self.salvage;
        let at = self.dir.get(i).expect("i names a chunk of the directory").at;
        let parsed = yoke::Yoke::try_attach_to_cart(bytes, |b: &[u8]| parse(b, salvage))
            .map(Parsed)
            .map_err(|e| match e {
                ParseError::Bad => StoreError::Damaged(at),
                ParseError::Store(e) => e,
            })?;
        if self.parsed_bytes.fetch_add(len, Ordering::Relaxed).saturating_add(len) <= self.budget {
            // a race parsed it twice at most: either copy is the same
            let _ = slot.set(parsed);
            return Ok(Held::Kept(slot.get().expect("set above, or by the race")));
        }
        self.parsed_bytes.fetch_sub(len, Ordering::Relaxed);
        Ok(Held::Own(Box::new(parsed)))
    }

    /// The directory index of the chunk holding `ordinal`; None when no chunk does.
    fn chunk_of(&self, ordinal: u64) -> Option<usize> {
        // chunks of one size, the common case, are found by division
        if let Some(first) = self.dir.first()
            && let Some(k) = ordinal.checked_sub(first.first_item)
            && let Ok(i) = usize::try_from(k / first.count)
            && let Some(e) = self.dir.get(i)
            && e.first_item <= ordinal
            && ordinal < e.end_item()
        {
            return Some(i);
        }
        let i = self.ends.partition_point(|e| *e <= ordinal);
        self.dir.get(i).filter(|e| e.first_item <= ordinal).map(|_| i)
    }

    /// Item `ordinal` with its payload; None when no chunk or open item has it.
    pub fn get(&self, ordinal: u64) -> Result<Option<EventItem>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(Some(open_item(&self.open, at, ordinal)));
        }
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(None) };
        let e = self.dir.get(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        let i = (ordinal - e.first_item) as usize;
        let t = c.times();
        if i >= t.len() {
            return Ok(None);
        }
        let (payload, payload_suspect) = c.payload(i);
        Ok(Some(EventItem {
            ordinal,
            start: t.start(i),
            end: t.end(i),
            flags: t.flag(i),
            payload: payload.to_vec(),
            suspect: c.suspect(i) || payload_suspect,
        }))
    }

    /// The start, end and flags of item `ordinal`; None when no chunk or open item has it.
    pub fn times(&self, ordinal: u64) -> Result<Option<ItemTimes>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(open_times(&self.open, at, ordinal));
        }
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(None) };
        let e = self.dir.get(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        let i = (ordinal - e.first_item) as usize;
        let t = c.times();
        if i >= t.len() {
            return Ok(None);
        }
        let start = t.start(i);
        let end = match t.ends() {
            ww_tape::times::Ends::Absent => start,
            _ => t.end(i),
        };
        Ok(Some(ItemTimes { ordinal, start, end, flags: t.flag(i) }))
    }

    /// The start of item `ordinal` alone: one group header and one load; None when no chunk or open item has it.
    pub fn start(&self, ordinal: u64) -> Result<Option<i64>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(self.open.starts.get(at).copied());
        }
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(None) };
        let e = self.dir.get(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        let i = (ordinal - e.first_item) as usize;
        let t = c.times();
        Ok((i < t.len()).then(|| t.start(i)))
    }

    /// The payload of item `ordinal`; None when no chunk or open item has it.
    pub fn payload(&self, ordinal: u64) -> Result<Option<Vec<u8>>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(self.open.payloads().nth(at).map(<[u8]>::to_vec));
        }
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(None) };
        let e = self.dir.get(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        let i = (ordinal - e.first_item) as usize;
        Ok((i < c.times().len()).then(|| c.payload(i).0.to_vec()))
    }

    fn open_index(&self, ordinal: u64) -> Option<usize> {
        let at = usize::try_from(ordinal.checked_sub(self.open_first)?).ok()?;
        (at < self.open.len()).then_some(at)
    }

    /// The ordinal of the first item starting at or after `t`; [Self::end_ordinal] when none does.
    pub fn lower_bound(&self, t: i64) -> Result<u64, StoreError> {
        let ci = self.last_ticks.partition_point(|l| *l < t);
        if let Some(e) = self.dir.get(ci) {
            if t <= e.first_tick {
                return Ok(e.first_item);
            }
            let c = self.chunk(ci)?;
            let i = c.times().starts().lower_bound(t);
            return Ok(e.first_item + i as u64);
        }
        let at = self.open.starts.partition_point(|s| *s < t);
        if at == 0 && self.open.is_empty() {
            return Ok(self.end_ordinal());
        }
        Ok(self.open_first + at as u64)
    }

    /// The ordinal of the last item starting at or before `t` (CORE-55); None when every item starts after it.
    pub fn last_at_or_before(&self, t: i64) -> Result<Option<u64>, StoreError> {
        let past = match t.checked_add(1) {
            Some(t1) => self.lower_bound(t1)?,
            None => self.end_ordinal(),
        };
        // the item before `past`, past any ordinals no chunk holds
        let Some(before) = past.checked_sub(1) else { return Ok(None) };
        if before >= self.open_first || self.chunk_of(before).is_some() {
            return Ok(Some(before));
        }
        let ci = self.dir.partition_point(|e| e.end_item() <= before);
        Ok(ci.checked_sub(1).and_then(|i| self.dir.get(i)).map(|e| e.end_item() - 1))
    }

    /// Items starting in `range` (an instant range: those starting at its tick), by two lower bounds.
    pub fn count(&self, range: TickSpan) -> Result<u64, StoreError> {
        let from = self.lower_bound(range.start().0)?;
        let to = match range.is_instant() {
            true => match range.start().0.checked_add(1) {
                Some(t) => self.lower_bound(t)?,
                None => self.end_ordinal(),
            },
            false => self.lower_bound(range.end().0)?,
        };
        Ok(self.held_between(from, to.max(from)))
    }

    /// Items held with ordinals in `from..to`: what no chunk holds is not counted.
    fn held_between(&self, from: u64, to: u64) -> u64 {
        self.held_below(to) - self.held_below(from)
    }

    /// Items held with ordinals below `o`.
    fn held_below(&self, o: u64) -> u64 {
        let ci = self.ends.partition_point(|e| *e <= o);
        let before = self.held.get(ci).copied().unwrap_or(0);
        let inside = self.dir.get(ci).map_or(0, |e| o.saturating_sub(e.first_item).min(e.count));
        let open_to = self.open_first + self.open.len() as u64;
        before + inside + open_to.min(o).saturating_sub(self.open_first)
    }

    /// The times of items `ordinals`, in order; `.rev()` walks them back. Decoded a group of 128 at a time.
    pub fn iter_times(&self, ordinals: Range<u64>) -> TimesIter<'_, 'a> {
        TimesIter {
            reads: self,
            front: ordinals.start,
            back: ordinals.end.max(ordinals.start),
            fbuf: None,
            bbuf: None,
        }
    }

    /// Call `f` with the times of items `ordinals` a decoded group at a time (at most 128 items), in order, or from
    /// the last back with `back`; each batch is in order of ordinal either way. Stops when `f` breaks. The fastest
    /// walk: no item is copied out one by one.
    pub fn scan(
        &self,
        ordinals: Range<u64>,
        back: bool,
        mut f: impl FnMut(&TimesBatch<'_>) -> core::ops::ControlFlow<()>,
    ) -> Result<(), StoreError> {
        let mut it = self.iter_times(ordinals);
        let mut buf: Option<Box<GroupBuf>> = None;
        while it.front < it.back {
            let o = match back {
                false => match it.next_held(it.front) {
                    Some(o) if o < it.back => o,
                    _ => break,
                },
                true => match it.prev_held(it.back) {
                    Some(o) if o >= it.front => o,
                    _ => break,
                },
            };
            if let Some(at) = self.open_index(o) {
                // the open items from `o` in one batch
                let (lo, hi) = match back {
                    false => (at, (it.back - self.open_first).min(self.open.len() as u64) as usize),
                    true => ((it.front.max(self.open_first) - self.open_first) as usize, at + 1),
                };
                let batch = TimesBatch {
                    first: self.open_first + lo as u64,
                    starts: self.open.starts.get(lo..hi).unwrap_or(&[]),
                    ends: self.open.ends.get(lo..hi).unwrap_or(&[]),
                    flags: self.open.flags.get(lo..hi).unwrap_or(&[]),
                };
                match back {
                    false => it.front = batch.first + batch.starts.len() as u64,
                    true => it.back = batch.first,
                }
                if f(&batch).is_break() {
                    break;
                }
                continue;
            }
            if !it.load(o, &mut buf)? {
                break;
            }
            let b = buf.as_deref().expect("loaded");
            let lo = (it.front.max(b.first) - b.first) as usize;
            let hi = (it.back.min(b.first + b.n as u64) - b.first) as usize;
            let batch = TimesBatch {
                first: b.first + lo as u64,
                starts: b.starts.get(lo..hi).unwrap_or(&[]),
                ends: b.ends.get(lo..hi).unwrap_or(&[]),
                flags: b.flags.get(lo..hi).unwrap_or(&[]),
            };
            match back {
                false => it.front = batch.first + batch.starts.len() as u64,
                true => it.back = batch.first,
            }
            if f(&batch).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Items `ordinals` with their payloads, in order; `.rev()` walks them back.
    pub fn iter_items(&self, ordinals: Range<u64>) -> impl DoubleEndedIterator<Item = Result<EventItem, StoreError>> + '_ {
        self.iter_times(ordinals).map(move |t| {
            let t = t?;
            let payload = self.payload(t.ordinal)?.unwrap_or_default();
            let suspect = self.suspect(t.ordinal)?;
            Ok(EventItem {
                ordinal: t.ordinal,
                start: t.start,
                end: t.end,
                flags: t.flags,
                payload,
                suspect,
            })
        })
    }

    fn suspect(&self, ordinal: u64) -> Result<bool, StoreError> {
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(false) };
        let e = self.dir.get(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        let i = (ordinal - e.first_item) as usize;
        Ok(c.suspect(i) || c.payload(i).1)
    }

    /// The times of the items starting in `range`, in order.
    pub fn iter_range(&self, range: TickSpan) -> Result<TimesIter<'_, 'a>, StoreError> {
        let from = self.lower_bound(range.start().0)?;
        let to = self.lower_bound(range.end().0)?;
        Ok(self.iter_times(from..to.max(from)))
    }

    /// The summary of items `ordinals` as one tree node (first and last start, flags OR, latest end), from group
    /// headers and the group flag ORs where a whole group is inside; None when no item is held there.
    pub fn node(&self, ordinals: Range<u64>) -> Result<Option<EventNode>, StoreError> {
        let mut acc: Option<EventNode> = None;
        let mut merge = |n: EventNode| match acc.as_mut() {
            Some(a) => a.merge(&n),
            None => acc = Some(n),
        };
        let ci = self.ends.partition_point(|e| *e <= ordinals.start);
        let mut buf = [0i64; GROUP];
        for (ci, e) in self.dir.iter().enumerate().skip(ci) {
            if e.first_item >= ordinals.end {
                break;
            }
            let from = (ordinals.start.max(e.first_item) - e.first_item) as usize;
            let to = (ordinals.end.min(e.end_item()) - e.first_item) as usize;
            if from == 0 && to as u64 == e.count {
                // flags need the chunk: its groups' ORs
                let c = self.chunk(ci)?;
                let t = c.times();
                let flags = (0..t.starts().group_count()).fold(0, |f, g| f | t.group_flags(g));
                merge(EventNode {
                    first_tick: e.first_tick,
                    last_tick: e.last_tick,
                    flags,
                    latest_end: e.latest_end.max(e.last_tick),
                });
                continue;
            }
            let c = self.chunk(ci)?;
            let t = c.times();
            let mut i = from;
            while i < to {
                let g = i / GROUP;
                let g_from = g * GROUP;
                let g_to = (g_from + GROUP).min(t.len());
                if i == g_from && g_to <= to {
                    let n = t.decode_group_ends(g, &mut buf);
                    let latest_end = buf.iter().take(n).copied().max().unwrap_or(i64::MIN);
                    let first = t.start(g_from);
                    let last = t.start(g_to - 1);
                    merge(EventNode {
                        first_tick: first,
                        last_tick: last,
                        flags: t.group_flags(g),
                        latest_end: latest_end.max(last),
                    });
                    i = g_to;
                } else {
                    let end = g_to.min(to);
                    for j in i..end {
                        merge(EventNode::item(t.start(j), t.end(j), t.flag(j)));
                    }
                    i = end;
                }
            }
        }
        let open_to = self.open_first + self.open.len() as u64;
        for o in ordinals.start.max(self.open_first)..ordinals.end.min(open_to) {
            let at = (o - self.open_first) as usize;
            if let Some(t) = open_times(&self.open, at, o) {
                merge(EventNode::item(t.start, t.end, t.flags));
            }
        }
        Ok(acc)
    }
}

/// Open item `at`, numbered `ordinal`.
fn open_item(open: &OpenChunk, at: usize, ordinal: u64) -> EventItem {
    let t = open_times(open, at, ordinal).expect("at is an open item");
    let payload = open.payloads().nth(at).map(<[u8]>::to_vec).unwrap_or_default();
    EventItem {
        ordinal,
        start: t.start,
        end: t.end,
        flags: t.flags,
        payload,
        suspect: false,
    }
}

fn open_times(open: &OpenChunk, at: usize, ordinal: u64) -> Option<ItemTimes> {
    Some(ItemTimes {
        ordinal,
        start: *open.starts.get(at)?,
        end: *open.ends.get(at)?,
        flags: *open.flags.get(at)?,
    })
}

enum ParseError {
    Bad,
    Store(StoreError),
}

/// The columns of chunk block `bytes`, checked; salvaged when the check fails and `salvage`.
fn parse(bytes: &[u8], salvage: bool) -> Result<Views<'_>, ParseError> {
    let block = match Block::read(bytes) {
        Ok(b) => b,
        Err(_) if salvage => Block::salvage(bytes).map_err(|_| ParseError::Bad)?,
        Err(_) => return Err(ParseError::Bad),
    };
    let chunk = block.chunk().ok_or(ParseError::Store(StoreError::Refused(Refused::WrongKind { number: 0 })))?;
    let intact = block.is_intact();
    let times = match intact {
        true => EventTimes::read(&chunk),
        false => EventTimes::salvage(&chunk),
    }
    .map_err(|e| ParseError::Store(StoreError::Codec(CodecError::TimesRead(e))))?;
    let payloads = match intact {
        true => Payloads::read(&chunk),
        false => Payloads::salvage(&chunk),
    }
    .map_err(|e| ParseError::Store(StoreError::Codec(CodecError::PayloadsRead(e))))?;
    Ok(Views { times, payloads, salvaged: !intact })
}

/// The times of consecutive items, numbered from `first`: one decoded group, or open items.
#[derive(Debug, Clone, Copy)]
pub struct TimesBatch<'b> {
    pub first: u64,
    pub starts: &'b [i64],
    /// The start for an instant.
    pub ends: &'b [i64],
    pub flags: &'b [u32],
}

/// A decoded group: its first ordinal and its items' times.
struct GroupBuf {
    first: u64,
    n: usize,
    starts: [i64; GROUP],
    ends: [i64; GROUP],
    flags: [u32; GROUP],
}

impl GroupBuf {
    fn holds(&self, ordinal: u64) -> bool {
        ordinal >= self.first && ordinal < self.first + self.n as u64
    }

    fn at(&self, ordinal: u64) -> ItemTimes {
        let i = (ordinal - self.first) as usize;
        ItemTimes {
            ordinal,
            start: *self.starts.get(i).expect("held"),
            end: *self.ends.get(i).expect("held"),
            flags: *self.flags.get(i).expect("held"),
        }
    }
}

/// The times of a range of items either way, see [EventReads::iter_times].
pub struct TimesIter<'r, 'a> {
    reads: &'r EventReads<'a>,
    /// The next ordinal from the front, and past the next from the back
    front: u64,
    back: u64,
    fbuf: Option<Box<GroupBuf>>,
    bbuf: Option<Box<GroupBuf>>,
}

impl TimesIter<'_, '_> {
    /// Decode the group holding `ordinal` into `buf`; false when no chunk holds it.
    fn load(&self, ordinal: u64, buf: &mut Option<Box<GroupBuf>>) -> Result<bool, StoreError> {
        let r = self.reads;
        let Some(ci) = r.chunk_of(ordinal) else { return Ok(false) };
        let e = r.dir.get(ci).expect("chunk_of names a chunk");
        let c = r.chunk(ci)?;
        let t = c.times();
        let i = (ordinal - e.first_item) as usize;
        if i >= t.len() {
            return Ok(false);
        }
        let g = i / GROUP;
        let b = buf.get_or_insert_with(|| {
            Box::new(GroupBuf {
                first: 0,
                n: 0,
                starts: [0; GROUP],
                ends: [0; GROUP],
                flags: [0; GROUP],
            })
        });
        b.n = t.decode_group_ends(g, &mut b.ends);
        t.starts().decode_group(g, &mut b.starts);
        match t.flags() {
            Some(f) => {
                f.decode_group(g, &mut b.flags);
            }
            None => b.flags = [0; GROUP],
        }
        b.first = e.first_item + (g * GROUP) as u64;
        Ok(true)
    }

    /// The next ordinal at or after `o` held by a chunk or open item, below `back`.
    fn next_held(&self, o: u64) -> Option<u64> {
        let r = self.reads;
        if o >= r.open_first || r.chunk_of(o).is_some() {
            return Some(o);
        }
        let ci = r.dir.partition_point(|e| e.end_item() <= o);
        let next = r.dir.get(ci).map_or(r.open_first, |e| e.first_item);
        Some(next)
    }

    /// The last ordinal below `o` held by a chunk or open item.
    fn prev_held(&self, o: u64) -> Option<u64> {
        let r = self.reads;
        let o = o.checked_sub(1)?;
        if o >= r.open_first || r.chunk_of(o).is_some() {
            return Some(o);
        }
        let ci = r.dir.partition_point(|e| e.end_item() <= o);
        ci.checked_sub(1).and_then(|i| r.dir.get(i)).map(|e| e.end_item() - 1)
    }

    fn take(&mut self, o: u64, front: bool) -> Option<Result<ItemTimes, StoreError>> {
        let r = self.reads;
        if let Some(at) = r.open_index(o) {
            return open_times(&r.open, at, o).map(Ok);
        }
        let mut buf = if front { self.fbuf.take() } else { self.bbuf.take() };
        let held = buf.as_ref().is_some_and(|b| b.holds(o));
        let out = if held {
            Some(Ok(buf.as_ref().expect("held").at(o)))
        } else {
            match self.load(o, &mut buf) {
                Ok(true) => Some(Ok(buf.as_ref().expect("loaded").at(o))),
                Ok(false) => None,
                Err(e) => Some(Err(e)),
            }
        };
        if front {
            self.fbuf = buf;
        } else {
            self.bbuf = buf;
        }
        out
    }
}

impl Iterator for TimesIter<'_, '_> {
    type Item = Result<ItemTimes, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        if let Some(b) = self.fbuf.as_deref()
            && b.holds(self.front)
        {
            let t = b.at(self.front);
            self.front += 1;
            return Some(Ok(t));
        }
        let o = self.next_held(self.front)?;
        if o >= self.back {
            self.front = self.back;
            return None;
        }
        self.front = o + 1;
        let out = self.take(o, true);
        if matches!(out, Some(Err(_))) {
            // a chunk that doesn't read ends the walk
            self.front = self.back;
        }
        out
    }
}

impl DoubleEndedIterator for TimesIter<'_, '_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        if let Some(b) = self.bbuf.as_deref()
            && self.back > b.first
            && b.holds(self.back - 1)
        {
            self.back -= 1;
            return Some(Ok(b.at(self.back)));
        }
        let o = self.prev_held(self.back)?;
        if o < self.front {
            self.back = self.front;
            return None;
        }
        self.back = o;
        let out = self.take(o, false);
        if matches!(out, Some(Err(_))) {
            self.back = self.front;
        }
        out
    }
}
