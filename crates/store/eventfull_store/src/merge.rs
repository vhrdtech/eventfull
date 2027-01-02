//! The merge on read: which run owns each tick of a track, and the items of several sorted parts as one sorted list.
//!
//! A track's layers, oldest first, each reach a half-open span of ticks. The newest layer reaching a tick owns it
//! ([owners]): the result is a sorted list of disjoint spans, each with the run that owns it, found by one sweep
//! over the layer edges. An item shows when the run holding it owns its start tick, so each tick's items come from
//! one run, and an item of a run never splits.
//!
//! A part is one sorted run of items: a sealed chunk, an open chunk, the unsealed items of a stopped writer. A
//! source gives its parts in order of first start ([PartStream]); parts of one run may overlap in time (a backfill
//! run's chunks, one run that takes items in any order), parts of two runs never share an owned tick. The [Engine]
//! hands out items in order of start, then source, then ordinal, as a cursor: a part is decoded only once its first
//! start is due, and let go once handed out, so it holds the parts that overlap the current tick and no more.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use eventfull_time::TickSpan;

use crate::error::{Refused, StoreError};
use crate::live::OpenPart;
use crate::read::{Damage, EventItem, ItemColumns};

/// A stretch of ticks and the run that owns it: an index into the timeline track's runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Owned {
    /// Half-open and never empty, but that one ending at the last tick, `i64::MAX`, holds that tick too: no tick after
    /// it could end the span. So the instant there is a span of its one tick.
    pub span: TickSpan,
    pub run: usize,
}

/// The owner of every tick some layer reaches: `layers` oldest first, each its reach (None or an instant: nothing, but
/// for the last tick, see [Owned::span]) and its run. Sorted, disjoint, neighbours with one run joined. O(L log L) in the layers.
pub(crate) fn owners(layers: &[(Option<TickSpan>, usize)]) -> Vec<Owned> {
    // wider than a tick: the edge past the last tick is none
    let mut edges: Vec<(i128, usize)> = Vec::with_capacity(layers.len() * 2);
    for (i, (reach, _)) in layers.iter().enumerate() {
        let Some(r) = reach else { continue };
        let (start, end) = (i128::from(r.start().0), past(*r));
        if start < end {
            edges.push((start, i));
            edges.push((end, i));
        }
    }
    edges.sort_unstable();
    let mut active = vec![false; layers.len()];
    let mut heap: BinaryHeap<usize> = BinaryHeap::new();
    let mut out: Vec<Owned> = Vec::new();
    let mut at = 0;
    while let Some(&(tick, _)) = edges.get(at) {
        // every edge at this tick: a layer starting here is pushed, one ending here leaves
        while let Some(&(t, layer)) = edges.get(at)
            && t == tick
        {
            let starts = layers.get(layer).and_then(|(r, _)| *r).is_some_and(|r| i128::from(r.start().0) == t);
            if starts {
                *active.get_mut(layer).expect("edges name layers") = true;
                heap.push(layer);
            } else {
                *active.get_mut(layer).expect("edges name layers") = false;
            }
            at += 1;
        }
        while heap.peek().is_some_and(|l| active.get(*l) != Some(&true)) {
            heap.pop();
        }
        let (Some(&top), Some(&(next, _))) = (heap.peek(), edges.get(at)) else {
            continue;
        };
        let run = layers.get(top).map(|(_, r)| *r).expect("the heap holds layer indexes");
        // only the last edge is past the last tick
        let at_most = |t: i128| eventfull_time::Tick(i64::try_from(t).unwrap_or(i64::MAX));
        let span = TickSpan::new(at_most(tick), at_most(next)).expect("edges are sorted");
        match out.last_mut() {
            Some(last) if last.run == run && last.span.end() == span.start() => last.span = last.span.hull(span),
            _ => out.push(Owned { span, run }),
        }
    }
    out
}

/// The first tick past `span`, as [Owned::span] counts: past the last one for a span that ends there.
fn past(span: TickSpan) -> i128 {
    let end = span.end().0;
    i128::from(end) + i128::from(end == i64::MAX)
}

/// The index in `owned` of the first span that holds `tick` or a later one; past them all for none. Two spans end at
/// the last tick only where the second is that tick alone, and it owns it.
fn reaching(owned: &[Owned], tick: i64) -> usize {
    match owned.last() {
        Some(last) if tick == i64::MAX && last.span.end().0 == tick => owned.len() - 1,
        _ => owned.partition_point(|o| o.span.end().0 <= tick),
    }
}

/// The index in `owned` of the span holding `tick`, if any.
pub(crate) fn owner_at(owned: &[Owned], tick: i64) -> Option<usize> {
    let i = reaching(owned, tick);
    owned.get(i).filter(|o| o.span.start().0 <= tick).map(|_| i)
}

/// Whether run `run` owns every tick from `first` to `last`, both included: a part whose starts lie there shows whole.
pub(crate) fn owns_all(owned: &[Owned], run: usize, first: i64, last: i64) -> bool {
    owner_at(owned, first).is_some_and(|i| {
        owned
            .get(i)
            .is_some_and(|o| o.run == run && (last < o.span.end().0 || owner_at(owned, last) == Some(i)))
    })
}

/// Keep the items of run `run`, sorted by start, whose start it owns: one walk over items and spans together.
pub(crate) fn keep_owned(items: &mut Vec<EventItem>, owned: &[Owned], run: usize) {
    let Some(first) = items.first() else { return };
    let mut i = reaching(owned, first.start);
    items.retain(|it| {
        if it.start == i64::MAX {
            i = reaching(owned, it.start);
        }
        while it.start < i64::MAX && owned.get(i).is_some_and(|o| o.span.end().0 <= it.start) {
            i += 1;
        }
        owned.get(i).is_some_and(|o| o.run == run && o.span.start().0 <= it.start)
    });
}

/// Whether run `run` owns a tick from `first` to `last`, both included.
pub(crate) fn touches(owned: &[Owned], run: usize, first: i64, last: i64) -> bool {
    let mut i = reaching(owned, first);
    while let Some(o) = owned.get(i)
        && o.span.start().0 <= last
    {
        if o.run == run {
            return true;
        }
        i += 1;
    }
    false
}

/// The parts of `span` that run `run` owns, in order, cut to `range` (all for None); an instant `range` gives itself
/// when `run` owns its tick inside `span`, else nothing.
pub(crate) fn owned_parts(owned: &[Owned], run: usize, span: TickSpan, range: Option<TickSpan>) -> Vec<TickSpan> {
    if let Some(q) = range.filter(|q| q.is_instant()) {
        let mine = owner_at(owned, q.start().0).and_then(|i| owned.get(i)).is_some_and(|o| o.run == run);
        return if mine && span.contains(q.start()) { vec![q] } else { Vec::new() };
    }
    let mut out = Vec::new();
    let mut i = owned.partition_point(|o| o.span.end() <= span.start());
    while let Some(o) = owned.get(i)
        && o.span.start() < span.end()
    {
        i += 1;
        if o.run != run {
            continue;
        }
        let part = o.span.intersect(span).and_then(|p| match range {
            Some(q) => p.intersect(q),
            None => Some(p),
        });
        if let Some(p) = part.filter(|p| !p.is_instant()) {
            out.push(p);
        }
    }
    out
}

/// Default of [StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max): 256 MiB.
pub const READ_ALLOC_BYTES_MAX_DEFAULT: usize = 256 << 20;

/// Decodes a sealed part again from its item at place `place` on, filtered the same way.
pub(crate) type Again = Box<dyn Fn(usize) -> Result<Loaded, StoreError> + Send>;

/// Whether a sealed part's chunk still reads: false once its verdict answers damage.
pub(crate) type Readable = Box<dyn Fn() -> bool + Send>;

/// What a sealed part needs to be let go and taken again, and to be checked while held.
pub(crate) struct Sealed {
    pub again: Again,
    pub readable: Readable,
}

/// Items of a held sealed part handed out between two looks at its verdict: one decode group, so no more than a
/// group of a chunk found bad comes out after the read that found it.
pub(crate) const CHECK_ITEMS: usize = ww_tape::bitpack::GROUP;

/// A part as a stream loads it.
pub(crate) enum Loaded {
    /// Its items, sorted by start then ordinal, those not shown left out; `open` for an open chunk's, whose
    /// ordinals may still move. `again` decodes a sealed chunk again; an open chunk has none and is never let go.
    Items {
        items: ItemColumns,
        open: Option<Arc<OpenPart>>,
        again: Option<Sealed>,
    },
    /// The part doesn't read: the ticks its items would start in that its run owns, cut to the range read, in order,
    /// and where the damage is.
    Damaged { spans: Vec<TickSpan>, damage: Damage },
}

impl core::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Items { items, open, .. } => f
                .debug_struct("Items")
                .field("items", &items.len())
                .field("open", &open.is_some())
                .finish_non_exhaustive(),
            Self::Damaged { spans, damage } => f.debug_struct("Damaged").field("spans", spans).field("damage", damage).finish(),
        }
    }
}

/// One source's parts in order of first start: the first start of each never comes before the one before it.
pub(crate) trait PartStream: Send {
    /// The first start of the next part, None when there is none; may pass over parts with nothing to show, without
    /// reading them.
    fn next_first(&mut self) -> Option<i64>;
    /// Load the next part and step past it; on an error the stream stays where it was, so a retry loads it again.
    fn load(&mut self) -> Result<Option<Loaded>, StoreError>;
}

impl<S: PartStream + ?Sized> PartStream for Box<S> {
    fn next_first(&mut self) -> Option<i64> {
        (**self).next_first()
    }
    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        (**self).load()
    }
}

/// What the engine hands out next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Out {
    Item {
        source: usize,
        /// Its times on the track's clock
        item: EventItem,
        open: Option<Arc<OpenPart>>,
        /// Its start and end on its own clock, where that is not the track's
        own: Option<(i64, i64)>,
    },
    Damaged {
        source: usize,
        spans: Vec<TickSpan>,
        damage: Damage,
    },
}

/// What a merge did so far: how much it decoded and held. A read of chunks that don't overlap decodes each chunk it
/// reaches once and holds about one per source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadStats {
    /// Sealed chunks decoded, a chunk let go and decoded again counted each time.
    pub chunk_decodes: u64,
    /// Items decoded from them: those that show, from where each decode began.
    pub items_decoded: u64,
    /// Bytes of the chunk blocks those decodes read from the files, compressed columns as stored; 0 for chunks of a
    /// live run's snapshot, read through its chunk cache.
    pub bytes_read: u64,
    /// Bytes those decodes decompressed: an lz4 payloads column is decompressed whole, whatever part of the chunk
    /// shows.
    pub bytes_decompressed: u64,
    /// Items handed out.
    pub items: u64,
    /// The most parts held decoded at once.
    pub parts_held_max: usize,
    /// The most parts let go at once while items of them were still to come: each takes about 100 bytes, its place
    /// and what decodes it again, counted in [Self::bytes_held_max].
    pub parts_parked_max: usize,
    /// The most bytes the read held at once, as allocated: the held parts' items as columns, payloads included,
    /// and the parked parts.
    pub bytes_held_max: usize,
    /// The most bytes one chunk decode took besides the items it gave, let go when it ended: the block read and an
    /// lz4 payloads column. A read takes at most about [Self::bytes_held_max] and this at once.
    pub decode_bytes_max: usize,
}

/// A loaded part being handed out: its items from `at` on are still to come.
struct Held {
    source: usize,
    items: ItemColumns,
    at: usize,
    bytes: usize,
    open: Option<Arc<OpenPart>>,
    again: Option<Sealed>,
}

impl Held {
    fn key(&self) -> Option<Key> {
        self.items.key(self.at).map(|(start, ordinal)| (start, self.source, ordinal))
    }
}

/// A part let go while items of it are still to come: the place in its chunk of the next.
struct Parked {
    source: usize,
    place: usize,
    again: Sealed,
}

impl Parked {
    /// The bytes it holds: itself and what `again` captured.
    fn bytes(&self) -> usize {
        core::mem::size_of::<Self>() + core::mem::size_of_val(&*self.again.again) + core::mem::size_of_val(&*self.again.readable)
    }
}

type Key = (i64, usize, u64);

/// The merge of several part streams as a cursor, see the [module docs](self).
pub(crate) struct Engine<S> {
    streams: Vec<S>,
    /// Streams by the first start of their next part
    waiting: BinaryHeap<Reverse<(i64, usize)>>,
    /// Loaded parts by the key of their next item
    loaded: BinaryHeap<Reverse<(Key, usize)>>,
    slots: Vec<Option<Held>>,
    free: Vec<usize>,
    /// Parts let go, by the key of their next item
    parked: BinaryHeap<Reverse<(Key, usize)>>,
    parked_slots: Vec<Option<Parked>>,
    parked_free: Vec<usize>,
    /// Bytes of the parts held and parked now, as allocated
    bytes_held: usize,
    bytes_max: usize,
    last: Option<Key>,
    stats: ReadStats,
    /// Set once a stream gave its parts out of order: every later step fails with it
    broken: Option<Refused>,
}

impl<S: PartStream> Engine<S> {
    /// A merge allocating at most about `bytes_max` bytes at once: its held and parked parts, and room for the
    /// largest chunk decode seen so far. Past it, the sealed part whose next item comes last is let go and decoded
    /// again, from that item on, when it is due. It takes more only for one sealed part and the open parts, each
    /// source's at most one, when they alone take more, for a decode larger than any before, and when the parts let
    /// go alone take more: one per chunk that overlaps the place read, about 100 bytes each.
    pub(crate) fn new(mut streams: Vec<S>, bytes_max: usize) -> Self {
        let mut waiting = BinaryHeap::new();
        for (i, s) in streams.iter_mut().enumerate() {
            if let Some(f) = s.next_first() {
                waiting.push(Reverse((f, i)));
            }
        }
        Self {
            streams,
            waiting,
            loaded: BinaryHeap::new(),
            slots: Vec::new(),
            free: Vec::new(),
            parked: BinaryHeap::new(),
            parked_slots: Vec::new(),
            parked_free: Vec::new(),
            bytes_held: 0,
            bytes_max,
            last: None,
            stats: ReadStats::default(),
            broken: None,
        }
    }

    /// What the merge did so far.
    pub(crate) fn stats(&self) -> ReadStats {
        self.stats
    }

    /// The next item or damaged part; None when every stream is done. An item equal to the one before (two chunks
    /// claiming it after damage) is handed out once. A part that fails to load leaves the engine as it was: the next
    /// call tries it again. A stream giving a part out of order of first start ([Refused::PartsOutOfOrder]) fails
    /// this call and every later one, as does a part decoded again that no longer gives its next item
    /// ([Refused::PartChanged]).
    pub(crate) fn next(&mut self) -> Result<Option<Out>, StoreError> {
        if let Some(r) = self.broken {
            return Err(StoreError::Refused(r));
        }
        loop {
            while let Some(&Reverse((first, s))) = self.waiting.peek()
                && self.due().is_none_or(|k| first <= k.0)
            {
                let stream = self.streams.get_mut(s).expect("waiting names streams");
                // the stream is still waiting with the same first start when the load fails
                let loaded = stream.load()?;
                self.waiting.pop();
                if let Some(f) = stream.next_first() {
                    if f < first {
                        return Err(self.broken(Refused::PartsOutOfOrder { first: f, after: first }));
                    }
                    self.waiting.push(Reverse((f, s)));
                }
                match loaded {
                    Some(Loaded::Damaged { spans, damage }) => return Ok(Some(Out::Damaged { source: s, spans, damage })),
                    Some(Loaded::Items { items, open, again }) => self.hold(s, items, open, again),
                    None => {}
                }
            }
            if let Some(&Reverse((key, p))) = self.parked.peek()
                && self.loaded.peek().is_none_or(|Reverse((k, _))| key < *k)
            {
                let parked = self.parked_slots.get(p).and_then(Option::as_ref).expect("parked names parked parts");
                // the part stays parked when decoding it fails: the next call tries again
                let loaded = (parked.again.again)(parked.place)?;
                self.parked.pop();
                let parked = self.parked_slots.get_mut(p).and_then(Option::take).expect("peeked above");
                self.parked_free.push(p);
                self.bytes_held -= parked.bytes();
                match loaded {
                    Loaded::Items { items, .. } => {
                        if items.key(0).map(|(start, ordinal)| (start, parked.source, ordinal)) != Some(key) {
                            return Err(self.broken(Refused::PartChanged { at: key.0 }));
                        }
                        self.hold(parked.source, items, None, Some(parked.again));
                    }
                    Loaded::Damaged { spans, damage } => {
                        // what was handed out of it stays; the rest is a hole
                        let spans = spans.into_iter().map(|s| rest_of(s, key.0)).filter(|s| !s.is_instant()).collect();
                        return Ok(Some(Out::Damaged { source: parked.source, spans, damage }));
                    }
                }
                continue;
            }
            let Some(Reverse((key, slot))) = self.loaded.pop() else {
                return Ok(None);
            };
            let held = self.slots.get(slot).and_then(Option::as_ref).expect("loaded names held parts");
            if held.at > 0 && held.at.is_multiple_of(CHECK_ITEMS) && held.again.as_ref().is_some_and(|s| !(s.readable)()) {
                // found bad since it was decoded: let go, its rest decodes again to what its verdict answers now
                self.park(slot, key);
                continue;
            }
            let held = self.slots.get_mut(slot).and_then(Option::as_mut).expect("loaded names held parts");
            let (item, own) = (held.items.item(held.at), held.items.own(held.at));
            held.at += 1;
            let (source, open) = (held.source, held.open.clone());
            match held.key() {
                Some(k) => self.loaded.push(Reverse((k, slot))),
                None => {
                    self.release(slot);
                }
            }
            if self.last.replace(key) == Some(key) {
                continue;
            }
            self.stats.items += 1;
            return Ok(Some(Out::Item { source, item, open, own }));
        }
    }

    fn broken(&mut self, r: Refused) -> StoreError {
        self.broken = Some(r);
        StoreError::Refused(r)
    }

    /// The key of the next item of a held or parked part.
    fn due(&self) -> Option<Key> {
        let held = self.loaded.peek().map(|Reverse((k, _))| *k);
        let parked = self.parked.peek().map(|Reverse((k, _))| *k);
        match (held, parked) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn release(&mut self, slot: usize) -> Held {
        let held = self.slots.get_mut(slot).and_then(Option::take).expect("a held part");
        self.bytes_held -= held.bytes;
        self.free.push(slot);
        held
    }

    /// Hold `items` of `source`; past [Self::bytes_max], let go of the sealed parts whose next items come last, never
    /// the one just held.
    fn hold(&mut self, source: usize, items: ItemColumns, open: Option<Arc<OpenPart>>, again: Option<Sealed>) {
        if again.is_some() {
            self.stats.chunk_decodes += 1;
            self.stats.items_decoded += items.len() as u64;
            self.stats.bytes_read += items.block_bytes as u64;
            self.stats.bytes_decompressed += items.lz4_bytes as u64;
        }
        self.stats.decode_bytes_max = self.stats.decode_bytes_max.max(items.decode_bytes());
        let bytes = items.bytes();
        let held = Held { source, items, at: 0, bytes, open, again };
        let Some(first) = held.key() else { return };
        let slot = if let Some(i) = self.free.pop() {
            *self.slots.get_mut(i).expect("free names slots") = Some(held);
            i
        } else {
            self.slots.push(Some(held));
            self.slots.len() - 1
        };
        self.loaded.push(Reverse((first, slot)));
        self.bytes_held += bytes;
        // room for the next decode, as large as the largest so far
        while self.bytes_held.saturating_add(self.stats.decode_bytes_max) > self.bytes_max && self.park_last(slot) {}
        self.stats.parts_held_max = self.stats.parts_held_max.max(self.loaded.len());
        self.stats.bytes_held_max = self.stats.bytes_held_max.max(self.bytes_held);
    }

    /// Let go of the held sealed part, other than `keep`, whose next item comes last; false when there is none.
    fn park_last(&mut self, keep: usize) -> bool {
        let victim = self
            .loaded
            .iter()
            .filter(|Reverse((_, s))| *s != keep)
            .filter(|Reverse((_, s))| self.slots.get(*s).and_then(Option::as_ref).is_some_and(|h| h.again.is_some()))
            .max_by_key(|Reverse((k, _))| *k)
            .map(|Reverse((k, s))| (*k, *s));
        let Some((key, slot)) = victim else { return false };
        self.loaded.retain(|Reverse((_, s))| *s != slot);
        self.park(slot, key);
        true
    }

    /// Let go of held sealed part `slot`, out of `loaded` already, whose next item is `key`.
    fn park(&mut self, slot: usize, key: Key) {
        let held = self.release(slot);
        let parked = Parked {
            source: held.source,
            place: held.items.place(held.at),
            again: held.again.expect("only sealed parts are let go"),
        };
        self.bytes_held += parked.bytes();
        let p = if let Some(i) = self.parked_free.pop() {
            *self.parked_slots.get_mut(i).expect("free names parked slots") = Some(parked);
            i
        } else {
            self.parked_slots.push(Some(parked));
            self.parked_slots.len() - 1
        };
        self.parked.push(Reverse((key, p)));
        self.stats.parts_parked_max = self.stats.parts_parked_max.max(self.parked.len());
    }
}

/// The ticks from `tick` on, as far as `s` reaches.
fn rest_of(s: TickSpan, tick: i64) -> TickSpan {
    let from = eventfull_time::Tick(tick.max(s.start().0).min(s.end().0));
    TickSpan::new(from, s.end()).expect("from is within the span")
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;
    use eventfull_time::Tick;
    use proptest::prelude::*;

    fn span(a: i64, b: i64) -> TickSpan {
        TickSpan::new(Tick(a.min(b)), Tick(a.max(b))).expect("ordered")
    }

    /// The newest layer reaching `t`, by the definition.
    fn naive_owner(layers: &[(Option<TickSpan>, usize)], t: i64) -> Option<usize> {
        layers
            .iter()
            .rev()
            .find(|(r, _)| r.is_some_and(|r| r.start().0 <= t && t < r.end().0))
            .map(|(_, run)| *run)
    }

    fn item(start: i64, ordinal: u64) -> EventItem {
        EventItem {
            ordinal,
            start,
            end: start,
            flags: 0,
            payload: vec![],
            suspect: false,
        }
    }

    fn layers() -> impl Strategy<Value = Vec<(Option<TickSpan>, usize)>> {
        prop::collection::vec((prop::option::weighted(0.9, (-50i64..50, -50i64..50)), 0usize..4), 0..8)
            .prop_map(|v| v.into_iter().map(|(r, run)| (r.map(|(a, b)| span(a, b)), run)).collect())
    }

    /// No tick comes after the last, so no half-open span would hold it (FEED-7).
    #[test]
    fn the_last_tick_has_an_owner() {
        const LAST: i64 = i64::MAX;
        let run_at = |owned: &[Owned], t| owner_at(owned, t).map(|i| owned[i].run);
        let alone = owners(&[(Some(span(LAST, LAST)), 0)]);
        assert_eq!(run_at(&alone, LAST), Some(0), "a layer of that tick alone");
        assert_eq!(run_at(&alone, LAST - 1), None, "and of no other");
        assert!(owns_all(&alone, 0, LAST, LAST) && touches(&alone, 0, LAST, LAST), "an item there shows");

        let over = owners(&[(Some(span(10, LAST)), 0), (Some(span(LAST, LAST)), 1)]);
        assert_eq!(
            [10, LAST - 1, LAST].map(|t| run_at(&over, t)),
            [Some(0), Some(0), Some(1)],
            "the newer layer owns it"
        );
        assert!(owns_all(&over, 0, 10, LAST - 1) && !owns_all(&over, 0, 10, LAST), "the older one owns up to it");
        assert!(touches(&over, 1, 10, LAST) && !touches(&over, 1, 10, LAST - 1), "the newer one owns it alone");
        let all = [item(10, 0), item(LAST, 1), item(LAST, 2)];
        let kept = |run| {
            let mut items = all.to_vec();
            keep_owned(&mut items, &over, run);
            items
        };
        assert_eq!((kept(0), kept(1)), (all[..1].to_vec(), all[1..].to_vec()), "each run's own items");
        let under = owners(&[(Some(span(LAST, LAST)), 1), (Some(span(10, LAST)), 0)]);
        assert_eq!(run_at(&under, LAST), Some(0), "an older layer of the tick gives way");
    }

    proptest! {
        #[test]
        fn owners_match_the_newest_layer_at_every_tick(layers in layers()) {
            let owned = owners(&layers);
            for w in owned.windows(2) {
                prop_assert!(w[0].span.end() <= w[1].span.start(), "sorted and disjoint");
                prop_assert!(w[0].run != w[1].run || w[0].span.end() != w[1].span.start(), "neighbours joined");
            }
            for t in -55..55 {
                let got = owner_at(&owned, t).map(|i| owned[i].run);
                prop_assert_eq!(got, naive_owner(&layers, t), "tick {}", t);
            }
        }

        #[test]
        fn a_merge_keeps_owned_items_in_order(
            layers in layers(),
            parts in prop::collection::vec((0usize..4, prop::collection::vec(-55i64..55, 0..20)), 0..8),
        ) {
            let owned = owners(&layers);
            let mut naive = Vec::new();
            let mut sorted_parts = Vec::new();
            let mut ordinal = 0;
            for (run, starts) in parts {
                let mut items: Vec<EventItem> = starts.iter().map(|s| { ordinal += 1; item(*s, ordinal) }).collect();
                items.sort_by_key(|i| (i.start, i.ordinal));
                let whole = items.first().zip(items.last()).is_some_and(|(f, l)| owns_all(&owned, run, f.start, l.start));
                let before = items.clone();
                keep_owned(&mut items, &owned, run);
                if whole {
                    prop_assert_eq!(&items, &before, "a part owned whole keeps every item");
                }
                naive.extend(before.into_iter().filter(|i| naive_owner(&layers, i.start) == Some(run)).map(|i| (run, i)));
                sorted_parts.push((run, items));
            }
            naive.sort_by_key(|(run, i)| (i.start, *run, i.ordinal));
            // one stream per part: parts of one run overlap freely across streams
            let streams = |max| {
                let s = sorted_parts.iter().map(|(run, items)| Mem { run: *run, parts: vec![items.clone()].into() }).collect();
                Engine::new(s, max)
            };
            prop_assert_eq!(drain(streams(READ_ALLOC_BYTES_MAX_DEFAULT)), naive.clone());
            prop_assert_eq!(drain(streams(0)), naive.clone(), "one part held at a time");
            prop_assert_eq!(drain(streams(200)), naive);
        }

        #[test]
        fn overlapping_parts_of_one_stream_merge_in_order_within_the_bound(
            parts in prop::collection::vec(prop::collection::vec(-100i64..100, 1..30), 1..40),
            max in 0usize..2000,
        ) {
            let mut ordinal = 0;
            let mut parts: Vec<Vec<EventItem>> = parts
                .into_iter()
                .map(|starts| {
                    let mut items: Vec<EventItem> = starts.iter().map(|s| { ordinal += 1; item(*s, ordinal) }).collect();
                    items.sort_by_key(|i| (i.start, i.ordinal));
                    items
                })
                .collect();
            parts.sort_by_key(|p| p[0].start);
            let mut want: Vec<(i64, u64)> = parts.iter().flatten().map(|i| (i.start, i.ordinal)).collect();
            want.sort_unstable();
            let largest = parts.iter().map(|p| ItemColumns::from_items(p.clone(), 0).bytes()).max().unwrap_or(0);
            // a part let go still takes its place and what decodes it again, well under 256 bytes
            let parked = parts.len() * 256;
            let mut e = Engine::new(vec![Mem { run: 0, parts: parts.into() }], max);
            let mut got = Vec::new();
            while let Some(o) = e.next().expect("in memory") {
                if let Out::Item { item, .. } = o {
                    got.push((item.start, item.ordinal));
                }
            }
            prop_assert_eq!(got, want);
            let held = e.stats().bytes_held_max;
            prop_assert!(
                held <= max.max(largest) + parked,
                "held {} bytes of at most {} or one part, {}, and {} parked", held, max, largest, parked
            );
        }
    }

    /// Parts of one source in memory, in order.
    struct Mem {
        run: usize,
        parts: std::collections::VecDeque<Vec<EventItem>>,
    }

    impl PartStream for Mem {
        fn next_first(&mut self) -> Option<i64> {
            while self.parts.front().is_some_and(Vec::is_empty) {
                self.parts.pop_front();
            }
            self.parts.front().and_then(|p| p.first()).map(|i| i.start)
        }
        fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
            Ok(self.parts.pop_front().map(|items| {
                let copy = items.clone();
                let again: Again = Box::new(move |from| {
                    let rest = copy.get(from..).unwrap_or_default().to_vec();
                    Ok(Loaded::Items {
                        items: ItemColumns::from_items(rest, from),
                        open: None,
                        again: None,
                    })
                });
                Loaded::Items {
                    items: ItemColumns::from_items(items, 0),
                    open: None,
                    again: Some(Sealed { again, readable: Box::new(|| true) }),
                }
            }))
        }
    }

    fn drain(mut e: Engine<Mem>) -> Vec<(usize, EventItem)> {
        let mut out = Vec::new();
        while let Some(o) = e.next().expect("in memory") {
            if let Out::Item { source, item, .. } = o {
                out.push((e.streams[source].run, item));
            }
        }
        out
    }

    #[test]
    fn a_stream_of_ordered_parts_holds_one_at_a_time() {
        let parts: std::collections::VecDeque<Vec<EventItem>> =
            (0..100).map(|c| (0..10).map(|i| item(c * 10 + i, (c * 10 + i) as u64)).collect()).collect();
        let mut e = Engine::new(
            vec![Mem { run: 0, parts }, Mem { run: 1, parts: vec![vec![item(55, 0)]].into() }],
            READ_ALLOC_BYTES_MAX_DEFAULT,
        );
        let mut n = 0;
        while let Some(Out::Item { .. }) = e.next().expect("in memory") {
            n += 1;
        }
        assert_eq!(n, 1001);
        let stats = e.stats();
        assert!(stats.parts_held_max <= 2, "held {stats:?}");
        assert_eq!((stats.chunk_decodes, stats.items_decoded, stats.items), (101, 1001, 1001), "each decoded once");
    }

    #[test]
    fn overlapping_parts_of_one_stream_merge_in_order() {
        let a = vec![item(0, 0), item(1, 1), item(2, 2), item(9, 3)];
        let b = vec![item(1, 4), item(7, 5)];
        let c = vec![item(5, 6)];
        let starts: Vec<i64> = drain(Engine::new(vec![Mem { run: 0, parts: vec![a, b, c].into() }], READ_ALLOC_BYTES_MAX_DEFAULT))
            .into_iter()
            .map(|(_, i)| i.start)
            .collect();
        assert_eq!(starts, [0, 1, 1, 2, 5, 7, 9]);
    }

    /// [Mem] whose loads fail while `fails` is above zero, each failure taking one off.
    struct Flaky {
        mem: Mem,
        fails: usize,
    }

    impl PartStream for Flaky {
        fn next_first(&mut self) -> Option<i64> {
            self.mem.next_first()
        }
        fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
            if self.fails > 0 {
                self.fails -= 1;
                return Err(StoreError::Refused(Refused::Closed));
            }
            self.mem.load()
        }
    }

    #[test]
    fn a_failed_load_leaves_the_merge_where_it_was() {
        let a = Flaky {
            mem: Mem { run: 0, parts: vec![vec![item(0, 0), item(4, 1)]].into() },
            fails: 0,
        };
        let b = Flaky {
            mem: Mem { run: 1, parts: vec![vec![item(2, 0)]].into() },
            fails: 2,
        };
        let mut e = Engine::new(vec![a, b], READ_ALLOC_BYTES_MAX_DEFAULT);
        let start = |o: Option<Out>| match o {
            Some(Out::Item { item, .. }) => item.start,
            other => panic!("an item: {other:?}"),
        };
        assert_eq!(start(e.next().expect("first")), 0);
        assert!(e.next().is_err(), "b fails");
        assert!(e.next().is_err(), "and again");
        let rest: Vec<i64> = std::iter::from_fn(|| e.next().expect("b loads now")).map(|o| start(Some(o))).collect();
        assert_eq!(rest, [2, 4], "nothing lost, nothing twice");
    }

    #[test]
    fn parts_out_of_order_break_the_merge_for_good() {
        let parts = vec![vec![item(5, 0)], vec![item(3, 1)]];
        let mut e = Engine::new(vec![Mem { run: 0, parts: parts.into() }], READ_ALLOC_BYTES_MAX_DEFAULT);
        let want = StoreError::Refused(Refused::PartsOutOfOrder { first: 3, after: 5 });
        for _ in 0..3 {
            assert_eq!(e.next().map(|_| ()).expect_err("out of order").to_string(), want.to_string());
        }
    }

    /// One part whose decode again gives other items: what a chunk rewritten under a read would.
    struct Changing {
        part: Option<Vec<EventItem>>,
    }

    impl PartStream for Changing {
        fn next_first(&mut self) -> Option<i64> {
            self.part.as_ref().and_then(|p| p.first()).map(|i| i.start)
        }
        fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
            Ok(self.part.take().map(|items| {
                let moved: Vec<EventItem> = items.iter().map(|i| item(i.start + 1, i.ordinal)).collect();
                let again: Again = Box::new(move |from| {
                    let rest = moved.get(from..).unwrap_or_default().to_vec();
                    Ok(Loaded::Items {
                        items: ItemColumns::from_items(rest, from),
                        open: None,
                        again: None,
                    })
                });
                Loaded::Items {
                    items: ItemColumns::from_items(items, 0),
                    open: None,
                    again: Some(Sealed { again, readable: Box::new(|| true) }),
                }
            }))
        }
    }

    /// One part whose chunk is found bad while held: `bad` set from outside, as a verdict moved by another read.
    struct FoundBad {
        part: Option<Vec<EventItem>>,
        bad: Arc<std::sync::atomic::AtomicBool>,
    }

    impl PartStream for FoundBad {
        fn next_first(&mut self) -> Option<i64> {
            self.part.as_ref().and_then(|p| p.first()).map(|i| i.start)
        }
        fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
            Ok(self.part.take().map(|items| {
                let last = items.last().map_or(0, |i| i.start);
                let (bad, asked) = (self.bad.clone(), self.bad.clone());
                let again: Again = Box::new(move |_| {
                    assert!(bad.load(std::sync::atomic::Ordering::Relaxed), "decoded again only once found bad");
                    Ok(Loaded::Damaged { spans: vec![span(0, last + 1)], damage: Damage::new(0, 0, 1) })
                });
                Loaded::Items {
                    items: ItemColumns::from_items(items, 0),
                    open: None,
                    again: Some(Sealed {
                        again,
                        readable: Box::new(move || !asked.load(std::sync::atomic::Ordering::Relaxed)),
                    }),
                }
            }))
        }
    }

    /// Fails without the per-batch look at `readable` in [Engine::next]: every item comes out, no damage.
    #[test]
    fn a_held_part_found_bad_gives_its_rest_as_damage() {
        let bad = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let items: Vec<EventItem> = (0..3000).map(|i| item(i, i as u64)).collect();
        let mut e = Engine::new(vec![FoundBad { part: Some(items), bad: bad.clone() }], READ_ALLOC_BYTES_MAX_DEFAULT);
        let mut starts = Vec::new();
        let damaged = loop {
            match e.next().expect("in memory") {
                Some(Out::Item { item, .. }) => starts.push(item.start),
                Some(Out::Damaged { spans, .. }) => break spans,
                None => panic!("damage before the end, after {} items", starts.len()),
            }
            if starts.len() == 500 {
                bad.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        };
        let seen = (500usize.next_multiple_of(CHECK_ITEMS) as u64).cast_signed();
        assert_eq!(starts, (0..seen).collect::<Vec<_>>(), "the group in hand ends, then the look");
        assert_eq!(damaged, [span(seen, 3000)], "the rest is a hole");
        assert!(e.next().expect("in memory").is_none(), "nothing after");
    }

    #[test]
    fn a_part_that_changed_when_decoded_again_breaks_the_merge() {
        let a: Box<dyn PartStream> = Box::new(Changing { part: Some(vec![item(0, 0), item(10, 1), item(20, 2)]) });
        let b: Box<dyn PartStream> = Box::new(Mem { run: 1, parts: vec![vec![item(5, 0), item(15, 1)]].into() });
        // nothing fits: a is let go when b is held, and decoded again for its item at 10
        let mut e = Engine::new(vec![a, b], 0);
        let start = |o: Option<Out>| match o {
            Some(Out::Item { item, .. }) => item.start,
            other => panic!("an item: {other:?}"),
        };
        assert_eq!(start(e.next().expect("first")), 0);
        assert_eq!(start(e.next().expect("b's first")), 5);
        let want = StoreError::Refused(Refused::PartChanged { at: 10 }).to_string();
        for _ in 0..2 {
            assert_eq!(e.next().map(|_| ()).expect_err("changed").to_string(), want, "and for good");
        }
        assert_eq!(e.stats().chunk_decodes, 2, "a and b once each, the failed decode not counted");
    }
}
