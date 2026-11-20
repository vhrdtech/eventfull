//! Repeating sequences in an events track's items, found and written as items of another track (CORE-7).
//!
//! A repeat is a stretch of items where one sequence of at most [RepeatOptions::depth] items, of any length up to it,
//! comes at least twice in a row, ending on a whole sequence: with depth 2, items `0 1 2 3 1 2 1 2 1 2 3 3 3 1 2` hold
//! `(1 2)` three times and `(3)` three times. Two items match when their payloads are equal, and their flags when
//! [RepeatOptions::compare_flags] asks. The search goes left to right: from the first item not yet in a repeat it
//! takes the sequence length whose repeats cover the most items, the shortest on a tie, and goes on after them. An
//! item where no sequence repeats is passed over. The earliest start wins over more items later, and a trailing
//! partial cycle is never part of a repeat: with depth 2, `1 1 2 1 2 1 2` gives `(1)` twice, then `(2 1)` twice, and
//! the last `2` is left out, not `1` then `(1 2)` three times.
//!
//! A [RepeatFinder] takes items one at a time in order of start, so a finished track and a live one are searched by
//! the same code, at a cost of O(depth) per item. A repeat comes out once the item that ends it is in, at a gap
//! ([RepeatFinder::push_gap]) or at [RepeatFinder::finish]; [Repeat::ended] says which.
//!
//! The finder holds each distinct payload of its window once, a record per item not yet known to be in the coming
//! repeat, and for each sequence length the items of the window that break it: O(depth squared) at worst, about
//! 212 KB at [REPEAT_DEPTH_MAX]. A long repeat is kept as its first sequence and the start, end and flags of the
//! rest. What it holds
//! is at most [RepeatOptions::history_bytes_max] ([RepeatFinder::held_bytes]). When an item takes it past the limit,
//! the finder decides at once with the items it holds, as if the input ended there: the repeat with the most items
//! so far is taken ([RepeatEnd::Limit]), or the first item passed over, until it is within the limit again. A repeat
//! may then be cut in two, or one of long payloads missed; an item whose payload alone passes the limit is passed
//! over. [RepeatFinder::limit_decisions] counts these decisions.
//!
//! A repeat is written as one item spanning its items, half-open as every span of the store: from the earliest start
//! of its items to their latest end. For instants the end is the last instant's tick, so `[first, last)` holds every
//! instant but the last, which is the end tick, as for every span of the store. The destination track must take
//! spans ([write_repeats]). Its payload is a [RepeatedSequence](eventfull_core::RepeatedSequence): the sequence and
//! how many times it came. The items go to an [EventsWriter] the caller gives ([write_repeats]) or back to the caller
//! ([find_repeats]); a derived run of its own, unsaved, waits on the RAM store's unsaved runs (RS3).

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

use eventfull_core::RepeatedSequenceOwned;
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::Ends;

use crate::error::{ItemRule, Refused, RepeatRefused, StoreError};
use crate::events::EventsWriter;
use crate::read::EventItem;

/// The default of [RepeatOptions::history_bytes_max]: 1 MiB.
pub const REPEAT_HISTORY_BYTES_MAX_DEFAULT: usize = 1 << 20;
/// The deepest search taken. The finder keeps the misses of each sequence length in its window, O(depth squared) at
/// worst: about 212 KB on random input at this depth, within [REPEAT_HISTORY_BYTES_MAX_DEFAULT], so the default
/// limit never cuts a repeat for them.
pub const REPEAT_DEPTH_MAX: usize = 256;
/// A freed payload buffer with more capacity than this is dropped, not kept for the next payload.
const SPARE_CAPACITY_MAX: usize = 4096;
/// A spare buffer is reused for a payload when its capacity is at most twice the payload's length, or this.
const SPARE_FIT_BYTES: usize = 64;
/// Freed payload buffers kept for reuse at most.
const SPARES_MAX: usize = 64;
/// Bytes counted for each distinct payload held besides its buffer: its slot and its place in the index.
const SLOT_OVERHEAD_BYTES: usize = size_of::<Slot>() + size_of::<u32>();

/// How a [RepeatFinder] matches items, what it puts into each repeat and how much it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatOptions {
    /// The longest sequence looked for, in items: every length from 1 to it is. 0 and above [REPEAT_DEPTH_MAX]
    /// are refused.
    pub depth: usize,
    /// A repeat carries the OR of its items' flags; else 0.
    pub propagate_flags: bool,
    /// Items match only when their flags are equal too; else payloads alone decide.
    pub compare_flags: bool,
    /// A repeat carries no sequence, and is written with an empty payload.
    pub unit_payload: bool,
    /// An item read from damage ([EventItem::suspect]) is a gap ([RepeatFinder::push_gap]) and is in no repeat; else
    /// it is matched as any other.
    pub suspect_as_gap: bool,
    /// The most bytes the finder holds, see the [module docs](crate::repeating).
    pub history_bytes_max: usize,
}

impl RepeatOptions {
    /// Sequences of up to `depth` items, payloads alone compared, flags dropped, the sequence kept, suspect items
    /// matched, the default limit.
    pub fn new(depth: usize) -> Self {
        RepeatOptions {
            depth,
            propagate_flags: false,
            compare_flags: false,
            unit_payload: false,
            suspect_as_gap: false,
            history_bytes_max: REPEAT_HISTORY_BYTES_MAX_DEFAULT,
        }
    }
}

/// What ended a repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatEnd {
    /// The next item broke the sequence.
    Broken,
    /// The input ended ([RepeatFinder::finish]).
    Finished,
    /// A gap in the input ([RepeatFinder::push_gap], [RepeatOptions::suspect_as_gap]): it may go on after it.
    Gap,
    /// The finder reached [RepeatOptions::history_bytes_max]: the next repeat may go on with the same sequence.
    Limit,
    /// Not ended: the repeat open now ([RepeatFinder::peek]).
    Open,
}

/// One repeat found, as the item [write_repeats] writes for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    /// The earliest start of its items.
    pub start: i64,
    /// The latest end of its items.
    pub end: i64,
    /// The OR of its items' flags, see [RepeatOptions::propagate_flags].
    pub flags: u32,
    /// The payloads of the repeated sequence, in order; empty with [RepeatOptions::unit_payload].
    pub sequence: Vec<Vec<u8>>,
    /// Times the sequence came in a row, at least 2.
    pub cycles: u64,
    /// What ended it.
    pub ended: RepeatEnd,
}

impl Repeat {
    /// The payload [write_repeats] gives the repeat's item: its [RepeatedSequence](eventfull_core::RepeatedSequence),
    /// or nothing with [RepeatOptions::unit_payload].
    ///
    /// # Errors
    ///
    /// [StoreError::Encode] when the sequence does not encode.
    pub fn payload(&self, options: &RepeatOptions) -> Result<Vec<u8>, StoreError> {
        if options.unit_payload {
            return Ok(vec![]);
        }
        let seq = RepeatedSequenceOwned { cycles: self.cycles, sequence: self.sequence.clone() };
        seq.to_ww_bytes_owned().map_err(StoreError::Encode)
    }
}

/// One distinct payload held, with the flags that are part of its identity.
#[derive(Debug, Clone, Default)]
struct Slot {
    payload: Vec<u8>,
    flags: u32,
    hash: u64,
    refs: u32,
}

/// The distinct payloads the finder holds, each once, by id.
#[derive(Debug, Clone, Default)]
struct Payloads {
    slots: Vec<Slot>,
    free: Vec<u32>,
    by_hash: HashMap<u64, Vec<u32>>,
    spare: Vec<Vec<u8>>,
    /// Buffer capacity and overhead of the slots in use.
    bytes: usize,
}

impl Payloads {
    /// The id of `payload` with `flags`, held once more.
    fn intern(&mut self, payload: &[u8], flags: u32) -> u32 {
        let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one((payload, flags));
        let bucket = self.by_hash.entry(hash).or_default();
        for &id in bucket.iter() {
            if let Some(s) = self.slots.get_mut(id as usize)
                && s.flags == flags
                && s.payload == payload
            {
                s.refs += 1;
                return id;
            }
        }
        // a spare far larger than the payload would be counted at its capacity for as long as it is reused
        let mut buf = match self.spare.pop() {
            Some(b) if b.capacity() <= payload.len().saturating_mul(2).max(SPARE_FIT_BYTES) => b,
            _ => Vec::with_capacity(payload.len()),
        };
        buf.clear();
        buf.extend_from_slice(payload);
        self.bytes += buf.capacity() + SLOT_OVERHEAD_BYTES;
        let slot = Slot { payload: buf, flags, hash, refs: 1 };
        let id = match self.free.pop() {
            Some(id) => {
                if let Some(s) = self.slots.get_mut(id as usize) {
                    *s = slot;
                }
                id
            }
            None => {
                self.slots.push(slot);
                u32::try_from(self.slots.len() - 1).expect("fewer distinct payloads held than the items a window holds")
            }
        };
        bucket.push(id);
        id
    }

    fn retain(&mut self, id: u32) {
        if let Some(s) = self.slots.get_mut(id as usize) {
            s.refs += 1;
        }
    }

    fn release(&mut self, id: u32) {
        let Some(s) = self.slots.get_mut(id as usize) else { return };
        debug_assert!(s.refs > 0, "a payload released more often than held");
        s.refs -= 1;
        if s.refs > 0 {
            return;
        }
        let buf = std::mem::take(&mut s.payload);
        if let Some(bucket) = self.by_hash.get_mut(&s.hash) {
            bucket.retain(|i| *i != id);
            if bucket.is_empty() {
                self.by_hash.remove(&s.hash);
            }
        }
        self.bytes -= buf.capacity() + SLOT_OVERHEAD_BYTES;
        if buf.capacity() <= SPARE_CAPACITY_MAX && self.spare.len() < SPARES_MAX {
            self.spare.push(buf);
        }
        self.free.push(id);
    }

    fn get(&self, id: u32) -> &[u8] {
        self.slots.get(id as usize).map_or(&[], |s| s.payload.as_slice())
    }
}

/// An item of the window as the finder holds it.
#[derive(Debug, Clone, Copy)]
struct Meta {
    start: i64,
    end: i64,
    flags: u32,
    id: u32,
}

/// Start, end and flags of the window's first items, no longer held: all in the coming repeat.
#[derive(Debug, Clone, Copy, Default)]
struct Folded {
    count: u64,
    start: i64,
    end: i64,
    flags: u32,
}

/// Where one sequence length fails to match: item `i` differs from item `i - len`.
#[derive(Debug, Clone, Default)]
struct Misses {
    /// The first at or after the window's front plus the length: where a repeat from the front ends.
    first: Option<u64>,
    /// Later ones a front after the coming repeat needs, in order.
    later: VecDeque<u64>,
}

/// Repeats in items fed in order of start, one at a time: see the [module docs](crate::repeating).
#[derive(Debug, Clone)]
pub struct RepeatFinder {
    options: RepeatOptions,
    payloads: Payloads,
    /// Index of the window's first item, items counted from the first one pushed.
    front: u64,
    /// Index of the next item.
    next: u64,
    /// Payload ids of the window's first `depth` items.
    head: VecDeque<u32>,
    /// The window's items from `front + folded.count` on.
    metas: VecDeque<Meta>,
    folded: Folded,
    /// For each sequence length `i + 1`.
    misses: Vec<Misses>,
    /// Lengths whose [Misses::first] is known: all of them, and the repeat from the front is decided.
    dead: usize,
    later_count: usize,
    /// Items from the front surely in the coming repeat, and the sequence length whose repeats cover them.
    sure: (u64, usize),
    last_start: Option<i64>,
    limit_decisions: u64,
    /// Steps taken so far: see [Self::steps].
    steps: std::cell::Cell<u64>,
    found: VecDeque<Repeat>,
}

impl RepeatFinder {
    /// A finder with nothing fed.
    ///
    /// # Errors
    ///
    /// [RepeatRefused::DepthZero] and [RepeatRefused::DepthAboveMax].
    pub fn new(options: RepeatOptions) -> Result<Self, StoreError> {
        if options.depth == 0 {
            return Err(StoreError::Refused(Refused::Repeat(RepeatRefused::DepthZero)));
        }
        if options.depth > REPEAT_DEPTH_MAX {
            return Err(StoreError::Refused(Refused::Repeat(RepeatRefused::DepthAboveMax { max: REPEAT_DEPTH_MAX })));
        }
        Ok(RepeatFinder {
            options,
            payloads: Payloads::default(),
            front: 0,
            next: 0,
            head: VecDeque::new(),
            metas: VecDeque::new(),
            folded: Folded::default(),
            misses: vec![Misses::default(); options.depth],
            dead: 0,
            later_count: 0,
            sure: (0, 0),
            last_start: None,
            limit_decisions: 0,
            steps: std::cell::Cell::new(0),
            found: VecDeque::new(),
        })
    }

    /// Feed the next item; the repeats it ends are taken with [Self::drain].
    ///
    /// # Errors
    ///
    /// [RepeatRefused::OutOfOrder] for an item starting before the item before it; the finder is as before.
    pub fn push(&mut self, item: &EventItem) -> Result<(), StoreError> {
        if let Some(after) = self.last_start
            && item.start < after
        {
            return Err(StoreError::Refused(Refused::Repeat(RepeatRefused::OutOfOrder { start: item.start, after })));
        }
        self.last_start = Some(item.start);
        if item.suspect && self.options.suspect_as_gap {
            self.push_gap();
            return Ok(());
        }
        let flags = if self.options.compare_flags { item.flags } else { 0 };
        let id = self.payloads.intern(&item.payload, flags);
        let k = self.next;
        let len = k - self.front;
        let floor = self.front + self.sure.0.max(1);
        self.step((self.options.depth as u64).min(len));
        for p in 1..=(self.options.depth as u64).min(len) {
            if self.id_at(k - p) != id {
                self.miss(p, k, floor);
            }
        }
        if (len as usize) < self.options.depth {
            self.head.push_back(id);
            self.payloads.retain(id);
        }
        self.metas.push_back(Meta { start: item.start, end: item.end, flags: item.flags, id });
        self.next += 1;
        self.update_sure();
        while self.dead == self.options.depth && self.front < self.next {
            self.decide(RepeatEnd::Broken);
        }
        while self.held_bytes() > self.options.history_bytes_max && self.front < self.next {
            self.limit_decisions += 1;
            self.decide(RepeatEnd::Limit);
        }
        Ok(())
    }

    /// A gap in the input: the items held are decided as at the end, and no repeat goes across it.
    pub fn push_gap(&mut self) {
        while self.front < self.next {
            self.decide(RepeatEnd::Gap);
        }
    }

    /// The repeats found so far and not yet taken, in order.
    pub fn drain(&mut self) -> std::collections::vec_deque::Drain<'_, Repeat> {
        self.found.drain(..)
    }

    /// The repeat open at the window's front: what the next repeat would be if the input ended now.
    pub fn peek(&self) -> Option<Repeat> {
        let (covered, len) = self.best();
        (covered > 0).then(|| self.repeat_of(covered, len, RepeatEnd::Open))
    }

    /// End the input: every repeat not yet taken, the ones the last items hold included.
    pub fn finish(mut self) -> Vec<Repeat> {
        while self.front < self.next {
            self.decide(RepeatEnd::Finished);
        }
        self.found.into()
    }

    /// Bytes held now: distinct payloads, with their buffers' capacity, and the records of items, at most
    /// [RepeatOptions::history_bytes_max]. Fixed state of the depth's size and at most 64 freed buffers of at most
    /// 4 KiB kept for reuse are not counted.
    pub fn held_bytes(&self) -> usize {
        self.payloads.bytes
            + self.head.len() * size_of::<u32>()
            + self.metas.len() * size_of::<Meta>()
            + self.later_count * size_of::<u64>()
    }

    /// Item records held now: the items of the window not folded into the coming repeat.
    pub fn held_items(&self) -> usize {
        self.metas.len()
    }

    /// Decisions taken early for [RepeatOptions::history_bytes_max] so far.
    pub fn limit_decisions(&self) -> u64 {
        self.limit_decisions
    }

    /// The work done so far, in steps: each payload compared, each sequence length looked at and each miss dropped.
    /// Passing over an item takes O(depth) steps, so a test bounds the work by this count, not by the clock.
    pub fn steps(&self) -> u64 {
        self.steps.get()
    }

    fn step(&self, n: u64) {
        self.steps.set(self.steps.get() + n);
    }

    /// The payload id of the window's item `at`.
    fn id_at(&self, at: u64) -> u32 {
        let off = at - self.front;
        let get = |q: &VecDeque<u32>, i: u64| q.get(i as usize).copied();
        let id = if off < self.head.len() as u64 {
            get(&self.head, off)
        } else if off >= self.folded.count {
            self.metas.get((off - self.folded.count) as usize).map(|m| m.id)
        } else {
            // a folded item follows the sequence of the repeat it is folded into
            get(&self.head, off % self.sure.1 as u64)
        };
        id.expect("a window item is held, in the head, after the folded ones or as a repeat of the head")
    }

    /// Item `k` does not match the one `len` before it.
    fn miss(&mut self, len: u64, k: u64, floor: u64) {
        let Some(m) = self.misses.get_mut(len as usize - 1) else { return };
        if m.first.is_none() {
            m.first = Some(k);
            self.dead += 1;
        } else if k >= floor + len {
            m.later.push_back(k);
            self.later_count += 1;
        }
    }

    /// The most items a repeat from the front covers, and its sequence length, with the input ending now; (0, 0)
    /// for none.
    fn best(&self) -> (u64, usize) {
        let mut best = (0, 0);
        let started = (self.options.depth as u64).min(self.next - self.front);
        self.step(started);
        for (i, m) in self.misses.iter().take(started as usize).enumerate() {
            let len = i as u64 + 1;
            let along = m.first.unwrap_or(self.next) - (self.front + len);
            if along >= len {
                let covered = (len + along) / len * len;
                if covered > best.0 {
                    best = (covered, i + 1);
                }
            }
        }
        best
    }

    /// Take what is now sure about the coming repeat: drop the misses no front needs, fold the items surely in it.
    fn update_sure(&mut self) {
        let best = self.best();
        if best.0 <= self.sure.0 {
            return;
        }
        self.sure = best;
        // misses before `floor` are kept only from a front of `front + 1` on, which keeps none
        let floor = self.front + self.sure.0;
        if self.sure.0 > 1 {
            self.step(self.misses.len() as u64);
            for (i, m) in self.misses.iter_mut().enumerate() {
                while m.later.front().is_some_and(|k| *k < floor + i as u64 + 1) {
                    m.later.pop_front();
                    self.later_count -= 1;
                    self.steps.set(self.steps.get() + 1);
                }
            }
        }
        while self.folded.count < self.sure.0 {
            let Some(m) = self.metas.pop_front() else { break };
            let f = &mut self.folded;
            if f.count == 0 {
                (f.start, f.end, f.flags) = (m.start, m.end, m.flags);
            } else {
                (f.start, f.end, f.flags) = (f.start.min(m.start), f.end.max(m.end), f.flags | m.flags);
            }
            f.count += 1;
            self.payloads.release(m.id);
        }
    }

    /// The repeat of the window's first `covered` items, of sequences of `len`.
    fn repeat_of(&self, covered: u64, len: usize, ended: RepeatEnd) -> Repeat {
        let f = self.folded;
        let held = self.metas.iter().take((covered - f.count) as usize);
        let (mut start, mut end, mut flags) = if f.count > 0 {
            (f.start, f.end, f.flags)
        } else {
            (i64::MAX, i64::MIN, 0)
        };
        for m in held {
            (start, end, flags) = (start.min(m.start), end.max(m.end), flags | m.flags);
        }
        let sequence = if self.options.unit_payload {
            vec![]
        } else {
            self.head.iter().take(len).map(|id| self.payloads.get(*id).to_vec()).collect()
        };
        Repeat {
            start,
            end,
            flags: if self.options.propagate_flags { flags } else { 0 },
            sequence,
            cycles: covered / len as u64,
            ended,
        }
    }

    /// Take the repeat at the window's front, as if the input ended now, or pass over its first item.
    fn decide(&mut self, ended: RepeatEnd) {
        let (covered, len) = self.best();
        if covered == 0 {
            if let Some(m) = self.metas.pop_front() {
                self.payloads.release(m.id);
            }
            if let Some(id) = self.head.pop_front() {
                self.payloads.release(id);
            }
            self.front += 1;
        } else {
            let r = self.repeat_of(covered, len, ended);
            self.found.push_back(r);
            for _ in 0..covered - self.folded.count {
                if let Some(m) = self.metas.pop_front() {
                    self.payloads.release(m.id);
                }
            }
            for id in self.head.drain(..) {
                self.payloads.release(id);
            }
            self.front += covered;
            self.folded = Folded::default();
        }
        // the head is the first `depth` items of the new window
        let want = (self.next - self.front).min(self.options.depth as u64) as usize;
        while self.head.len() < want {
            let Some(m) = self.metas.get(self.head.len()) else { break };
            self.head.push_back(m.id);
            self.payloads.retain(m.id);
        }
        self.dead = 0;
        self.step(self.misses.len() as u64);
        for (i, m) in self.misses.iter_mut().enumerate() {
            let from = self.front + i as u64 + 1;
            if m.first.is_some_and(|k| k < from) {
                m.first = None;
                while let Some(k) = m.later.pop_front() {
                    self.later_count -= 1;
                    self.steps.set(self.steps.get() + 1);
                    if k >= from {
                        m.first = Some(k);
                        break;
                    }
                }
            }
            if m.first.is_some() {
                self.dead += 1;
            }
        }
        self.sure = (0, 0);
        self.update_sure();
    }
}

/// The repeats in `items`, which come in order of start as a read of a track returns them: one [RepeatFinder] fed
/// every item, then finished.
///
/// # Errors
///
/// What [RepeatFinder::new] and [RepeatFinder::push] refuse.
pub fn find_repeats<'a>(items: impl IntoIterator<Item = &'a EventItem>, options: &RepeatOptions) -> Result<Vec<Repeat>, StoreError> {
    let mut finder = RepeatFinder::new(*options)?;
    for item in items {
        finder.push(item)?;
    }
    Ok(finder.finish())
}

/// Push the repeats in `items` to `out` as they are found, in order, each with [Repeat::payload]; returns how many.
///
/// # Errors
///
/// [RepeatRefused::Output], before any push, for an `out` of instants, or without flags when
/// [RepeatOptions::propagate_flags] asks for them; what [RepeatFinder::new] and [RepeatFinder::push] refuse and what
/// [EventsWriter::push] refuses, with the repeats before it pushed.
pub fn write_repeats<'a>(
    items: impl IntoIterator<Item = &'a EventItem>,
    options: &RepeatOptions,
    out: &mut EventsWriter,
) -> Result<usize, StoreError> {
    let kind = out.kind();
    let refuse = |why| Err(StoreError::Refused(Refused::Repeat(RepeatRefused::Output { track: out.number(), why })));
    if kind.ends == Ends::Instants {
        return refuse(ItemRule::SpanOnInstants);
    }
    if options.propagate_flags && !kind.flags {
        return refuse(ItemRule::FlagsWithout);
    }
    let mut finder = RepeatFinder::new(*options)?;
    let mut written = 0;
    let mut put = |r: Repeat| -> Result<(), StoreError> {
        out.push(Tick(r.start), Tick(r.end), r.flags, &r.payload(options)?)?;
        written += 1;
        Ok(())
    };
    for item in items {
        finder.push(item)?;
        for r in finder.drain() {
            put(r)?;
        }
    }
    for r in finder.finish() {
        put(r)?;
    }
    Ok(written)
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn item(i: u64, payload: Vec<u8>) -> EventItem {
        EventItem {
            ordinal: i,
            start: i as i64,
            end: i as i64,
            flags: 0,
            payload,
            suspect: false,
        }
    }

    /// Instants at ticks 0, 1, 2, ... with one-byte payloads and no flags.
    fn items(payloads: &[u8]) -> Vec<EventItem> {
        flagged(payloads, &vec![0; payloads.len()])
    }

    fn flagged(payloads: &[u8], flags: &[u32]) -> Vec<EventItem> {
        (0..payloads.len())
            .map(|i| EventItem { flags: flags[i], ..item(i as u64, vec![payloads[i]]) })
            .collect()
    }

    /// Instants with 100-byte payloads of `i % period`.
    fn wide(n: u64, period: u64) -> Vec<EventItem> {
        (0..n).map(|i| item(i, vec![(i % period) as u8; 100])).collect()
    }

    fn opts(depth: usize) -> RepeatOptions {
        RepeatOptions { unit_payload: true, ..RepeatOptions::new(depth) }
    }

    fn found(items: &[EventItem], options: &RepeatOptions) -> Vec<Repeat> {
        find_repeats(items, options).expect("depth above 0, items in order")
    }

    fn spans(found: &[Repeat]) -> Vec<(i64, i64)> {
        found.iter().map(|r| (r.start, r.end)).collect()
    }

    fn find(payloads: &[u8], depth: usize) -> Vec<(i64, i64)> {
        spans(&found(&items(payloads), &opts(depth)))
    }

    fn refused(r: Result<impl std::fmt::Debug, StoreError>) -> RepeatRefused {
        match r {
            Err(StoreError::Refused(Refused::Repeat(why))) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    // Ported from the removed legacy engine's repeating-sequence tests.

    #[test]
    fn repeat_nothing_in_distinct_or_empty() {
        assert_eq!(find(&[1, 2, 3, 4], 2), vec![]);
        assert_eq!(find(&[], 2), vec![]);
    }

    #[test]
    fn repeat_starts_from_match_ends_on_match() {
        assert_eq!(find(&[1, 1, 1, 1, 2, 1, 2, 1], 2), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn repeat_starts_from_match() {
        assert_eq!(find(&[1, 1, 1, 1, 2, 1, 2, 1, 3], 2), vec![(0, 3), (4, 7)]);
    }

    #[test]
    fn repeat_the_only_sequence() {
        assert_eq!(find(&[1, 1, 1, 1], 2), vec![(0, 3)]);
    }

    #[test]
    fn repeat_incomplete() {
        assert_eq!(find(&[7, 6, 5, 1, 2, 1, 7, 6], 2), vec![]);
    }

    #[test]
    fn repeat_bait() {
        assert_eq!(find(&[7, 6, 5, 1, 2, 1, 3, 1, 3, 7, 6], 2), vec![(5, 8)]);
    }

    /// R7: the example of the docs.
    #[test]
    fn repeat_doc_example() {
        assert_eq!(find(&[0, 1, 2, 3, 1, 2, 1, 2, 1, 2, 3, 3, 3, 1, 2], 2), vec![(4, 9), (10, 12)]);
    }

    // Defects of the legacy code, R1 to R10 of the design, and of the review, B1 to B8.

    /// R1: no repeat without two whole cycles.
    #[test]
    fn repeat_no_false_repeat_without_a_full_cycle() {
        assert_eq!(find(&[1, 2, 2, 1, 3], 2), vec![(1, 2)]);
        assert_eq!(find(&[1, 2, 3, 1, 2], 3), vec![]);
    }

    /// R10: depth 0 and a depth above the maximum refused with a typed error.
    #[test]
    fn repeat_depth_0_refused() {
        assert_eq!(refused(find_repeats(&items(&[1, 1, 1]), &opts(0))), RepeatRefused::DepthZero);
        assert_eq!(
            refused(RepeatFinder::new(opts(REPEAT_DEPTH_MAX + 1))),
            RepeatRefused::DepthAboveMax { max: REPEAT_DEPTH_MAX }
        );
        assert_eq!(find(&[1, 1, 1], REPEAT_DEPTH_MAX), vec![(0, 2)]);
    }

    /// R2, R10: depth 1 finds two equal items, at the end too.
    #[test]
    fn repeat_depth_1_finds_a_pair() {
        assert_eq!(find(&[1, 1], 1), vec![(0, 1)]);
        assert_eq!(find(&[5, 1, 1], 1), vec![(1, 2)]);
        assert_eq!(find(&[1, 1, 2, 2], 1), vec![(0, 1), (2, 3)]);
        assert_eq!(find(&[1, 2, 1, 2], 1), vec![], "depth 1 looks for one item only");
    }

    /// R2: a pair at the end after an earlier repeat.
    #[test]
    fn repeat_pair_at_the_end() {
        assert_eq!(find(&[1, 2, 1, 2, 3, 3], 2), vec![(0, 3), (4, 5)]);
        assert_eq!(find(&[1, 1, 2, 2], 2), vec![(0, 1), (2, 3)]);
    }

    /// R3: every length up to depth is looked for.
    #[test]
    fn repeat_shorter_than_depth_at_the_end() {
        assert_eq!(find(&[9, 1, 2, 1, 2], 3), vec![(1, 4)]);
        assert_eq!(find(&[9, 4, 4, 4], 5), vec![(1, 3)]);
    }

    #[test]
    fn repeat_longest_stretch_wins() {
        assert_eq!(find(&[1, 1, 2, 1, 1, 2, 1, 1, 2], 3), vec![(0, 8)]);
    }

    /// The search is greedy from the left, as the module docs say: `(1)` twice, then `(2 1)` twice, the last `2`
    /// left out, though `1` then `(1 2)` three times would cover every item.
    #[test]
    fn repeat_greedy_from_the_left() {
        assert_eq!(find(&[1, 1, 2, 1, 2], 2), vec![(0, 1)]);
        assert_eq!(find(&[1, 1, 2, 1, 2, 1, 2], 2), vec![(0, 1), (2, 5)]);
    }

    /// R4: a broken match keeps its items for the next search.
    #[test]
    fn repeat_ends_on_a_whole_sequence() {
        // the trailing 1 of (1, 2) (1, 2) 1 starts the next stretch
        assert_eq!(find(&[1, 2, 1, 2, 1, 1, 1], 2), vec![(0, 3), (4, 6)]);
    }

    /// A repeat as (start, end, its sequence's one-byte payloads, cycles).
    type Want<'a> = (i64, i64, &'a [u8], u64);

    /// The reviewer's probe cases, with what the definition gives.
    #[test]
    fn repeat_probe_cases() {
        let cases: &[(&[u8], usize, &[Want])] = &[
            (&[1, 1], 2, &[(0, 1, &[1], 2)]),
            (&[1, 1, 1], 3, &[(0, 2, &[1], 3)]),
            (&[9, 1, 2, 1, 2], 4, &[(1, 4, &[1, 2], 2)]),
            (&[5, 5, 5, 5], 4, &[(0, 3, &[5], 4)]),
            (&[1, 2, 1, 2, 1, 2, 1, 2], 4, &[(0, 7, &[1, 2], 4)]),
            (&[1, 2, 1, 2, 1], 2, &[(0, 3, &[1, 2], 2)]),
            (&[1, 2, 3, 1, 2, 3, 3, 3, 3, 3], 3, &[(0, 5, &[1, 2, 3], 2), (6, 9, &[3], 4)]),
            (&[0, 1, 0, 1, 1, 0, 1, 0, 1, 1], 5, &[(0, 9, &[0, 1, 0, 1, 1], 2)]),
        ];
        for (payloads, depth, want) in cases {
            let got: Vec<_> = found(&items(payloads), &RepeatOptions::new(*depth))
                .into_iter()
                .map(|r| (r.start, r.end, r.sequence.concat(), r.cycles))
                .collect();
            let want: Vec<_> = want.iter().map(|(a, b, s, c)| (*a, *b, s.to_vec(), *c)).collect();
            assert_eq!(got, want, "{payloads:?} at depth {depth}");
        }
    }

    /// R5: a repeat carries its whole sequence and its count of cycles.
    #[test]
    fn repeat_carries_the_sequence_and_cycles() {
        let o = RepeatOptions::new(3);
        let want = Repeat {
            start: 1,
            end: 6,
            flags: 0,
            sequence: vec![vec![1], vec![2]],
            cycles: 3,
            ended: RepeatEnd::Broken,
        };
        assert_eq!(found(&items(&[0, 1, 2, 1, 2, 1, 2, 3]), &o), vec![want]);
        assert_eq!(found(&items(&[1, 2, 1, 2]), &opts(2))[0].sequence, Vec::<Vec<u8>>::new(), "unit payload");
    }

    /// R5: the written payload decodes back to the sequence and count; a unit payload is empty.
    #[test]
    fn repeat_payload_decodes_to_the_sequence() {
        let o = RepeatOptions::new(2);
        let r = &found(&items(&[7, 8, 7, 8, 7, 8]), &o)[0];
        let back = RepeatedSequenceOwned::from_ww_bytes_owned(&r.payload(&o).expect("encodes")).expect("decodes");
        assert_eq!(back, RepeatedSequenceOwned { cycles: 3, sequence: vec![vec![7], vec![8]] });
        assert_eq!(r.payload(&opts(2)).expect("unit"), Vec::<u8>::new());
    }

    /// CORE-15, R10: flags out of the key by default, in it when asked.
    #[test]
    fn repeat_flags_in_or_out_of_the_key() {
        let it = flagged(&[1, 1, 1, 1], &[0, 0, 4, 4]);
        assert_eq!(spans(&found(&it, &opts(1))), vec![(0, 3)], "flags out of the key");
        let o = RepeatOptions { compare_flags: true, ..opts(1) };
        assert_eq!(spans(&found(&it, &o)), vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn repeat_flags_propagated_when_asked() {
        let it = flagged(&[1, 1, 1, 1, 2], &[1, 0, 2, 0, 8]);
        let o = RepeatOptions { propagate_flags: true, ..opts(1) };
        assert_eq!(found(&it, &o)[0].flags, 3);
        assert_eq!(found(&it, &opts(1))[0].flags, 0);
    }

    /// R6: the end is the latest end of the items.
    #[test]
    fn repeat_spans_end_at_the_latest_end() {
        let mut it = items(&[1, 1, 1]);
        it[0].end = 10;
        it[1].end = 4;
        it[2].end = 5;
        assert_eq!(spans(&found(&it, &opts(1))), vec![(0, 10)]);
    }

    /// R10: spans that overlap each other and the next repeat's items.
    #[test]
    fn repeat_overlapping_spans() {
        let mut it = items(&[1, 2, 1, 2, 3, 3]);
        for (i, e) in [50, 3, 4, 20, 30, 6].iter().enumerate() {
            it[i].end = *e;
        }
        it[1].start = 0;
        assert_eq!(spans(&found(&it, &opts(2))), vec![(0, 50), (4, 30)]);
    }

    /// B7: an item starting before the one before it is refused, and the finder goes on as before.
    #[test]
    fn repeat_out_of_order_refused() {
        let mut it = items(&[1, 1, 2, 2]);
        it[2].start = -5;
        assert_eq!(refused(find_repeats(&it, &opts(1))), RepeatRefused::OutOfOrder { start: -5, after: 1 });
        let mut f = RepeatFinder::new(opts(1)).expect("depth above 0");
        for i in [&it[0], &it[1]] {
            f.push(i).expect("in order");
        }
        assert!(f.push(&it[2]).is_err());
        f.push(&it[3]).expect("after the item before it");
        assert_eq!(spans(&f.finish()), vec![(0, 1)]);
    }

    /// B4: a gap ends the open repeat, and no repeat goes across it.
    #[test]
    fn repeat_gap_ends_the_open_repeat() {
        let it = items(&[1, 1, 1, 1, 1]);
        let mut f = RepeatFinder::new(opts(1)).expect("depth above 0");
        for i in &it[..3] {
            f.push(i).expect("in order");
        }
        f.push_gap();
        for i in &it[3..] {
            f.push(i).expect("in order");
        }
        let got: Vec<_> = f.finish().into_iter().map(|r| (r.start, r.end, r.cycles, r.ended)).collect();
        assert_eq!(got, vec![(0, 2, 3, RepeatEnd::Gap), (3, 4, 2, RepeatEnd::Finished)]);
    }

    /// B4: a suspect item is a gap when asked, else matched as any other.
    #[test]
    fn repeat_suspect_item_as_a_gap() {
        let mut it = items(&[1, 1, 1, 1]);
        it[2].suspect = true;
        assert_eq!(find(&[1, 1, 1, 1], 1), vec![(0, 3)]);
        assert_eq!(spans(&found(&it, &opts(1))), vec![(0, 3)], "suspect matched");
        let o = RepeatOptions { suspect_as_gap: true, ..opts(1) };
        let got: Vec<_> = found(&it, &o).into_iter().map(|r| (r.start, r.end, r.ended)).collect();
        assert_eq!(got, vec![(0, 1, RepeatEnd::Gap)]);
    }

    /// B1: a repeat that fits the limit is not cut, whatever the depth.
    #[test]
    fn repeat_limit_holds_a_repeat_that_fits() {
        let o = |max| RepeatOptions { history_bytes_max: max, ..RepeatOptions::new(8) };
        let r = found(&wide(40, 1), &o(1000));
        assert_eq!((spans(&r), r[0].ended), (vec![(0, 39)], RepeatEnd::Finished));
        assert_eq!(spans(&found(&wide(10, 2), &o(450))), vec![(0, 9)]);
    }

    /// B1: a decision the limit forces marks its repeat and is counted.
    #[test]
    fn repeat_limit_decisions_are_marked_and_counted() {
        // 1 1 1 1, then distinct items that longer sequences may still repeat: the window holds them all
        let mut it = wide(4, 1);
        it.extend((4..12).map(|i| item(i, vec![i as u8; 100])));
        let o = RepeatOptions { history_bytes_max: 600, ..RepeatOptions::new(8) };
        let mut f = RepeatFinder::new(o).expect("depth above 0");
        for i in &it {
            f.push(i).expect("in order");
            assert!(f.held_bytes() <= 600, "{} bytes", f.held_bytes());
        }
        assert!(f.limit_decisions() > 0);
        let got: Vec<_> = f.finish().into_iter().map(|r| (r.start, r.end, r.ended)).collect();
        assert_eq!(got, vec![(0, 3, RepeatEnd::Limit)]);
        assert_eq!(spans(&found(&it, &RepeatOptions::new(8))), vec![(0, 3)], "the same repeat without the limit");
    }

    /// A spare buffer from one large payload is not reused for small ones: it would be counted at its capacity.
    #[test]
    fn repeat_large_spare_is_not_reused_for_small_payloads() {
        let mut items = vec![item(0, vec![7; 4000])];
        items.extend((1..30u64).map(|i| item(i, vec![(i % 2) as u8])));
        let o = RepeatOptions { history_bytes_max: 600, ..RepeatOptions::new(2) };
        let mut f = RepeatFinder::new(o).expect("depth above 0");
        let mut got = Vec::new();
        for it in &items {
            f.push(it).expect("in order");
            got.extend(f.drain());
        }
        let limit_decisions = f.limit_decisions();
        got.extend(f.finish());
        let got: Vec<_> = got.into_iter().map(|r| (r.start, r.end, r.sequence.concat(), r.cycles)).collect();
        assert_eq!(got, vec![(1, 28, vec![1, 0], 14)]);
        assert_eq!(limit_decisions, 1, "only the large item passes the limit");
    }

    /// At the deepest search, random input stays within the default limit: no repeat is cut for memory.
    #[test]
    fn repeat_deepest_search_on_random_input_stays_in_the_default_limit() {
        let mut f = RepeatFinder::new(RepeatOptions::new(REPEAT_DEPTH_MAX)).expect("depth above 0");
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let (mut held_max, mut repeats) = (0, 0);
        for i in 0..50_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            f.push(&item(i, vec![(x % 4) as u8])).expect("in order");
            repeats += f.drain().count();
            held_max = held_max.max(f.held_bytes());
        }
        assert_eq!(f.limit_decisions(), 0, "held at most {held_max} bytes");
        assert!(repeats > 0, "random input over 4 symbols holds repeats");
        assert!(held_max <= REPEAT_HISTORY_BYTES_MAX_DEFAULT / 2, "{held_max} bytes");
    }

    /// B6: what the finder holds counts buffers, and a long payload's buffer is not kept for short ones.
    #[test]
    fn repeat_held_bytes_count_buffers() {
        let mut f = RepeatFinder::new(RepeatOptions::new(2)).expect("depth above 0");
        f.push(&item(0, vec![0; 1 << 19])).expect("in order");
        assert!(f.held_bytes() >= 1 << 19, "{} bytes", f.held_bytes());
        for i in 1..10u8 {
            f.push(&item(i.into(), vec![i])).expect("in order");
        }
        assert!(f.held_bytes() > 0 && f.held_bytes() < 1024, "{} bytes", f.held_bytes());
        assert!(f.payloads.spare.iter().all(|b| b.capacity() <= SPARE_CAPACITY_MAX));
    }

    /// The stretches by definition: from the first item not yet in a stretch, each period's count of whole repeats
    /// compared as slices; the most items wins, the shortest period on a tie. As (first, last, period).
    fn model(keys: &[(u8, u32)], depth: usize) -> Vec<(usize, usize, usize)> {
        let mut out = vec![];
        let mut i = 0;
        while i < keys.len() {
            let mut best = (0, 0);
            for p in 1..=depth {
                let rest = &keys[i..];
                let Some(first) = rest.get(..p) else { break };
                let count = rest.chunks_exact(p).take_while(|c| *c == first).count();
                if count >= 2 && count * p > best.0 {
                    best = (count * p, p);
                }
            }
            if best.0 == 0 {
                i += 1;
            } else {
                out.push((i, i + best.0 - 1, best.1));
                i += best.0;
            }
        }
        out
    }

    /// A repeat without what ended it.
    fn plain(r: &Repeat) -> (i64, i64, u32, Vec<Vec<u8>>, u64) {
        (r.start, r.end, r.flags, r.sequence.clone(), r.cycles)
    }

    proptest! {
        /// R3, R8: the finder equals the model.
        #[test]
        fn repeat_matches_the_model(
            keys in proptest::collection::vec((0u8..3, 0u32..2), 0..60),
            depth in 1usize..5,
            compare_flags: bool,
        ) {
            let payloads: Vec<u8> = keys.iter().map(|k| k.0).collect();
            let flags: Vec<u32> = keys.iter().map(|k| k.1).collect();
            let o = RepeatOptions { propagate_flags: true, compare_flags, ..RepeatOptions::new(depth) };
            let one: Vec<_> = found(&flagged(&payloads, &flags), &o).iter().map(plain).collect();
            let keyed: Vec<(u8, u32)> = keys.iter().map(|&(p, f)| (p, if compare_flags { f } else { 0 })).collect();
            let want: Vec<_> = model(&keyed, depth)
                .into_iter()
                .map(|(a, b, p)| {
                    let flags = flags[a..=b].iter().fold(0, |x, f| x | f);
                    let sequence = payloads[a..a + p].iter().map(|x| vec![*x]).collect();
                    (a as i64, b as i64, flags, sequence, ((b + 1 - a) / p) as u64)
                })
                .collect();
            prop_assert_eq!(one, want);
        }

        /// B3, R8: at every item, what was taken and a finish of a clone equal one pass over the items so far; the
        /// open repeat is the one that finish gives first, and peeking changes nothing.
        #[test]
        fn repeat_any_cut_equals_one_pass(
            keys in proptest::collection::vec((0u8..3, 0u32..2), 0..40),
            depth in 1usize..5,
            compare_flags: bool,
        ) {
            let payloads: Vec<u8> = keys.iter().map(|k| k.0).collect();
            let flags: Vec<u32> = keys.iter().map(|k| k.1).collect();
            let it = flagged(&payloads, &flags);
            let o = RepeatOptions { propagate_flags: true, compare_flags, ..RepeatOptions::new(depth) };
            let mut finder = RepeatFinder::new(o).expect("depth above 0");
            let mut taken = vec![];
            for (i, item) in it.iter().enumerate() {
                finder.push(item).expect("in order");
                taken.extend(finder.drain());
                let rest = finder.clone().finish();
                let open = finder.peek();
                if let (Some(open), Some(first)) = (&open, rest.first()) {
                    prop_assert_eq!(plain(open), plain(first));
                }
                prop_assert!(open.is_none() || !rest.is_empty());
                let mut so_far = taken.clone();
                so_far.extend(rest);
                prop_assert_eq!(&so_far, &found(&it[..=i], &o));
            }
            taken.extend(finder.finish());
            prop_assert_eq!(&taken, &found(&it, &o));
        }

        /// R9: under any limit the finder holds no more, and every repeat it gives is one.
        #[test]
        fn repeat_within_a_small_limit_gives_true_repeats(
            keys in proptest::collection::vec((0u8..3, 1usize..6), 0..80),
            depth in 1usize..5,
            history_bytes_max in 0usize..400,
        ) {
            let it: Vec<EventItem> = keys.iter().enumerate().map(|(i, &(p, n))| item(i as u64, vec![p; n])).collect();
            let o = RepeatOptions { history_bytes_max, ..RepeatOptions::new(depth) };
            let mut finder = RepeatFinder::new(o).expect("depth above 0");
            let mut out = vec![];
            for item in &it {
                finder.push(item).expect("in order");
                prop_assert!(finder.held_bytes() <= history_bytes_max, "{} bytes", finder.held_bytes());
                out.extend(finder.drain());
            }
            out.extend(finder.finish());
            let mut after = 0;
            for r in &out {
                prop_assert!(r.start >= after, "in order, apart");
                let (a, b) = (r.start as usize, r.end as usize);
                let n = r.sequence.len();
                prop_assert!(r.cycles >= 2 && (1..=depth).contains(&n));
                prop_assert_eq!(b + 1 - a, n * r.cycles as usize);
                for (k, item) in it[a..=b].iter().enumerate() {
                    prop_assert_eq!(&item.payload, &r.sequence[k % n]);
                }
                after = r.end + 1;
            }
        }
    }

    /// R9: a repeat of 10 M items stays within a few records held and takes O(depth) steps an item; its time is the
    /// bench's (`eventfull_benchmarks repeating`).
    #[test]
    fn repeat_ten_million_items_held_bounded() {
        let o = RepeatOptions { propagate_flags: true, ..RepeatOptions::new(4) };
        let mut finder = RepeatFinder::new(o).expect("depth above 0");
        let mut it = item(0, vec![0; 8]);
        let (mut bytes_max, mut items_max) = (0, 0);
        let n: i64 = 9_999_999;
        for i in 0..n {
            (it.start, it.end, it.flags) = (i, i + 2, u32::from(i == 5_000_000));
            it.payload[0] = (i % 3) as u8;
            finder.push(&it).expect("in order");
            bytes_max = bytes_max.max(finder.held_bytes());
            items_max = items_max.max(finder.held_items());
        }
        let steps = finder.steps();
        let out = finder.finish();
        let sequence = (0..3).map(|b| vec![b, 0, 0, 0, 0, 0, 0, 0]).collect();
        let want = Repeat {
            start: 0,
            end: n + 1,
            flags: 1,
            sequence,
            cycles: 3_333_333,
            ended: RepeatEnd::Finished,
        };
        assert_eq!(out, vec![want]);
        assert!(items_max <= 8, "{items_max} records held");
        assert!(bytes_max <= 512, "{bytes_max} bytes held");
        // 10.3 steps an item at depth 4
        assert!(steps <= 8 * 4 * n as u64, "{steps} steps for {n} items at depth 4");
    }

    /// B2: passing over items costs O(depth) each, not O(depth squared): 10 M random items at depth 64, counted in
    /// the finder's steps; its time is the bench's (`eventfull_benchmarks repeating`).
    #[test]
    fn repeat_depth_64_on_10m_random_items_takes_depth_steps_an_item() {
        let mut finder = RepeatFinder::new(RepeatOptions::new(64)).expect("depth above 0");
        let mut it = item(0, vec![0; 8]);
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut repeats = 0;
        for i in 0..10_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (it.start, it.end) = (i, i);
            it.payload[0] = (x % 256) as u8;
            finder.push(&it).expect("in order");
            repeats += finder.drain().count();
        }
        let steps = finder.steps();
        repeats += finder.finish().len();
        assert!(repeats > 10_000, "pairs of equal bytes repeat: {repeats}");
        // 382 steps an item at depth 64; O(depth squared) would take thousands
        assert!(steps <= 8 * 64 * 10_000_000, "{steps} steps for 10 M items at depth 64");
    }

    #[test]
    fn repeat_finds_a_planted_sequence_in_bursty_traffic() {
        // a periodic three-frame exchange planted at known places in otherwise distinct frames, at datagen's ticks
        let w = eventfull_datagen::bursty(2000, 17);
        let planted = [(100usize, 5usize), (900, 2), (1500, 40)];
        let mut payloads: Vec<Vec<u8>> = (0..w.starts.len()).map(|i| (i as u32).to_le_bytes().to_vec()).collect();
        for &(at, times) in &planted {
            for k in 0..times * 3 {
                payloads[at + k] = vec![0xa0 + (k % 3) as u8];
            }
        }
        let it: Vec<EventItem> = w
            .starts
            .iter()
            .zip(payloads)
            .enumerate()
            .map(|(i, (s, payload))| EventItem { start: *s, end: *s, ..item(i as u64, payload) })
            .collect();
        let want: Vec<_> = planted
            .iter()
            .map(|&(at, times)| {
                let sequence = vec![vec![0xa0], vec![0xa1], vec![0xa2]];
                (w.starts[at], w.starts[at + times * 3 - 1], 0, sequence, times as u64)
            })
            .collect();
        assert_eq!(found(&it, &RepeatOptions::new(4)).iter().map(plain).collect::<Vec<_>>(), want);
    }
}
