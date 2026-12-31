//! Reads of an events track with its late items in place ([JoinedReads]): the run's own items and those that came later
//! than the reorder window, which lie in the run's backfill runs, as one track in order of time (CORE-278).
//!
//! The order is that of the store's [Timeline](crate::Timeline): by start, of equal starts the run's own items first,
//! then those of its backfill runs, each run's by its ordinals. An item is found by its *place* in that order, a number
//! as an ordinal is in [EventReads]: the run's item `o` has the place `o` and one more for each late item before it. Places
//! move when a late item comes, so nothing keeps one: what names an item is its run and its ordinal there
//! ([JoinedReads::item], [JoinedReads::place_of]). An ordinal of a lost item keeps a place that holds nothing.
//!
//! Late items lie in the order they came, in chunks that overlap, so their times are read once into an index in order of
//! time ([index]): about 30 bytes an item, no payload. The store keeps it and reads on from there ([late]); a lane has it
//! filled a few chunks a frame and draws the run's own items until it is whole. The run's own items are read by
//! [EventReads] as ever, from their summaries; where the two meet, the cuts are those of the run's own summaries
//! ([segments]).
//!
//! A track without late items is read by its [EventReads] alone: one test a call, nothing allocated.
//!
//! State tracks, keyed ones too, keep a late put in the run: it is read there in order of tick. A series takes no late
//! sample: a stretch that would start before the last sample is refused, its producer told by the error
//! ([SeriesWriter::gap](crate::SeriesWriter::gap)), and nothing of it is stored or counted. So [Late] is of events tracks.

use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_time::TickSpan;
use ww_tape::bitpack::GROUP;
use ww_tape_summary::EventNode;

use crate::error::StoreError;
use crate::read::{DamagedChunk, EventCount, EventItem, EventReads, EventSummary, ItemTimes, Ordinals, TimesBatch};
use crate::store::{HeldRun, Inner, Store, StoreWriter};

mod fill;
mod index;
mod late;
mod merged;
mod seen;
mod segments;
#[cfg(test)]
mod tests;

pub(crate) use fill::LateFills;
use index::{LateItem, joined};
pub(crate) use late::LateKept;
pub use late::{LATE_INDEX_BYTES_DEFAULT, LATE_ITEMS_FRAME_MAX, LATE_ITEMS_MAX, Late, LateRead};
pub use merged::{JoinedItems, JoinedTimes};
pub use seen::LateSeen;
pub use segments::JoinedSegments;

/// A run opened to read its events tracks with their late items in place ([Store::read_joined]).
pub struct JoinedRun {
    held: HeldRun,
    run: RunId,
    store: Arc<Inner>,
}

impl core::fmt::Debug for JoinedRun {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JoinedRun").field("run", &self.run).finish_non_exhaustive()
    }
}

impl JoinedRun {
    /// The run alone.
    pub fn run(&self) -> &HeldRun {
        &self.held
    }

    /// The run's id.
    pub fn id(&self) -> RunId {
        self.run
    }

    /// The late items of events track `track`: [Store::late].
    ///
    /// # Errors
    ///
    /// As [Store::late].
    pub fn late(&self, track: TrackId, read: LateRead) -> Result<Option<Arc<Late>>, StoreError> {
        self.store.late(self.run, track, read)
    }

    /// Reads of events track `track` with its late items, all of them read now.
    ///
    /// # Errors
    ///
    /// The track is no events track or does not read. Late items that do not are said by [JoinedReads::late].
    pub fn events(&self, track: TrackId) -> Result<JoinedReads<'_>, StoreError> {
        let own = self.held.chain_of(track).event_reads(track)?;
        Ok(JoinedReads::new(self.run, own, self.store.late(self.run, track, LateRead::Whole)?))
    }
}

impl Store {
    /// Open run `run` to read its events tracks with the late items its backfill runs hold in place.
    ///
    /// # Errors
    ///
    /// The run does not read, as with [Self::read_run].
    pub fn read_joined(&self, run: RunId) -> Result<JoinedRun, StoreError> {
        Ok(JoinedRun { held: self.read_run(run)?, run, store: Arc::clone(&self.inner) })
    }

    /// The late items of events track `track` of run `run`, those its backfill runs hold; None when it has none.
    ///
    /// They are given joined once all are read: `read` says how much this call may read, and a later one goes on. A run
    /// being written gives them as they are now.
    ///
    /// # Errors
    ///
    /// The run does not read. A backfill run that does not is said in what is given ([Late::missing]).
    pub fn late(&self, run: RunId, track: TrackId, read: LateRead) -> Result<Option<Arc<Late>>, StoreError> {
        self.inner.late(run, track, read)
    }
}

impl StoreWriter {
    /// The late items of events track `track` of another run of its store, `run`: [Store::late] for a producer that
    /// writes this run from that one.
    ///
    /// # Errors
    ///
    /// As [Store::late].
    pub fn late(&self, run: RunId, track: TrackId, read: LateRead) -> Result<Option<Arc<Late>>, StoreError> {
        self.inner.late(run, track, read)
    }
}

/// Reads of an events track of a run with its late items in place, see the [module docs](self).
#[derive(Debug)]
pub struct JoinedReads<'a> {
    run: RunId,
    own: EventReads<'a>,
    late: Option<Arc<Late>>,
}

/// What lies at a place.
#[derive(Debug, Clone, Copy)]
enum At {
    /// The run's ordinal, held or not
    Own(u64),
    Late(LateItem),
}

/// A cut through the joined items: the run's first ordinal after it, and the late items before it.
type Cut = (u64, usize);

impl<'a> JoinedReads<'a> {
    /// The reads `own` of run `run` with its `late` items ([Store::late]).
    pub fn new(run: RunId, own: EventReads<'a>, late: Option<Arc<Late>>) -> Self {
        Self { run, own, late }
    }

    /// The reads of `track` of `held` alone: its late items are left out, for a caller that asks about the run by itself.
    ///
    /// # Errors
    ///
    /// The track is not an events track of the run, or its chunks do not read.
    pub fn alone(held: &'a HeldRun, track: TrackId) -> Result<Self, StoreError> {
        Ok(Self::new(held.run_id(), held.chain_of(track).event_reads(track)?, None))
    }

    /// The run.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// The reads of the run's own items, by their ordinals.
    pub fn own(&self) -> &EventReads<'a> {
        &self.own
    }

    /// The late items, and what of them is not joined; None for a track without any.
    pub fn late(&self) -> Option<&Arc<Late>> {
        self.late.as_ref()
    }

    /// The late items where some are joined: with none every place is the run's ordinal.
    #[inline]
    fn joins(&self) -> Option<&Late> {
        self.late.as_deref().filter(|l| !l.is_empty())
    }

    /// Past the last place.
    pub fn end(&self) -> u64 {
        self.own.end_ordinal() + self.joins().map_or(0, Late::len)
    }

    /// The first place that holds an item; None when none does.
    pub fn first(&self) -> Option<u64> {
        // late items before the run's first lie after the numbers of those it dropped
        self.own.first_ordinal().or_else(|| self.joins().map(|_| self.own.end_ordinal()))
    }

    /// The run's own reads, the late items let go.
    pub fn into_own(self) -> EventReads<'a> {
        self.own
    }

    /// Whether late items are joined into them.
    pub fn has_late(&self) -> bool {
        self.joins().is_some()
    }

    /// The place past the last sealed item of the run: the run gives no item a place before it any more. A late item
    /// that comes still does: [LateSeen] tells.
    ///
    /// # Errors
    ///
    /// The run's last sealed chunk does not read.
    pub fn settled_end(&self) -> Result<u64, StoreError> {
        let open = self.own.open_first();
        match (self.joins(), open.checked_sub(1)) {
            (None, _) => Ok(open),
            (Some(_), None) => Ok(0),
            // late items after the last sealed one move when the run's next item comes before them
            (Some(late), Some(last)) => Ok(self.own.start(last)?.map_or(0, |s| open + late.items.below(s) as u64)),
        }
    }

    /// The run's ordinals at places `r`, and the ranks of the late items there: their numbers in order of time from 0
    /// ([Late::named]).
    ///
    /// # Errors
    ///
    /// The run's index, or a chunk at the ends of `r`, does not read.
    pub fn split(&self, r: &Range<u64>) -> Result<(Range<u64>, Range<u64>), StoreError> {
        let (own, late) = self.parts(r)?;
        Ok((own, late.start as u64..late.end as u64))
    }

    /// The place of the late item of rank `rank` ([Self::split]); None past the last.
    ///
    /// # Errors
    ///
    /// The run's chunk around it does not read.
    pub fn place_of_late(&self, rank: u64) -> Result<Option<u64>, StoreError> {
        let Some(late) = self.joins() else { return Ok(None) };
        let Ok(r) = usize::try_from(rank) else { return Ok(None) };
        late.items.get(r).map(|i| self.late_place(i.start, r)).transpose()
    }

    /// The run and the ordinal there of the item at place `p` when no later read numbers it otherwise; None for an open
    /// item and where none is.
    ///
    /// # Errors
    ///
    /// As [Self::item].
    pub fn settled_item(&self, p: u64) -> Result<Option<(RunId, u64)>, StoreError> {
        let settled = |o: u64| (o < self.own.open_first()).then_some((self.run, o));
        if self.joins().is_none() {
            return Ok(settled(p));
        }
        Ok(match self.at(p)? {
            Some(At::Own(o)) => settled(o),
            Some(At::Late(i)) => self.late.as_ref().and_then(|l| l.settled(i)),
            None => None,
        })
    }

    /// Items held.
    pub fn len(&self) -> u64 {
        self.own.len() + self.joins().map_or(0, Late::len)
    }

    /// Whether no item is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The first start and the last start of the items held; None when none is.
    pub fn extent(&self) -> Option<(i64, i64)> {
        let late = self.joins().and_then(|l| l.items.node(0..l.items.len())).map(|n| (n.first_tick, n.last_tick));
        match (self.own.extent(), late) {
            (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
            (a, b) => a.or(b),
        }
    }

    /// The largest end of any item; None when empty.
    pub fn latest_end(&self) -> Option<i64> {
        let late = self.joins().and_then(|l| l.items.node(0..l.items.len())).map(|n| n.latest_end);
        self.own.latest_end().max(late)
    }

    /// The cut before place `p`.
    fn cut(&self, p: u64) -> Result<Cut, StoreError> {
        let Some(late) = self.joins().map(|l| &l.items) else {
            return Ok((p, 0));
        };
        if p >= self.end() {
            return Ok((p - late.len() as u64, late.len()));
        }
        // the parts of the run, chunks and the open items, whose first item lies at `p` or before
        let (chunks, open) = self.own.open_part();
        let parts = chunks + usize::from(!open.is_empty());
        let first = |i: usize| -> Result<(u64, usize), StoreError> {
            let (o, t) = match self.own.chunk_entry(i)? {
                Some(e) => (e.first_item, Some(e.first_tick)),
                None => (open.start, self.own.first_start_from(open.start)?),
            };
            Ok((o, t.map_or(late.len(), |t| late.below(t))))
        };
        let (mut lo, mut hi) = (0, parts);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (o, before) = first(mid)?;
            if o + before as u64 <= p {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        // the late items before `p` are those of the parts before and some of this one's: one part is read
        let (mut from, mut to) = (0, late.len());
        if let Some(part) = lo.checked_sub(1) {
            from = first(part)?.1;
        }
        if lo < parts {
            to = first(lo)?.1;
        }
        while from < to {
            let mid = from + (to - from) / 2;
            if self.late_place(late.get(mid).map_or(i64::MAX, |i| i.start), mid)? < p {
                from = mid + 1;
            } else {
                to = mid;
            }
        }
        Ok((p - from as u64, from))
    }

    /// The place of late item `r`, which starts at `start`: after every item of the run that starts there or before.
    fn late_place(&self, start: i64, r: usize) -> Result<u64, StoreError> {
        Ok(self.own_after(start)? + r as u64)
    }

    /// The run's first ordinal starting after `t`.
    fn own_after(&self, t: i64) -> Result<u64, StoreError> {
        t.checked_add(1).map_or_else(|| Ok(self.own.end_ordinal()), |t| self.own.lower_bound(t))
    }

    /// The run's ordinals and the late items in places `r`.
    fn parts(&self, r: &Range<u64>) -> Result<(Range<u64>, Range<usize>), StoreError> {
        if self.joins().is_none() || r.is_empty() {
            return Ok((r.clone(), 0..0));
        }
        let (a, b) = (self.cut(r.start)?, self.cut(r.end)?);
        Ok((a.0..b.0, a.1..b.1))
    }

    fn at(&self, p: u64) -> Result<Option<At>, StoreError> {
        let Some(late) = self.joins() else { return Ok(Some(At::Own(p))) };
        if p >= self.end() {
            return Ok(None);
        }
        let (o, r) = self.cut(p)?;
        Ok(Some(match late.items.get(r) {
            Some(i) if self.late_place(i.start, r)? == p => At::Late(i),
            _ => At::Own(o),
        }))
    }

    /// The run and the ordinal there of the item at place `p`: what names it for good; None when no item is there.
    ///
    /// # Errors
    ///
    /// The run's index or the chunk with the item's neighbours does not read.
    pub fn item(&self, p: u64) -> Result<Option<(RunId, u64)>, StoreError> {
        Ok(match self.at(p)? {
            Some(At::Late(i)) => self.late.as_ref().and_then(|l| Some((l.sources.get(i.source)?.run(), i.ordinal))),
            Some(At::Own(o)) => (self.own.next_held(o)? == Some(o)).then_some((self.run, o)),
            None => None,
        })
    }

    /// The place of item `ordinal` of run `run`, this one or one that holds its late items; None when these reads don't
    /// hold it.
    ///
    /// # Errors
    ///
    /// The chunk with the item does not read.
    pub fn place_of(&self, run: RunId, ordinal: u64) -> Result<Option<u64>, StoreError> {
        if run == self.run {
            let Some(late) = self.joins() else {
                return Ok((self.own.next_held(ordinal)? == Some(ordinal)).then_some(ordinal));
            };
            return Ok(self.own.start(ordinal)?.map(|s| ordinal + late.items.below(s) as u64));
        }
        let Some(late) = self.joins() else { return Ok(None) };
        let Some(r) = late.find(run, ordinal)? else { return Ok(None) };
        let Some(i) = late.items.get(r) else { return Ok(None) };
        self.late_place(i.start, r).map(Some)
    }

    /// The place of the run's ordinal `o`, or of the first item after it where it holds none: no chunk is read where that is a
    /// chunk's or a summary's first item.
    ///
    /// # Errors
    ///
    /// The run's index, or the chunk with the item, does not read.
    pub fn own_place(&self, o: u64) -> Result<u64, StoreError> {
        let Some(late) = self.joins() else { return Ok(o) };
        Ok(o + self.own.first_start_from(o)?.map_or(late.items.len(), |s| late.items.below(s)) as u64)
    }

    /// The places of the run's ordinals `r`, with those of the late items that start among them; one that ends where the
    /// run does takes every late item after.
    ///
    /// # Errors
    ///
    /// As [Self::own_place].
    pub fn own_places(&self, r: Range<u64>) -> Result<Range<u64>, StoreError> {
        Ok(self.own_place(r.start)?..self.own_place(r.end)?)
    }

    /// The run's ordinals among places `r`.
    ///
    /// # Errors
    ///
    /// The run's index, or a chunk at the ends of `r`, does not read.
    pub fn own_ordinals(&self, r: Range<u64>) -> Result<Range<u64>, StoreError> {
        Ok(self.parts(&r)?.0)
    }

    /// The place of the first item starting at or after `t`; [Self::end] when none does.
    ///
    /// # Errors
    ///
    /// The chunk reaching `t` does not read.
    pub fn lower_bound(&self, t: i64) -> Result<u64, StoreError> {
        let own = self.own.lower_bound(t)?;
        Ok(own + self.joins().map_or(0, |l| l.items.below(t)) as u64)
    }

    /// The places of the items starting in `range` (an instant range: those starting at its tick).
    ///
    /// # Errors
    ///
    /// A chunk reaching an end of the range does not read.
    pub fn places(&self, range: TickSpan) -> Result<Range<u64>, StoreError> {
        let past = if range.is_instant() {
            range.start().0.checked_add(1)
        } else {
            Some(range.end().0)
        };
        let from = self.lower_bound(range.start().0)?;
        let to = past.map_or_else(|| Ok(self.end()), |t| self.lower_bound(t))?;
        Ok(from..to.max(from))
    }

    /// The place of the last item starting at or before `t`; None when every item starts after it.
    ///
    /// # Errors
    ///
    /// As [Self::lower_bound].
    pub fn last_at_or_before(&self, t: i64) -> Result<Option<u64>, StoreError> {
        let own = self.own.last_at_or_before(t)?;
        let Some(late) = self.joins() else { return Ok(own) };
        let late = late.items.through(t).checked_sub(1).and_then(|r| Some((r, late.items.get(r)?.start)));
        let own_place = own.map(|o| self.own_place(o)).transpose()?;
        let late_place = late.map(|(r, s)| self.late_place(s, r)).transpose()?;
        Ok(own_place.max(late_place))
    }

    /// The times of the item at place `p`, its ordinal the place; None when none is there.
    ///
    /// # Errors
    ///
    /// The chunk with the item or its neighbours does not read.
    pub fn times(&self, p: u64) -> Result<Option<ItemTimes>, StoreError> {
        Ok(match self.at(p)? {
            Some(At::Own(o)) => self.own.times(o)?.map(|t| ItemTimes { ordinal: p, ..t }),
            Some(At::Late(i)) => Some(times_of(p, &i)),
            None => None,
        })
    }

    /// The start of the item at place `p`; None when none is there.
    ///
    /// # Errors
    ///
    /// As [Self::times].
    pub fn start(&self, p: u64) -> Result<Option<i64>, StoreError> {
        match self.at(p)? {
            Some(At::Own(o)) => self.own.start(o),
            Some(At::Late(i)) => Ok(Some(i.start)),
            None => Ok(None),
        }
    }

    /// What `f` makes of the payload of the item at place `p`, read in place; None when none is there.
    ///
    /// # Errors
    ///
    /// The chunk with the item does not read.
    pub fn with_payload<R>(&self, p: u64, f: impl FnOnce(&[u8]) -> R) -> Result<Option<R>, StoreError> {
        match (self.at(p)?, &self.late) {
            (Some(At::Own(o)), _) => self.own.with_payload(o, f),
            (Some(At::Late(i)), Some(late)) => late.with_payload(i, f),
            _ => Ok(None),
        }
    }

    /// The item at place `p` with its payload, its ordinal the place; None when none is there.
    ///
    /// # Errors
    ///
    /// The chunk with the item does not read.
    pub fn get(&self, p: u64) -> Result<Option<EventItem>, StoreError> {
        Ok(match (self.at(p)?, &self.late) {
            (Some(At::Own(o)), _) => self.own.get(o)?.map(|i| EventItem { ordinal: p, ..i }),
            (Some(At::Late(i)), Some(late)) => Some(late.item(p, i)?),
            _ => None,
        })
    }

    /// Items held at places `from..to`.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn held_between(&self, from: u64, to: u64) -> Result<u64, StoreError> {
        let (own, late) = self.parts(&(from..to.max(from)))?;
        Ok(self.own.held_between(own.start, own.end)? + late.len() as u64)
    }

    /// The items starting in `range`, late ones with them; what of the run is lost or unread as [EventReads::count] says
    /// it, by the run's ordinals. Late items that are not joined are not counted: [Late] says how many.
    ///
    /// # Errors
    ///
    /// As [EventReads::count].
    pub fn count(&self, range: TickSpan) -> Result<EventCount, StoreError> {
        let mut count = self.own.count(range)?;
        if let Some(l) = self.joins() {
            let r = late_in(l, range);
            count.items += r.len() as u64;
        }
        Ok(count)
    }

    /// The summary of the items at places `r`; None for none. As [EventReads::node].
    ///
    /// # Errors
    ///
    /// As [EventReads::node].
    pub fn node(&self, r: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let (own, late) = self.parts(&r)?;
        Ok(self.with_late(self.own.node(own)?, late))
    }

    /// Where the items at places `r` start and end, as [EventReads::node_extent].
    ///
    /// # Errors
    ///
    /// As [EventReads::node_extent].
    pub fn node_extent(&self, r: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let (own, late) = self.parts(&r)?;
        Ok(self.with_late(self.own.node_extent(own)?, late))
    }

    fn with_late(&self, own: Option<EventSummary>, late: Range<usize>) -> Option<EventSummary> {
        let late = self.joins().and_then(|l| l.items.node(late));
        if late.is_none() {
            return own;
        }
        let unread = own.map_or(0, |s| s.unread);
        joined(own.map(EventNode::from), late).map(|n| EventSummary { unread, ..n.into() })
    }

    /// The place nearest to `p` where a cut needs no read, as [EventReads::leaf_edge] gives the run's.
    ///
    /// # Errors
    ///
    /// The run's index, or the chunk at `p`, does not read.
    pub fn leaf_edge(&self, p: u64) -> Result<u64, StoreError> {
        if self.joins().is_none() {
            return Ok(self.own.leaf_edge(p));
        }
        self.own_place(self.own.leaf_edge(self.cut(p)?.0))
    }

    /// The times of the items at places `r` in order, each with its place as its ordinal; `.rev()` walks them back.
    ///
    /// # Errors
    ///
    /// The run's index, or a chunk at the ends of `r`, does not read.
    pub fn iter_times(&self, r: Range<u64>) -> Result<JoinedTimes<'_, 'a>, StoreError> {
        let (own, late) = self.parts(&r)?;
        Ok(JoinedTimes::new(self, self.own.iter_times(own), late))
    }

    /// The items at places `r` with their payloads in order, each with its place as its ordinal; `.rev()` walks them back.
    ///
    /// # Errors
    ///
    /// The run's index, or a chunk at the ends of `r`, does not read.
    pub fn iter_items(&self, r: Range<u64>) -> Result<JoinedItems<'_, 'a>, StoreError> {
        let (own, late) = self.parts(&r)?;
        Ok(JoinedItems::new(self, self.own.items_iter(own), late))
    }

    /// The times of the items starting in `range` in order.
    ///
    /// # Errors
    ///
    /// As [Self::places].
    pub fn iter_range(&self, range: TickSpan) -> Result<JoinedTimes<'_, 'a>, StoreError> {
        self.iter_times(self.places(range)?)
    }

    /// Call `f` with the times of the items at places `r` some at a time, as [EventReads::scan] does.
    ///
    /// # Errors
    ///
    /// A chunk with items of `r` does not read.
    pub fn scan(&self, r: Range<u64>, back: bool, mut f: impl FnMut(&TimesBatch<'_>) -> ControlFlow<()>) -> Result<(), StoreError> {
        let (own, late) = self.parts(&r)?;
        if late.is_empty() {
            // the late items before `r` move its places by as many
            let by = r.start - own.start;
            return self.own.scan(own, back, |b| f(&TimesBatch { first: b.first + by, ..*b }));
        }
        let mut items = self.iter_times(r)?;
        let mut buf: Vec<ItemTimes> = Vec::with_capacity(GROUP);
        let mut give = |buf: &mut Vec<ItemTimes>| {
            if back {
                buf.reverse();
            }
            let Some(first) = buf.first().map(|t| t.ordinal) else {
                return ControlFlow::Continue(());
            };
            let of = |get: fn(&ItemTimes) -> i64| buf.iter().map(get).collect::<Vec<i64>>();
            let (starts, ends) = (of(|t| t.start), of(|t| t.end));
            let flags: Vec<u32> = buf.iter().map(|t| t.flags).collect();
            buf.clear();
            f(&TimesBatch { first, starts: &starts, ends: &ends, flags: &flags })
        };
        while let Some(t) = if back { items.next_back() } else { items.next() } {
            let t = t?;
            // a batch numbers its items one after the other
            let follows = buf.last().is_none_or(|l| l.ordinal.abs_diff(t.ordinal) == 1);
            if (!follows || buf.len() == GROUP) && give(&mut buf).is_break() {
                return Ok(());
            }
            buf.push(t);
        }
        _ = give(&mut buf);
        Ok(())
    }

    /// The run's chunks holding items at places `r` that a read found damaged, as [EventReads::found_damaged], their items by
    /// place; what does not read of the late items is said by [Late::damaged].
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn found_damaged(&self, r: Range<u64>, max: usize) -> Result<Vec<DamagedChunk>, StoreError> {
        let (own, _) = self.parts(&r)?;
        let mut found = self.own.found_damaged(own, max)?;
        if self.joins().is_some() {
            for d in &mut found {
                d.items = Ordinals {
                    first: self.own_place(d.items.first)?,
                    past: self.own_place(d.items.past)?,
                };
            }
        }
        Ok(found)
    }
}

/// The late items starting in `range`.
fn late_in(late: &Late, range: TickSpan) -> Range<usize> {
    let (from, to) = (range.start().0, range.end().0);
    let past = if range.is_instant() {
        late.items.through(from)
    } else {
        late.items.below(to)
    };
    late.items.below(from)..past
}

fn times_of(place: u64, i: &LateItem) -> ItemTimes {
    ItemTimes { ordinal: place, start: i.start, end: i.end, flags: i.flags }
}
