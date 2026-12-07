//! A state track's puts, listed by the pieces' index entries and read on demand (TL-194).
//!
//! A block of state records has an index entry per record: its state track, its tick and its item's hash. An open
//! takes each put from its entry and reads no block of puts. A put found by a walk (a salvage, the piece a refresh walks
//! on) holds its item, as the walk read it.
//!
//! [ChainReader::state_at] orders a track's puts by tick from their entries alone and reads the block of the put in
//! force; the blocks read are kept decoded, up to [STATE_BLOCKS_BYTES_MAX]. A block that doesn't read, or that holds
//! no record its entry names, is damage from then on ([ChainReader::damage]): its puts are lost, and the answer is the
//! one an open that read every block gives. [ChainReader::items] and [ChainReader::event_reads] take a track's items
//! as a [StatePart]: their times from the entries, each payload read when a read reaches its item, so a lane's first
//! look reads the blocks of the items it shows. [ChainReader::state_records] reads every block of the track's puts.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_tape::index::IndexEntry;
use ww_tape::{Block, ByteSource, ItemHash, RecordTrack, Slot};

use super::{ChainReader, Damage, EventItem, StateAt, source_err, state_number};
use crate::error::StoreError;
use crate::live::OpenChunk;
use crate::sources::PieceSources;
use crate::sync::Guarded;

/// Bytes of the blocks of puts a reader keeps decoded, the least recently used let go past it.
pub(crate) const STATE_BLOCKS_BYTES_MAX: usize = 4 << 20;

/// Bytes a decoded record costs beside its item.
const RECORD_OVERHEAD_BYTES: usize = 64;

/// Where a block of puts is: its source, its offset in the source and its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BlockAt {
    source: usize,
    offset: u64,
    len: u32,
}

/// Where the blocks of puts read in one go may end, from the first one's start.
const STATE_SPAN_BYTES_MAX: u64 = 1 << 20;

/// Bytes of other blocks between two blocks of puts read in one go, at most.
const STATE_GAP_BYTES_MAX: u64 = 4096;

/// The puts named by `ks` from place `i` on whose blocks lie close after `first`, the block of put `ks[i]`, in one
/// source: the end of the run in `ks`, and where its last block ends.
fn near_blocks(puts: &[Put], ks: &[usize], i: usize, first: BlockAt) -> (usize, u64) {
    let mut to = first.offset + u64::from(first.len);
    let mut end = i + 1;
    while let Some(Put { at: PutAt::Block(b), .. }) = ks.get(end).and_then(|k| puts.get(*k)) {
        let b_end = b.offset + u64::from(b.len);
        if b.source != first.source
            || b.offset < first.offset
            || b.offset > to + STATE_GAP_BYTES_MAX
            || b_end - first.offset > STATE_SPAN_BYTES_MAX
        {
            break;
        }
        to = to.max(b_end);
        end += 1;
    }
    (end, to)
}

/// Where a put's item is.
#[derive(Debug, Clone)]
enum PutAt {
    /// Taken from a walked block
    Held(Arc<[u8]>),
    /// In a block of puts, not read at open
    Block(BlockAt),
    /// In a block the piece's index lists as lost
    Lost,
}

/// A put of a state track, in chain order.
#[derive(Debug, Clone)]
struct Put {
    tick: i64,
    hash: ItemHash,
    /// The number of the piece it is in
    piece: usize,
    at: PutAt,
}

/// The puts of every state track a reader reads, by track number, in chain order.
#[derive(Debug, Default, Clone)]
pub(crate) struct StatePuts {
    /// Shared with the [StatePart]s made of them, copied when changed while one is held
    tracks: BTreeMap<u32, Arc<Vec<Put>>>,
    /// Part of the chain whose state records are not known (a piece's index doesn't read or doesn't cover all of
    /// it, a salvage walk skipped bytes): any state may be missing
    pub(crate) unknown: bool,
}

impl StatePuts {
    /// Take the put index entry `e` lists, of piece number `piece` starting at byte `start` of source `source`, when
    /// it is a record of a state track `reads` names; `lost` when the piece's index lists its block as lost.
    pub(crate) fn listed(&mut self, (piece, source, start): (usize, usize, u64), e: &IndexEntry, lost: bool, reads: impl Fn(u32) -> bool) {
        let Some(s) = e.state() else { return };
        let (Slot::State { track } | Slot::Keyed { track, .. }) = s.slot else {
            return;
        };
        if !reads(track.get()) {
            return;
        }
        let at = if lost {
            PutAt::Lost
        } else {
            PutAt::Block(BlockAt { source, offset: start.saturating_add(e.offset), len: e.len })
        };
        Arc::make_mut(self.tracks.entry(track.get()).or_default()).push(Put { tick: s.ticks, hash: s.hash, piece, at });
    }

    /// Take a put of track `number` at `tick` of piece number `piece`, its item `item` read by a walk.
    pub(crate) fn held(&mut self, number: u32, tick: i64, item: &[u8], piece: usize) {
        let put = Put {
            tick,
            hash: ItemHash::of(item),
            piece,
            at: PutAt::Held(Arc::from(item)),
        };
        Arc::make_mut(self.tracks.entry(number).or_default()).push(put);
    }

    /// Whether the chain lost a put, by the indexes, or has puts not known at all.
    pub(crate) fn any_lost(&self) -> bool {
        self.unknown || self.tracks.values().flat_map(|p| p.iter()).any(|p| matches!(p.at, PutAt::Lost))
    }

    /// The puts of each track, by number.
    pub(crate) fn counts(&self) -> BTreeMap<u32, usize> {
        self.tracks.iter().map(|(n, p)| (*n, p.len())).collect()
    }

    /// Keep the first `counts` puts of each track ([Self::counts]), none of those it doesn't name.
    pub(crate) fn truncate(&mut self, counts: &BTreeMap<u32, usize>) {
        self.tracks.retain(|n, p| match counts.get(n) {
            Some(len) => {
                if p.len() > *len {
                    Arc::make_mut(p).truncate(*len);
                }
                true
            }
            None => false,
        });
    }

    /// The puts of track `number`, in chain order.
    fn of(&self, number: u32) -> Arc<Vec<Put>> {
        self.tracks.get(&number).cloned().unwrap_or_default()
    }

    /// Drop the puts of the pieces numbered below `piece`; the numbers of the tracks that lost some.
    pub(crate) fn drop_before(&mut self, piece: usize) -> Vec<u32> {
        let mut changed = Vec::new();
        self.tracks.retain(|n, puts| {
            // in chain order: those of the pieces dropped come first
            let k = puts.partition_point(|p| p.piece < piece);
            if k > 0 {
                changed.push(*n);
                Arc::make_mut(puts).drain(..k);
            }
            !puts.is_empty()
        });
        changed
    }
}

/// A block of puts read and decoded: its records of data tracks as (track, tick, item), by track and tick.
#[derive(Debug)]
struct PutsBlock {
    records: Vec<(u32, i64, Arc<[u8]>)>,
    bytes: usize,
}

impl PutsBlock {
    /// The block of puts `bytes`; None when it doesn't read.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let block = Block::read(bytes).ok()?;
        let mut buf = Vec::new();
        let block = block.decode(&mut buf).ok()?;
        let mut records: Vec<(u32, i64, Arc<[u8]>)> = Vec::new();
        for r in block.records() {
            let r = r.ok()?;
            if let (Some(at), RecordTrack::Data(track)) = (r.at, r.track) {
                records.push((track.get(), at.ticks, Arc::from(r.item)));
            }
        }
        records.sort_by_key(|(track, tick, _)| (*track, *tick));
        let bytes = records.iter().map(|r| r.2.len() + RECORD_OVERHEAD_BYTES).sum();
        Some(Self { records, bytes })
    }

    /// The item of the record of track `number` at `tick` whose hash is `hash`.
    fn find(&self, number: u32, tick: i64, hash: ItemHash) -> Option<&Arc<[u8]>> {
        let from = self.records.partition_point(|(n, t, _)| (*n, *t) < (number, tick));
        let records = self.records.get(from..).unwrap_or_default();
        records
            .iter()
            .take_while(|(n, t, _)| (*n, *t) == (number, tick))
            .find(|(_, _, item)| ItemHash::of(item) == hash)
            .map(|(_, _, item)| item)
    }
}

/// A state track's puts that are not known lost as (start, place in the track's puts), in order of start, then write
/// order, a put again right after itself (a copy, or at a new piece's start) once; and the puts known lost as (tick,
/// hash), by tick.
#[derive(Debug)]
struct Order {
    items: Vec<(i64, usize)>,
    lost: Vec<(i64, ItemHash)>,
}

impl Order {
    /// The order of `puts`, those of the blocks `lost` lost.
    fn of(puts: &[Put], lost: &BTreeSet<BlockAt>) -> Self {
        let mut items = Vec::new();
        let mut gone = Vec::new();
        let mut last = None;
        for (k, p) in puts.iter().enumerate() {
            let is_lost = match &p.at {
                PutAt::Lost => true,
                PutAt::Block(b) => lost.contains(b),
                PutAt::Held(_) => false,
            };
            if is_lost {
                gone.push((p.tick, p.hash));
                continue;
            }
            if last == Some((p.tick, p.hash)) {
                continue;
            }
            last = Some((p.tick, p.hash));
            items.push((p.tick, k));
        }
        // places ascend: sorted by start alone, the order found stays
        items.sort_by_key(|(start, _)| *start);
        gone.sort_by_key(|(tick, _)| *tick);
        Self { items, lost: gone }
    }
}

/// A state track's items as an open part: their starts from the puts' index entries, in order of start, then write
/// order, and no payload: [ChainReader::state_payload] reads one, [ChainReader::state_part_items] those of a range.
#[derive(Debug)]
pub(crate) struct StatePart {
    /// The items' starts and ends (the same), no flags and no payload
    pub(crate) times: Arc<OpenChunk>,
    /// Ordinals of the items a lost block of puts may end early, sorted
    pub(crate) suspect: Vec<u64>,
    number: u32,
    puts: Arc<Vec<Put>>,
    order: Arc<Order>,
}

impl StatePart {
    /// The ordinals of the items that `range` holds (all of them for None), by `holds`: whether a start is in it.
    fn window(&self, range: Option<TickSpan>, instant: bool) -> Range<usize> {
        let starts = &self.times.starts;
        let Some(r) = range else { return 0..starts.len() };
        let lo = starts.partition_point(|s| *s < r.start().0);
        let hi = if instant && r.is_instant() {
            starts.partition_point(|s| *s <= r.start().0)
        } else {
            starts.partition_point(|s| *s < r.end().0)
        };
        lo..hi.max(lo)
    }
}

/// What a reader's state reads keep: the blocks of puts read, the blocks found lost, each track's order.
#[derive(Debug, Default)]
pub(crate) struct StateReads {
    /// Blocks read, decoded, with when each was last used
    blocks: BTreeMap<BlockAt, (Arc<PutsBlock>, u64)>,
    /// [Self::blocks] by when each was last used, the least recently used first
    by_use: BTreeMap<u64, BlockAt>,
    bytes: usize,
    uses: u64,
    /// Blocks of puts that didn't read when a read needed them
    lost: BTreeSet<BlockAt>,
    /// Each state track's order, by number: made on first ask, dropped when its puts change
    orders: BTreeMap<u32, Arc<Order>>,
}

impl StateReads {
    /// Drop the orders made: the puts changed.
    pub(crate) fn changed(&mut self) {
        self.orders.clear();
    }

    /// Drop what is kept of the sources numbered below `first`.
    pub(crate) fn drop_before(&mut self, first: usize) {
        self.blocks.retain(|b, _| b.source >= first);
        self.by_use.retain(|_, b| b.source >= first);
        self.bytes = self.blocks.values().map(|(b, _)| b.bytes).sum();
        self.lost.retain(|b| b.source >= first);
        self.orders.clear();
    }

    /// Whether a read found a block of puts lost.
    pub(crate) fn any_lost(&self) -> bool {
        !self.lost.is_empty()
    }

    /// The block at `at` kept, marked used.
    fn get(&mut self, at: BlockAt) -> Option<Arc<PutsBlock>> {
        self.uses += 1;
        let uses = self.uses;
        let (b, used) = self.blocks.get_mut(&at)?;
        self.by_use.remove(used);
        *used = uses;
        self.by_use.insert(uses, at);
        Some(Arc::clone(b))
    }

    /// Keep `block` read at `at`, letting the least recently used go past [STATE_BLOCKS_BYTES_MAX].
    fn keep(&mut self, at: BlockAt, block: Arc<PutsBlock>) {
        self.remove(at);
        self.uses += 1;
        self.bytes += block.bytes;
        self.blocks.insert(at, (block, self.uses));
        self.by_use.insert(self.uses, at);
        while self.bytes > STATE_BLOCKS_BYTES_MAX && self.blocks.len() > 1 {
            let Some((_, oldest)) = self.by_use.first_key_value() else { break };
            let oldest = *oldest;
            self.remove(oldest);
        }
    }

    /// Let the block at `at` go, if kept.
    fn remove(&mut self, at: BlockAt) {
        if let Some((b, used)) = self.blocks.remove(&at) {
            self.by_use.remove(&used);
            self.bytes -= b.bytes;
        }
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The item in force at tick `at` of state events track `track`: of the items starting at or before `at`, the
    /// one with the newest start, the last written of those with the same start. Not [whole](StateAt::whole) when a
    /// block of puts that didn't read may have held a newer one. None when the track is not a state events track.
    ///
    /// The puts are ordered by their index entries: the read reads the block of the put in force and keeps it. A
    /// block that doesn't read is damage, its puts lost, and the put before it is read instead.
    ///
    /// # Errors
    ///
    /// A source failed: the next read reads its block again.
    pub fn state_at(&self, track: TrackId, at: Tick) -> Result<Option<StateAt>, StoreError> {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        let puts = self.puts.of(number);
        // each pass that finds a block lost reads again over the order without it
        loop {
            let found = self.lost_found();
            let order = self.put_order(number);
            let n = order.items.partition_point(|(start, _)| *start <= at.0);
            let mut best = None;
            if let Some(&(start, k)) = n.checked_sub(1).and_then(|i| order.items.get(i)) {
                let Some(item) = self.put_item(number, &puts, k)? else { continue };
                // where the item's state ends matters only where a lost put may end it early
                let mut until = i64::MAX;
                if !order.lost.is_empty() {
                    let next = order.items.partition_point(|(s, _)| *s <= start);
                    if let Some((s, k)) = order.items.get(next) {
                        if self.put_item(number, &puts, *k)?.is_none() {
                            continue;
                        }
                        until = s - 1;
                    }
                }
                let suspect = self.put_hides(number, &puts, &order, Some(start), until)?;
                best = Some(EventItem {
                    ordinal: (n - 1) as u64,
                    start,
                    end: start,
                    flags: 0,
                    payload: item.to_vec(),
                    suspect,
                });
            }
            let whole = !self.put_hides(number, &puts, &order, best.as_ref().map(|b| b.start), at.0)?;
            if self.lost_found() == found {
                return Ok(Some(StateAt { item: best, whole }));
            }
        }
    }

    /// The puts of state track `number` whose blocks read, as (tick, item), in the order found: every block of its
    /// puts read.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub fn state_records(&self, number: u32) -> Result<Vec<(i64, Vec<u8>)>, StoreError> {
        let puts = self.puts.of(number);
        let ks: Vec<usize> = (0..puts.len()).collect();
        let items = self.read_puts(number, &puts, &ks)?;
        Ok(puts.iter().zip(items).filter_map(|(p, item)| Some((p.tick, item?.to_vec()))).collect())
    }

    /// The items of the puts `ks` names of `puts`, track `number`'s, read in runs of nearby blocks and not kept: None
    /// for one lost, its block found lost now if it doesn't read.
    fn read_puts(&self, number: u32, puts: &[Put], ks: &[usize]) -> Result<Vec<Option<Arc<[u8]>>>, StoreError> {
        let mut out = Vec::with_capacity(ks.len());
        let mut i = 0;
        while let Some(&k) = ks.get(i) {
            let Some(PutAt::Block(first)) = puts.get(k).map(|p| &p.at) else {
                out.push(self.put_item(number, puts, k)?);
                i += 1;
                continue;
            };
            let first = *first;
            let (end, to) = near_blocks(puts, ks, i, first);
            let run = ks.get(i..end).unwrap_or_default();
            let Ok(span) = usize::try_from(to - first.offset) else {
                // more than this machine holds in one buffer: block by block
                for &j in run {
                    out.push(self.put_item(number, puts, j)?);
                }
                i = end;
                continue;
            };
            let src = self.sources.open(first.source)?;
            let mut bytes = vec![0; span];
            src.read_at(first.offset, &mut bytes).map_err(source_err)?;
            let mut last: Option<(BlockAt, Option<PutsBlock>)> = None;
            for &j in run {
                let Some(Put { at: PutAt::Block(at), tick, hash, .. }) = puts.get(j) else {
                    out.push(None);
                    continue;
                };
                let at = *at;
                if last.as_ref().is_none_or(|(b, _)| *b != at) {
                    let lost = self.state_reads.held("no panic holds the state reads").lost.contains(&at);
                    let from = usize::try_from(at.offset - first.offset).ok();
                    let held = from.and_then(|f| bytes.get(f..f.checked_add(at.len as usize)?));
                    let block = if lost { None } else { held.and_then(PutsBlock::decode) };
                    if block.is_none() && !lost {
                        self.block_lost(at);
                    }
                    last = Some((at, block));
                }
                let block = last.as_ref().and_then(|(_, b)| b.as_ref());
                match block.map(|b| b.find(number, *tick, *hash)) {
                    Some(Some(item)) => out.push(Some(Arc::clone(item))),
                    Some(None) => {
                        // the entry names a record the block doesn't hold: the block is not the one indexed
                        self.block_lost(at);
                        last = Some((at, None));
                        out.push(None);
                    }
                    None => out.push(None),
                }
            }
            i = end;
        }
        Ok(out)
    }

    /// The items of state events track `track` that start in `range` (all of them for None), as an open that read
    /// every block lists them ([super::state_items]): the blocks of their puts read; None for a track that is not one.
    pub(super) fn state_items(&self, track: TrackId, range: Option<TickSpan>) -> Result<Option<Vec<EventItem>>, StoreError> {
        let Some(part) = self.state_part(track)? else { return Ok(None) };
        let (_, items) = self.state_part_items(track, Arc::new(part), range, false)?;
        Ok(Some(items))
    }

    /// The items of `part`, state events track `track`'s, that `range` holds (all for None; `instant`: an instant
    /// range holds the items starting at it), their puts' blocks read; and the part they are numbered by: a fresh one
    /// when a block found lost changed the order.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(crate) fn state_part_items(
        &self,
        track: TrackId,
        mut part: Arc<StatePart>,
        range: Option<TickSpan>,
        instant: bool,
    ) -> Result<(Arc<StatePart>, Vec<EventItem>), StoreError> {
        loop {
            let found = self.lost_found();
            let window = part.window(range, instant);
            let ks: Vec<usize> = part.order.items.get(window.clone()).unwrap_or_default().iter().map(|(_, k)| *k).collect();
            let read = self.read_puts(part.number, &part.puts, &ks)?;
            if self.lost_found() == found {
                let starts = part.times.starts.get(window.clone()).unwrap_or_default();
                let items = window
                    .zip(starts)
                    .zip(read)
                    .filter_map(|((n, start), payload)| {
                        let ordinal = n as u64;
                        Some(EventItem {
                            ordinal,
                            start: *start,
                            end: *start,
                            flags: 0,
                            payload: payload?.to_vec(),
                            suspect: part.suspect.binary_search(&ordinal).is_ok(),
                        })
                    })
                    .collect();
                return Ok((part, items));
            }
            // a block found lost: its puts leave the order, the items around them may be suspect
            match self.state_part(track)? {
                Some(fresh) => part = Arc::new(fresh),
                None => return Ok((part, Vec::new())),
            }
        }
    }

    /// The items of state events track `track` as an open part, from the puts' entries: only the blocks of copies of
    /// puts known lost are read, to tell which items are suspect. None for a track that is not one.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(crate) fn state_part(&self, track: TrackId) -> Result<Option<StatePart>, StoreError> {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        let puts = self.puts.of(number);
        loop {
            let found = self.lost_found();
            let order = self.put_order(number);
            let mut suspect = Vec::new();
            if self.puts.unknown {
                suspect.extend(0..order.items.len() as u64);
            } else if !order.lost.is_empty() {
                for (n, (start, _)) in order.items.iter().enumerate() {
                    let next = order.items.partition_point(|(s, _)| s <= start);
                    let until = order.items.get(next).map_or(i64::MAX, |(s, _)| s - 1);
                    if self.put_hides(number, &puts, &order, Some(*start), until)? {
                        suspect.push(n as u64);
                    }
                }
            }
            if self.lost_found() != found {
                continue;
            }
            let starts: Vec<i64> = order.items.iter().map(|(s, _)| *s).collect();
            let times = OpenChunk {
                ends: starts.clone(),
                flags: vec![0; starts.len()],
                starts,
                ..OpenChunk::default()
            };
            return Ok(Some(StatePart { times: Arc::new(times), suspect, number, puts, order }));
        }
    }

    /// The payload of item `ordinal` of `part`, its block read and kept; None for no such item.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged]: the block of its put doesn't read, or holds no such record; a source failed.
    pub(crate) fn state_payload(&self, part: &StatePart, ordinal: usize) -> Result<Option<Arc<[u8]>>, StoreError> {
        let Some((_, k)) = part.order.items.get(ordinal) else {
            return Ok(None);
        };
        if let Some(item) = self.put_item(part.number, &part.puts, *k)? {
            return Ok(Some(item));
        }
        let damage = match part.puts.get(*k).map(|p| &p.at) {
            Some(PutAt::Block(at)) => Damage::new(at.source, at.offset, u64::from(at.len)),
            // a held put reads and a lost one is no item: never
            _ => Damage::new(0, 0, 0),
        };
        Err(StoreError::Damaged(damage))
    }

    /// Whether the chain lost a state record, by the indexes or by a read.
    pub(super) fn states_lost(&self) -> bool {
        self.puts.any_lost() || self.state_reads.held("no panic holds the state reads").any_lost()
    }

    /// How many blocks of puts reads found lost: a read that saw it change reads again.
    fn lost_found(&self) -> usize {
        self.state_reads.held("no panic holds the state reads").lost.len()
    }

    /// The order of state track `number`'s puts, kept.
    fn put_order(&self, number: u32) -> Arc<Order> {
        let mut reads = self.state_reads.held("no panic holds the state reads");
        if let Some(order) = reads.orders.get(&number) {
            return Arc::clone(order);
        }
        let puts = self.puts.of(number);
        let order = Arc::new(Order::of(&puts, &reads.lost));
        reads.orders.insert(number, Arc::clone(&order));
        order
    }

    /// Whether a put known lost of track `number` may be the item in force at `to` instead of one starting at `from`
    /// (None: no item): one starting in `from..=to` with no copy (its tick and item) that reads. Any may when the chain
    /// has state records not known at all.
    fn put_hides(&self, number: u32, puts: &[Put], order: &Order, from: Option<i64>, to: i64) -> Result<bool, StoreError> {
        if self.puts.unknown {
            return Ok(true);
        }
        let first = order.lost.partition_point(|(tick, _)| from.is_some_and(|f| *tick < f));
        for (tick, hash) in order.lost.get(first..).unwrap_or_default().iter().take_while(|(tick, _)| *tick <= to) {
            let lo = order.items.partition_point(|(s, _)| s < tick);
            let hi = order.items.partition_point(|(s, _)| s <= tick);
            let mut kept = false;
            for (_, k) in order.items.get(lo..hi).unwrap_or_default() {
                if puts.get(*k).is_some_and(|p| p.hash == *hash) && self.put_item(number, puts, *k)?.is_some() {
                    kept = true;
                    break;
                }
            }
            if !kept {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The item of put `k` of `puts`, track `number`'s; None when it is lost, its block found lost now if it doesn't
    /// read.
    fn put_item(&self, number: u32, puts: &[Put], k: usize) -> Result<Option<Arc<[u8]>>, StoreError> {
        let p = puts.get(k).expect("k names a put of the track");
        let at = match &p.at {
            PutAt::Held(item) => return Ok(Some(Arc::clone(item))),
            PutAt::Lost => return Ok(None),
            PutAt::Block(at) => *at,
        };
        let Some(block) = self.puts_block(at)? else { return Ok(None) };
        if let Some(item) = block.find(number, p.tick, p.hash) {
            return Ok(Some(Arc::clone(item)));
        }
        // the entry names a record the block doesn't hold: the block is not the one indexed
        self.block_lost(at);
        Ok(None)
    }

    /// The block of puts at `at`, read on first ask; None when it doesn't read, found lost now or before.
    fn puts_block(&self, at: BlockAt) -> Result<Option<Arc<PutsBlock>>, StoreError> {
        {
            let mut reads = self.state_reads.held("no panic holds the state reads");
            if reads.lost.contains(&at) {
                return Ok(None);
            }
            if let Some(b) = reads.get(at) {
                return Ok(Some(b));
            }
        }
        let src = self.sources.open(at.source)?;
        let mut buf = vec![0; at.len as usize];
        src.read_at(at.offset, &mut buf).map_err(source_err)?;
        let Some(block) = PutsBlock::decode(&buf) else {
            self.block_lost(at);
            return Ok(None);
        };
        let block = Arc::new(block);
        self.state_reads.held("no panic holds the state reads").keep(at, Arc::clone(&block));
        Ok(Some(block))
    }

    /// Note the block of puts at `at` as lost, and as damage.
    fn block_lost(&self, at: BlockAt) {
        {
            let mut reads = self.state_reads.held("no panic holds the state reads");
            reads.lost.insert(at);
            reads.remove(at);
            reads.orders.clear();
        }
        self.page_failed(Damage::new(at.source, at.offset, u64::from(at.len)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(bytes: usize) -> Arc<PutsBlock> {
        Arc::new(PutsBlock { records: Vec::new(), bytes })
    }

    fn at(offset: u64) -> BlockAt {
        BlockAt { source: 0, offset, len: 1 }
    }

    /// The blocks kept stay within [STATE_BLOCKS_BYTES_MAX], the least recently used let go first.
    #[test]
    fn the_blocks_kept_are_bounded() {
        let mut reads = StateReads::default();
        let quarter = STATE_BLOCKS_BYTES_MAX / 4;
        for k in 0..4 {
            reads.keep(at(k), block(quarter));
        }
        assert!(reads.get(at(0)).is_some(), "four quarters fit");
        reads.keep(at(4), block(quarter));
        assert!(reads.bytes <= STATE_BLOCKS_BYTES_MAX, "{} bytes kept", reads.bytes);
        assert!(reads.get(at(1)).is_none(), "the least recently used let go");
        assert!(reads.get(at(0)).is_some(), "a block used since stays");
        reads.keep(at(9), block(2 * STATE_BLOCKS_BYTES_MAX));
        assert!(reads.get(at(9)).is_some(), "a block over the bound alone is kept while it is the last read");
        assert_eq!(reads.blocks.len(), 1);
    }
}
