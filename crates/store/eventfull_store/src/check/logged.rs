//! Items a live log holds that no read shows, though their numbers are taken (CORE-249).
//!
//! A program with the faults of CORE-249 recovered runs without some of their logged items, and gave the numbers of these
//! to others. The items are still in the log. [LoggedItems] takes the blocks of a file in file order and holds each chunk
//! against the log: a chunk of a track that logs has the oldest of the items logged before it, by start, as many as it
//! holds past those of the chunks before. So the items under its numbers are known, and it must hold each of them, by
//! start and bytes. A mark that gives numbers anew is held against the log the same way: a writer that goes on logs the
//! items in no chunk again right after it, or seals them.
//!
//! What it says rests on the log alone. A file from which the log's blocks are gone, or in which one doesn't read, gives
//! nothing. Items in no chunk whose numbers nobody took are not lost: a reader shows them. It keeps at most the items a
//! reader keeps of each log ([LOG_ITEMS_MAX], [LOG_BYTES_MAX]) and one chunk, however long the log is.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{LiveLogMark, RunId, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::index::IndexEntry;
use ww_tape::{Block, BlockKind, DescribeOwned, EventsDef, OwnerId, RecordTrack, TrackDefOwned, TrackKindOwned};

use crate::describe::{defs_of, is_entry_key, store_key, track_def_id};
use crate::livelog::{LIVE_LOG_NAME, LOG_BYTES_MAX, LOG_ITEMS_MAX, Pending};
use crate::marks::Marks;
use crate::read::chunk::{ParsedChunk, read_items};
use crate::relations::StoredValues;

/// Logged items of a track of a run that no read shows. Their records are still in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LostItems {
    pub run: RunId,
    pub track: TrackId,
    /// How many
    pub items: u64,
    /// The earliest and the latest start among them
    pub first: Tick,
    pub last: Tick,
    pub why: LostWhy,
}

/// Why logged items are shown by no read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LostWhy {
    /// More were in no chunk than a reader keeps of a log
    TooMany,
    /// Other items have their numbers: an eventfull before the fix of CORE-249 recovered the run without them.
    NumbersReused {
        /// From the lowest of the numbers to past the highest
        numbers: Range<u64>,
        /// How many of the items under these numbers are in an earlier chunk of the track too: they show twice
        twice: u64,
    },
}

/// An item as the log holds it: its start and its record.
type Item = (i64, Vec<u8>);

/// The logs of a file's tracks, its blocks taken in file order, and what they lost.
#[derive(Debug, Default)]
pub(crate) struct LoggedItems {
    tracks: BTreeMap<u32, Track>,
    /// The tracks of marks
    marks: BTreeSet<u32>,
    lost: Vec<LostItems>,
    suspects: Suspects,
    /// Past the last chunk taken, by the numbers of the file's blocks
    chunks_end: u64,
}

/// The items that chunks hold in the place of lost ones: each may be a copy of one in an earlier chunk.
#[derive(Debug, Default)]
struct Suspects {
    chunks: Vec<Suspect>,
    /// Items of all of them; past [LOG_ITEMS_MAX] no more are kept
    items: usize,
}

#[derive(Debug)]
struct Suspect {
    track: u32,
    /// The chunks before this block of the file may hold them too
    block: u64,
    items: BTreeMap<Item, u64>,
    /// Which of [LoggedItems::lost] it is about
    lost: usize,
}

/// An events track and its log.
#[derive(Debug)]
struct Track {
    run: RunId,
    id: TrackId,
    kind: EventsDef,
    stored: StoredValues,
    log: Log,
}

#[derive(Debug, Default)]
struct Log {
    on: bool,
    /// Switched off: the track's next chunk holds what it logged, or leaves it open and in no log
    is_off: bool,
    /// The number of the oldest of `items`
    base: u64,
    items: Vec<Item>,
    /// Bytes of `items`
    bytes: usize,
    /// The items passed over since it held more than is kept: their numbers go on from `base`
    over: Option<Over>,
    old: Option<Old>,
}

#[derive(Debug)]
struct Over {
    items: u64,
    first: i64,
    last: i64,
}

/// Items in no chunk when a mark gave their numbers anew, those logged again or sealed since taken out.
#[derive(Debug)]
struct Old {
    /// Past the last of their numbers
    end: u64,
    left: BTreeMap<Item, Vec<u64>>,
    /// Items logged in the place of those left
    others: BTreeMap<Item, u64>,
    /// How many of the items logged since the mark can still be them
    awaited: usize,
}

impl Old {
    fn new(base: u64, mut items: Vec<Item>) -> Self {
        items.sort_by_key(|(start, _)| *start);
        let awaited = items.len();
        let end = base.saturating_add(awaited as u64);
        let mut left: BTreeMap<Item, Vec<u64>> = BTreeMap::new();
        for (number, item) in (base..).zip(items) {
            left.entry(item).or_default().push(number);
        }
        Self { end, left, others: BTreeMap::new(), awaited }
    }

    fn logged_again(&mut self, item: &Item) {
        if self.awaited == 0 {
            return;
        }
        self.awaited -= 1;
        let Some(numbers) = self.left.get_mut(item) else {
            *self.others.entry(item.clone()).or_default() += 1;
            return;
        };
        numbers.pop();
        if numbers.is_empty() {
            self.left.remove(item);
        }
    }

    /// Take out the items of `held`, a chunk's up to number `end`, that `logged` lacks; true once no later chunk can hold
    /// one of those left. The items taken out leave `held` too.
    fn sealed(&mut self, held: &mut Vec<Item>, logged: &[Item], end: u64) -> bool {
        let mut known: BTreeMap<&Item, usize> = BTreeMap::new();
        for item in logged {
            *known.entry(item).or_default() += 1;
        }
        let before = held.len();
        held.retain(|item| {
            if let Some(n) = known.get_mut(item).filter(|n| **n > 0) {
                *n -= 1;
                return true;
            }
            let Some(numbers) = self.left.get_mut(item) else { return true };
            numbers.pop();
            if numbers.is_empty() {
                self.left.remove(item);
            }
            false
        });
        held.len() == before || end >= self.end
    }
}

/// The items `left` with their numbers, lost of `run`'s track `track`; None for none.
fn reused(run: RunId, track: TrackId, left: impl Iterator<Item = (i64, u64)>) -> Option<LostItems> {
    let mut lost: Option<(u64, Range<i64>, Range<u64>)> = None;
    for (start, number) in left {
        let past = number.saturating_add(1);
        let (items, starts, numbers) = lost.get_or_insert((0, start..start, number..past));
        *items += 1;
        *starts = starts.start.min(start)..starts.end.max(start);
        *numbers = numbers.start.min(number)..numbers.end.max(past);
    }
    lost.map(|(items, starts, numbers)| LostItems {
        run,
        track,
        items,
        first: Tick(starts.start),
        last: Tick(starts.end),
        why: LostWhy::NumbersReused { numbers, twice: 0 },
    })
}

impl Track {
    /// The end of what an earlier log of it left: what of it was not logged again is lost, with the items in its place.
    fn end_old(&mut self) -> Option<(LostItems, BTreeMap<Item, u64>)> {
        let old = self.log.old.take()?;
        let left = old.left.into_iter().flat_map(|((start, _), numbers)| numbers.into_iter().map(move |n| (start, n)));
        Some((reused(self.run, self.id, left)?, old.others))
    }

    /// The end of the items passed over: those in no chunk.
    fn end_over(&mut self) -> Option<LostItems> {
        let over = self.log.over.take()?;
        Some(LostItems {
            run: self.run,
            track: self.id,
            items: over.items,
            first: Tick(over.first),
            last: Tick(over.last),
            why: LostWhy::TooMany,
        })
    }

    /// Take a mark of its log; one that switches it on comes after [Self::end_old] and [Self::end_over].
    fn mark(&mut self, mark: &LiveLogMark) {
        if !mark.on {
            (self.log.on, self.log.is_off) = (false, true);
            return;
        }
        let log = std::mem::take(&mut self.log);
        let end = log.base.saturating_add(log.items.len() as u64);
        let old = (!log.items.is_empty() && mark.first_ordinal < end).then(|| Old::new(log.base, log.items));
        // older builds switch the log of a run opened again on from 0
        let base = mark.first_ordinal.max(log.base);
        self.log = Log { on: true, base, old, ..Log::default() };
    }

    fn item(&mut self, start: i64, record: &[u8]) {
        let log = &mut self.log;
        if let Some(over) = &mut log.over {
            over.items += 1;
            (over.first, over.last) = (over.first.min(start), over.last.max(start));
        }
        if !log.on {
            return;
        }
        let item = (start, record.to_vec());
        if let Some(old) = &mut log.old {
            old.logged_again(&item);
        }
        log.bytes += record.len();
        log.items.push(item);
        if log.items.len() <= LOG_ITEMS_MAX && log.bytes <= LOG_BYTES_MAX {
            return;
        }
        let starts = log.items.iter().map(|(start, _)| *start);
        let (first, last) = starts.clone().min().zip(starts.max()).expect("the item just pushed");
        let over = Some(Over { items: log.items.len() as u64, first, last });
        *log = Log { base: log.base, over, old: log.old.take(), ..Log::default() };
    }

    /// The logged items that a chunk of the items `numbers` must hold, in the order it holds them, and the number of the
    /// first; None where the log says nothing of it, as where the chunk before it is not in the file. `unlogged` of its items
    /// are in no log since the last mark.
    fn sealed_by(&mut self, numbers: &Range<u64>, unlogged: u64) -> Option<(u64, Vec<Item>)> {
        let log = &mut self.log;
        let past = numbers.end.saturating_sub(log.base);
        let base = log.base;
        log.base = log.base.max(numbers.end);
        if let Some(over) = &mut log.over {
            over.items = over.items.saturating_sub(past);
        }
        log.over.take_if(|o| o.items == 0);
        if std::mem::take(&mut log.is_off) {
            log.items.clear();
            log.bytes = 0;
            log.over = None;
            return None;
        }
        if numbers.start > base {
            self.forget();
            return None;
        }
        let n = usize::try_from(past.saturating_sub(unlogged)).unwrap_or(usize::MAX).min(log.items.len());
        if n == 0 {
            return None;
        }
        // stable, as the writer's open chunk: an item after those with an equal start
        log.items.sort_by_key(|(start, _)| *start);
        let sealed: Vec<Item> = log.items.drain(..n).collect();
        log.bytes -= sealed.iter().map(|(_, r)| r.len()).sum::<usize>();
        Some((base, sealed))
    }

    /// The items of chunk `block` from its item number `from` on, as its log would hold them; None where one doesn't read.
    fn items_of(&self, block: &Block<'_>, first: u64, from: u64) -> Option<Vec<Item>> {
        let parsed = ParsedChunk::parse(Arc::from(block.bytes()), (false, Marks::On))?;
        let mut items = Vec::new();
        read_items(&parsed, 0, None, &mut items).ok()?;
        let mut columns = Vec::new();
        for s in &self.stored.0 {
            columns.push(parsed.relation(self.stored.tape(), s.index)?.ok()??);
        }
        let skip = usize::try_from(from.saturating_sub(first)).unwrap_or(usize::MAX);
        let mut out = Vec::with_capacity(items.len().saturating_sub(skip));
        for (i, item) in items.iter().enumerate().skip(skip) {
            let values: Vec<u64> = columns.iter().filter(|c| i < c.len()).map(|c| c.get(i)).collect();
            let record = Pending::item(self.kind, 0, 0, (item.start, item.end, item.flags, &item.payload), &values).ok()?;
            out.push((item.start, record.into_record()));
        }
        Some(out)
    }

    /// Nothing more is known of its log until a mark switches it on.
    fn forget(&mut self) {
        self.log = Log { base: self.log.base, ..Log::default() };
    }
}

impl LoggedItems {
    /// Take definition `d`, one of a file in file order.
    pub fn define(&mut self, d: &DescribeOwned) {
        for t in defs_of(d, TrackDefOwned::clone) {
            self.define_track(&t);
        }
    }

    /// Take the definition of track `t`.
    pub fn define_track(&mut self, t: &TrackDefOwned) {
        let number = t.number.get();
        if t.key == store_key(LIVE_LOG_NAME) {
            self.marks.insert(number);
            return;
        }
        let TrackKindOwned::Events(kind) = t.kind else { return };
        let Some(run) = RunId::from_tape(&OwnerId(t.owner)).filter(|_| !is_entry_key(&t.key)) else {
            return;
        };
        let (id, stored) = (track_def_id(t), StoredValues::of(t));
        // defined again in each piece: its log goes on
        let log = self.tracks.remove(&number).filter(|t| t.run == run && t.id == id).map(|t| t.log);
        let track = Track { run, id, kind, stored, log: log.unwrap_or_default() };
        self.tracks.insert(number, track);
    }

    /// Take a record of track `track` in a block of records that holds no definition or put.
    pub fn record(&mut self, track: u32, at: i64, record: &[u8]) {
        if !self.marks.contains(&track) {
            if let Some(t) = self.tracks.get_mut(&track) {
                t.item(at, record);
            }
            return;
        }
        let Ok(mark) = LiveLogMark::from_ww_bytes(record) else {
            self.gap();
            return;
        };
        if mark.on {
            self.end_log(mark.track, true);
        }
        if let Some(t) = self.tracks.get_mut(&mark.track) {
            t.mark(&mark);
        }
    }

    /// Tell what the log of track `track` lost up to here: of the log before its last mark, and with `with_over` of the
    /// items passed over.
    fn end_log(&mut self, track: u32, with_over: bool) {
        let Some(t) = self.tracks.get_mut(&track) else { return };
        if let Some((lost, items)) = t.end_old() {
            let block = self.chunks_end;
            self.suspects.add(Suspect { track, block, items, lost: self.lost.len() });
            self.lost.push(lost);
        }
        if with_over {
            self.lost.extend(t.end_over());
        }
    }

    /// Take block `block`, number `n` of the file, where it is a chunk of an events track.
    pub fn chunk(&mut self, block: &Block<'_>, n: u64) {
        if block.kind != BlockKind::Events {
            return;
        }
        let Some(e) = IndexEntry::of_block(0, block).filter(|e| e.level == 0) else {
            return;
        };
        let first = e.first_item.get();
        let numbers = first..first.saturating_add(e.count);
        let Some(t) = self.tracks.get_mut(&e.number) else { return };
        let mut held = None;
        let mut unlogged = 0;
        let base = t.log.base;
        if t.log.old.is_some() {
            let items = t.items_of(block, first, base);
            let (Some(mut items), Some(old)) = (items, &mut t.log.old) else {
                t.forget();
                return;
            };
            let all = items.len();
            let is_last = old.sealed(&mut items, &t.log.items, numbers.end);
            unlogged = (all - items.len()) as u64;
            held = Some(items);
            if is_last {
                self.end_log(e.number, false);
            }
        }
        self.chunks_end = n.saturating_add(1);
        let Some(t) = self.tracks.get_mut(&e.number) else { return };
        let Some((base, sealed)) = t.sealed_by(&numbers, unlogged) else {
            return;
        };
        let Some(held) = held.or_else(|| t.items_of(block, first, base)) else {
            t.forget();
            return;
        };
        if held.get(..sealed.len()) == Some(&*sealed) {
            return;
        }
        let mut others: BTreeMap<Item, u64> = BTreeMap::new();
        for item in held {
            *others.entry(item).or_default() += 1;
        }
        let mut missing = Vec::new();
        for (number, item) in (base..).zip(sealed) {
            match others.get_mut(&item) {
                Some(1) => _ = others.remove(&item),
                Some(n) => *n -= 1,
                None => missing.push((item.0, number)),
            }
        }
        if let Some(lost) = reused(t.run, t.id, missing.into_iter()) {
            self.suspects.add(Suspect { track: e.number, block: n, items: others, lost: self.lost.len() });
            self.lost.push(lost);
        }
    }

    /// A place that doesn't read: which logs it held records of is not known.
    pub fn gap(&mut self) {
        self.tracks.values_mut().for_each(Track::forget);
    }

    /// Every block was taken: what is lost, by run and track, the items shown twice not counted yet ([Self::held_twice]).
    pub fn ended(&mut self) {
        let tracks: Vec<u32> = self.tracks.keys().copied().collect();
        for track in tracks {
            // a log that ends before as many items as were open says nothing: its writer may be about to log them again
            if let Some(t) = self.tracks.get_mut(&track) {
                t.log.old.take_if(|o| o.awaited > 0);
            }
            self.end_log(track, true);
        }
    }

    /// Take block `n` a second time where [Self::is_suspect]: a chunk that may hold items shown twice.
    pub fn held_twice(&mut self, block: &Block<'_>, n: u64) {
        let suspects = &mut self.suspects.chunks;
        if block.kind != BlockKind::Events || suspects.iter().all(|s| n >= s.block) {
            return;
        }
        let Some(e) = IndexEntry::of_block(0, block).filter(|e| e.level == 0) else {
            return;
        };
        let Some(t) = self.tracks.get(&e.number) else { return };
        let mut held = None;
        for s in suspects.iter_mut().filter(|s| s.track == e.number && n < s.block) {
            let held = held.get_or_insert_with(|| t.items_of(block, 0, 0).unwrap_or_default());
            for item in held.iter() {
                let Some(count) = s.items.get_mut(item) else { continue };
                *count -= 1;
                if *count == 0 {
                    s.items.remove(item);
                }
                if let Some(LostItems { why: LostWhy::NumbersReused { twice, .. }, .. }) = self.lost.get_mut(s.lost) {
                    *twice += 1;
                }
            }
        }
    }

    /// The number of the last block that [Self::held_twice] looks at; None for none.
    pub fn suspects_end(&self) -> Option<u64> {
        self.suspects.chunks.iter().map(|s| s.block).max()
    }

    /// What was found lost, by run and track.
    pub fn into_lost(self) -> Vec<LostItems> {
        let mut lost = self.lost;
        lost.sort_by_key(|l| (l.run, l.track));
        lost
    }

    /// Whether nothing was found lost yet.
    pub fn is_whole_so_far(&self) -> bool {
        self.lost.is_empty()
    }

    /// Whether nothing was found lost, nor is about to be: no log given anew lacks items of the one before.
    pub fn is_whole(&self) -> bool {
        let lacks = |t: &Track| t.log.over.is_some() || t.log.old.as_ref().is_some_and(|o| !o.left.is_empty());
        self.lost.is_empty() && !self.tracks.values().any(lacks)
    }

    /// Take the data records of `block`, one of a live log. False where one doesn't read.
    pub fn log_block(&mut self, block: &Block<'_>) -> bool {
        let mut decoded = Vec::new();
        let Ok(block) = block.decode(&mut decoded) else { return false };
        for r in block.records() {
            let Ok(r) = r else { return false };
            if let (RecordTrack::Data(track), Some(at)) = (r.track, r.at) {
                self.record(track.get(), at.ticks, r.item);
            }
        }
        true
    }
}

impl Suspects {
    fn add(&mut self, s: Suspect) {
        let items = usize::try_from(s.items.values().sum::<u64>()).unwrap_or(usize::MAX);
        if items > 0 && self.items.saturating_add(items) <= LOG_ITEMS_MAX {
            self.items += items;
            self.chunks.push(s);
        }
    }
}
