//! An events track being written through its handle, [EventsWriter]: its open chunk shared with readers
//! ([LiveTrack]), and the encoding of sealed items into chunk blocks of the shared chain.

use std::sync::Arc;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::Tick;
use ww_tape::chunk::chunk_len;
use ww_tape::lz4::lz4_max_len;
use ww_tape::payloads::EncodedPayloads;
use ww_tape::times::{EncodedRelation, EncodedTimes};
use ww_tape::{BlockKind, ChunkHead, ColumnSpec, EndMode, Ends, EventFields, EventsDef, MAX_BLOCK_LEN, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::EventTree;

/// An events chunk head: what a chunk's length is measured with (an events chunk carries no grid).
const EVENTS_HEAD: ChunkHead = ChunkHead {
    kind: BlockKind::Events,
    track_id: ww_tape::TrackId::new(0),
    track_number: ww_tape::TrackNum::MIN,
    first_item: ww_tape::ItemNum::ZERO,
    count: 1,
    first_tick: 0,
    last_tick: 0,
    latest_end: 0,
    time_mode: 0,
    end_mode: EndMode::Absent,
    grid: None,
    tile: ww_tape::TileCoords::NONE,
    level: 0,
};

use crate::describe::Scope;
use crate::error::{CodecError, ItemRule, Refused, StoreError};
use crate::live::{ChunkLoc, LiveTrack, OpenChunk, Sealed, TrackRules};
use crate::project::run::Sends;
use crate::read::LeafNode;
use crate::read::chunk::group_sums_of;
use crate::relations::{StoredValues, backfill_def};
use crate::write::{CHUNK_ITEMS_MAX, Core, Parked, Shared};

/// One events track's writer: what its handle holds, and the run while no handle does.
pub(crate) struct EventTrack {
    pub id: u64,
    pub number: u32,
    pub kind: EventsDef,
    /// A backfill run's track: items in any order, chunks that may overlap, no item tree
    pub unordered: bool,
    /// A state track ([ww_tape::TrackRepeat::State]): each item is put as the track's state from then on, in no chunk
    pub state: bool,
    /// The definition, for a backfill run's own copy of the track
    pub def: TrackDefOwned,
    /// The relations its items carry values of
    pub stored: StoredValues,
    /// Item number of the open chunk's first item
    pub next_item: u64,
    /// The reorder window W: an open item is final once W later items exist, at once when W is 0
    pub window: u32,
    /// Start of the newest final item, sealed or open: an item starting before it is late
    pub final_last: Option<i64>,
    /// The open chunk and the sealed chunks, shared with readers
    pub live: Arc<LiveTrack>,
    /// The backfill run's handle of this track, taken with the first late item
    pub backfill: Option<Box<EventsWriter>>,
    /// Where its chunks go in a project file; None for a run in a folder or in memory, whose chunks go to the shared
    /// chain
    pub out: Option<crate::project::run::TrackOut>,
}

/// Items of a batch encoded as one chunk block, written under the shared lock.
struct Prepared {
    times: EncodedTimes,
    payloads: EncodedPayloads,
    relations: Vec<EncodedRelation>,
    len: usize,
    from: usize,
    to: usize,
}

/// How many of the first `front` items of `open`, whose payloads are `front_bytes`, to seal for the byte cap: the
/// fewest whose payloads reach `chunk_bytes`, 0 when all `front` together don't. Only a seal walks the items it takes.
fn front_reaching(open: &OpenChunk, (front, front_bytes): (usize, usize), chunk_bytes: usize) -> usize {
    if front_bytes < chunk_bytes {
        return 0;
    }
    let mut bytes = 0usize;
    for (i, n) in open.lengths.iter().take(front).enumerate() {
        bytes += *n as usize;
        if bytes >= chunk_bytes {
            return i + 1;
        }
    }
    front
}

impl EventTrack {
    pub fn fields(&self) -> EventFields {
        EventFields {
            flags: self.kind.flags,
            latest_end: self.kind.ends == Ends::Spans,
        }
    }

    /// Append an item with its relation values; see [EventsWriter::push_related].
    fn push(&mut self, shared: &Shared, (start, end, flags, payload): (Tick, Tick, u32, &[u8]), values: &[u64]) -> Result<(), StoreError> {
        let track = self.number;
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        if values.len() != self.stored.len() {
            return Err(bad(ItemRule::RelationValues { want: self.stored.len(), given: values.len() }));
        }
        if end < start {
            return Err(bad(ItemRule::EndsBeforeStart));
        }
        if self.kind.ends == Ends::Instants && end != start {
            return Err(bad(ItemRule::SpanOnInstants));
        }
        if !self.kind.flags && flags != 0 {
            return Err(bad(ItemRule::FlagsWithout));
        }
        if u32::try_from(payload.len()).is_err() {
            return Err(bad(ItemRule::TooLarge { len: payload.len() }));
        }
        if self.state {
            let put = match self.out.as_mut() {
                Some(out) => out.put(start.0, payload)?,
                None => shared.core().put_state(shared, track, start.0, payload)?,
            };
            if put {
                // a put before the newest stays in the run, read by tick, but changes the state in force over a
                // stretch a reader may have read already: it is counted late
                if self.final_last.is_some_and(|last| start.0 < last) {
                    self.live.count_late();
                }
                self.final_last = Some(start.0).max(self.final_last);
                // readers in this process see the item as open: it is never sealed into a chunk
                self.live.insert((start.0, end.0, flags, payload), &[], None)?;
            }
            return shared.flush_log_if_due();
        }
        if !self.unordered && self.final_last.is_some_and(|last| start.0 < last) {
            return self.push_late(shared, (start, end, flags, payload), values);
        }
        // an item that may not fit a block with others must at least fit one alone; the window holds it like any other
        if lz4_max_len(payload.len()) >= MAX_BLOCK_LEN / 2 && !item_fits(self.kind, (start.0, end.0, flags, payload), &self.stored, values)?
        {
            return Err(bad(ItemRule::TooLarge { len: payload.len() }));
        }
        let log = shared.log_at();
        let inserted = self.live.insert((start.0, end.0, flags, payload), values, log.as_ref())?;
        self.final_last = inserted.final_last.max(self.final_last);
        let chunk = shared.options.chunk_items.clamp(1, CHUNK_ITEMS_MAX) as usize;
        // the newest `window` items stay open for items out of order
        let front = inserted.len.saturating_sub(self.window as usize);
        let seal = if front >= chunk {
            chunk
        } else {
            let chunk_bytes = shared.options.chunk_bytes;
            if inserted.front_bytes < chunk_bytes {
                0
            } else {
                self.live.with_open(|o| front_reaching(o, (front, inserted.front_bytes), chunk_bytes))
            }
        };
        if seal > 0 {
            if let Some(log) = log.as_ref() {
                self.live.check_fast(log, seal)?;
            }
            self.seal_front(shared, seal)?;
        }
        shared.flush_log_if_due()
    }

    /// Append a late item to the backfill run's handle of this track, taken with the first one, and count it.
    /// A run kept in memory has no backfill run: the item is refused, and counted apart.
    fn push_late(&mut self, shared: &Shared, item: (Tick, Tick, u32, &[u8]), values: &[u64]) -> Result<(), StoreError> {
        if self.backfill.is_none() {
            let b = match shared.backfill() {
                Ok(b) => b,
                Err(e @ StoreError::Refused(Refused::LateInMemory)) => {
                    self.live.count_refused_late();
                    return Err(e);
                }
                Err(e) => return Err(e),
            };
            let h = match b.take_events(self.number) {
                Some(h) => h,
                None if b.has_track(self.number) => return Err(StoreError::Refused(Refused::TrackHeld { number: self.number })),
                None => {
                    let id = crate::describe::track_def_id(&self.def);
                    if let Some(hints) = shared.hints(id) {
                        b.hint(id, hints)?;
                    }
                    EventsWriter::add(&b, &backfill_def(&self.def), None, self.window)?
                }
            };
            self.backfill = Some(Box::new(h));
        }
        self.live.count_late();
        let (start, end, flags, payload) = item;
        self.backfill.as_mut().expect("taken above").push_related(start, end, flags, payload, values)
    }

    /// Seal the whole open chunk, and the backfill handle's.
    pub fn seal_all(&mut self, shared: &Shared) -> Result<(), StoreError> {
        if self.state {
            // its items are in the files as puts already
            return Ok(());
        }
        if let Some(b) = self.backfill.as_mut() {
            b.seal()?;
        }
        let n = self.live.with_open(OpenChunk::len);
        self.seal_front(shared, n)
    }

    /// Seal the oldest `n` items of the open chunk. They are copied out and encoded while readers still see them
    /// open; the chunks are written under the shared lock, the piece cut first when the policy says so; then, in one
    /// short critical section of the track, the items leave the open chunk and their chunks join the sealed ones.
    fn seal_front(&mut self, shared: &Shared, n: usize) -> Result<(), StoreError> {
        if n == 0 {
            return Ok(());
        }
        let batch = self.live.take_front(n);
        let chunks = match self.write_front(shared, &batch) {
            Ok(c) => c,
            Err(e) => {
                self.live.seal_failed();
                return Err(e);
            }
        };
        self.live.sealed(n, chunks, shared.log_at().map(|l| l.now));
        // a flush seals open items that were not final yet
        self.final_last = batch.starts.last().copied().max(self.final_last);
        self.next_item += n as u64;
        Ok(())
    }

    /// Write `batch`, items that never were open, as chunks now, under the shared lock `core` the caller holds: the
    /// store's own track, written at a cut or a checkpoint. The caller made room for them.
    pub(crate) fn write_now(&mut self, core: &mut Core, batch: &OpenChunk) -> Result<(), StoreError> {
        let mut prepared = Vec::new();
        self.prepare(batch, 0, batch.len(), &mut prepared)?;
        let mut chunks = Vec::with_capacity(prepared.len());
        for p in &prepared {
            if self.out.is_some() {
                chunks.push(self.send_out(batch, p)?);
            } else {
                chunks.push(self.commit(core, batch, p)?);
            }
        }
        self.live.sealed(0, chunks, None);
        self.final_last = batch.starts.last().copied().max(self.final_last);
        self.next_item += batch.len() as u64;
        Ok(())
    }

    /// Encode `batch` and write its chunks to the shared chain; where they are.
    fn write_front(&mut self, shared: &Shared, batch: &OpenChunk) -> Result<Vec<Sealed>, StoreError> {
        let mut prepared = Vec::new();
        self.prepare(batch, 0, batch.len(), &mut prepared)?;
        if self.out.is_some() {
            // a slow track's items are logged before the chunk that seals them
            if let Some(log) = shared.log_at() {
                shared.core().write_log(&log)?;
            }
            return prepared.iter().map(|p| self.send_out(batch, p)).collect();
        }
        let mut guard = shared.core();
        let core: &mut Core = &mut guard;
        core.before_chunk(shared, self.number)?;
        let mut chunks = Vec::with_capacity(prepared.len());
        for p in &prepared {
            chunks.push(self.commit(core, batch, p)?);
        }
        Ok(chunks)
    }

    /// Encode items `from..to` of `batch` as chunk blocks: one, or halves of it where one would be longer than a block.
    fn prepare(&self, batch: &OpenChunk, from: usize, to: usize, out: &mut Vec<Prepared>) -> Result<(), StoreError> {
        let starts = batch.starts.get(from..to).expect("a range of the batch");
        let ends = batch.ends.get(from..to).expect("a range of the batch");
        let flags = batch.flags.get(from..to).expect("a range of the batch");
        let times = EncodedTimes::encode(starts, (self.kind.ends == Ends::Spans).then_some(ends), self.kind.flags.then_some(flags))
            .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
        let payloads = match EncodedPayloads::encode(batch.payloads().skip(from).take(to - from)) {
            Ok(p) => Some(p),
            Err(ww_tape::payloads::EncodeError::TooLong { .. }) => None,
            Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
        };
        let relations = encode_relations(&self.stored, batch, from..to)?;
        let len = payloads.as_ref().map(|p| {
            let specs: Vec<ColumnSpec> = times
                .columns()
                .chain(p.columns())
                .chain(relations.iter().map(EncodedRelation::column))
                .map(|(spec, _)| spec)
                .collect();
            chunk_len(&EVENTS_HEAD, &specs, 0)
        });
        match (payloads, len) {
            (Some(payloads), Some(len)) if len <= MAX_BLOCK_LEN => {
                out.push(Prepared { times, payloads, relations, len, from, to });
                Ok(())
            }
            _ if to - from < 2 => {
                // push checks every item that may not fit alone
                Err(StoreError::Refused(Refused::BadItem { track: self.number, why: ItemRule::TooLarge { len: 0 } }))
            }
            _ => {
                let mid = from + (to - from) / 2;
                self.prepare(batch, from, mid, out)?;
                self.prepare(batch, mid, to, out)
            }
        }
    }

    /// Write chunk `p` of `batch` to the shared chain, its items pushed into the piece's item tree first (everything
    /// that can refuse them passes before the chunk is written); where the chunk is.
    fn commit(&self, core: &mut Core, batch: &OpenChunk, p: &Prepared) -> Result<Sealed, StoreError> {
        let first_item = self.next_item + p.from as u64;
        let starts = batch.starts.get(p.from..p.to).expect("a range of the batch");
        let ends = batch.ends.get(p.from..p.to).expect("a range of the batch");
        let flags = batch.flags.get(p.from..p.to).expect("a range of the batch");
        // ww_tape's item tree takes items in order of start: a backfill run's track, whose chunks overlap, has none
        let mut tree = (!self.unordered).then(|| {
            core.trees.entry(self.number).or_insert_with(|| {
                EventTree::new(
                    ww_tape::TrackId::new(self.id),
                    ww_tape::TrackNum::new(self.number),
                    self.fields(),
                    ww_tape::ItemNum::new(first_item),
                )
            })
        });
        if let Some(tree) = tree.as_mut() {
            for ((s, e), f) in starts.iter().zip(ends).zip(flags) {
                tree.push(*s, *e, *f).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
            }
        }
        let blocks = tree.map(EventTree::take_blocks).unwrap_or_default();
        let mut out = core.chain.out()?;
        let head = p.times.head.chunk_head(
            ww_tape::TrackId::new(self.id),
            ww_tape::TrackNum::new(self.number),
            ww_tape::ItemNum::new(first_item),
        );
        let columns: Vec<_> = p
            .times
            .columns()
            .chain(p.payloads.columns())
            .chain(p.relations.iter().map(EncodedRelation::column))
            .collect();
        let placed = out.write_chunk(&head, &columns)?;
        for b in blocks {
            out.defer_block(b)?;
        }
        Ok(self.sealed(batch, p, first_item, (Arc::clone(&core.piece), placed.offset, placed.unit)))
    }

    /// Write chunk `p` of `batch` through the track's sender of a project file; where it was placed.
    fn send_out(&mut self, batch: &OpenChunk, p: &Prepared) -> Result<Sealed, StoreError> {
        let first_item = self.next_item + p.from as u64;
        let starts = batch.starts.get(p.from..p.to).expect("a range of the batch");
        let ends = batch.ends.get(p.from..p.to).expect("a range of the batch");
        let flags = batch.flags.get(p.from..p.to).expect("a range of the batch");
        let out = self.out.as_mut().expect("a track of a project run has its sender");
        let head = p
            .times
            .head
            .chunk_head(ww_tape::TrackId::new(self.id), out.number(), ww_tape::ItemNum::new(first_item));
        let columns: Vec<(ColumnSpec, Vec<u8>)> = p
            .times
            .columns()
            .chain(p.payloads.columns())
            .chain(p.relations.iter().map(EncodedRelation::column))
            .map(|(spec, bytes)| (spec, bytes.to_vec()))
            .collect();
        let leaves = out.event_leaves((starts, ends, flags))?;
        let placed = out.send(&head, columns, leaves)?;
        Ok(self.sealed(batch, p, first_item, (placed.piece, placed.offset, placed.unit)))
    }

    /// Where chunk `p` of `batch`, first item `first_item`, is: in `piece` at `offset`, unit hash `unit`.
    fn sealed(
        &self,
        batch: &OpenChunk,
        p: &Prepared,
        first_item: u64,
        (piece, offset, unit): (Arc<crate::live::PieceLoc>, u64, ww_tape::UnitHash),
    ) -> Sealed {
        let starts = batch.starts.get(p.from..p.to).expect("a range of the batch");
        let ends = batch.ends.get(p.from..p.to).expect("a range of the batch");
        let flags = batch.flags.get(p.from..p.to).expect("a range of the batch");
        let first_tick = *starts.first().expect("a chunk holds an item");
        let last_tick = *starts.last().expect("a chunk holds an item");
        let latest_end = if self.kind.ends == Ends::Spans {
            ends.iter().copied().max().unwrap_or(last_tick)
        } else {
            last_tick
        };
        let values: Option<Arc<[(u64, u64)]>> = (!batch.relations.is_empty()).then(|| {
            let bounds = |c: &Vec<u64>| {
                let v = c.get(p.from..p.to).expect("a value per item");
                let min = v.iter().copied().min().expect("a chunk holds an item");
                (min, v.iter().copied().max().expect("a chunk holds an item"))
            };
            batch.relations.iter().map(bounds).collect()
        });
        let loc = ChunkLoc {
            piece,
            offset,
            unit,
            len: u32::try_from(p.len).expect("a chunk block is at most MAX_BLOCK_LEN"),
            first_item,
            count: (p.to - p.from) as u64,
            first_tick,
            last_tick,
            latest_end,
            range: self
                .stored
                .range()
                .map(|k| *values.as_ref().and_then(|v| v.get(k)).expect("a place among the stored relations")),
            relation_break: false,
            values,
        };
        (
            loc,
            LeafNode::split(first_item, starts, ends, flags),
            Some(group_sums_of(first_item, starts, ends, flags)),
        )
    }
}

/// The handle of one events track of a run: owns the track's open chunk, used from one thread at a time. Dropped,
/// it goes back to its run ([RunWriter::events](crate::RunWriter::events) takes it again).
pub struct EventsWriter {
    shared: Arc<Shared>,
    /// Some until dropped
    t: Option<Box<EventTrack>>,
}

impl EventsWriter {
    pub(crate) fn new(shared: Arc<Shared>, t: Box<EventTrack>) -> Self {
        Self { shared, t: Some(t) }
    }

    /// Add events track `def` to the run of `shared` with reorder window `window` and make its handle.
    pub(crate) fn add(shared: &Arc<Shared>, def: &TrackDefOwned, note: Option<StoreNote>, window: u32) -> Result<Self, StoreError> {
        let TrackKindOwned::Events(kind) = def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        };
        let state = def.repeat.state().is_some();
        let stored = StoredValues::of(def);
        // a state record has a tick and an item: no end, no flags, no relation values
        if state && (kind.ends == Ends::Spans || kind.flags || !stored.is_empty()) {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        }
        let fields = EventFields { flags: kind.flags, latest_end: kind.ends == Ends::Spans };
        let (id, clock, out) = {
            let mut core = shared.core();
            let id = shared.add_track(&mut core, def, Scope::Events, note)?;
            let sends = match (state, shared.unordered) {
                (true, _) => Sends::State,
                (false, true) => Sends::Unordered,
                (false, false) => Sends::Events(fields),
            };
            let out = core.add_to_project(def, id, sends)?;
            // clock numbers count the clocks in the order added, from 1
            let clock = (def.clock.get() as usize)
                .checked_sub(1)
                .and_then(|i| core.clocks.get(i))
                .map(eventfull_time::Clock::key);
            (id, clock, out)
        };
        // a backfill run's open items are never final, nor a state track's, which is read by tick, never by ordinal
        let rules = TrackRules { window, ordered: !shared.unordered && !state, puts: state };
        let live = shared.live.add_track(def.clone(), kind, TrackId(id), clock, rules);
        let t = EventTrack {
            id,
            number: def.number.get(),
            kind,
            unordered: shared.unordered,
            state,
            def: def.clone(),
            stored,
            next_item: 0,
            window,
            final_last: None,
            live,
            backfill: None,
            out,
        };
        if let Some(log) = shared.log_at()
            // a state track's items are puts, in no chunk and no log
            && !state
            // a new track is slow until a chunk of it fills within the latency
            && let Err(e) = t.live.log_from_start(&log)
        {
            // added: the run keeps it, a handle takes it again
            shared.park(t.number, Parked::Events(Box::new(t)));
            return Err(e);
        }
        Ok(Self::new(Arc::clone(shared), Box::new(t)))
    }

    /// The track, out of its handle: kept by the run itself, never parked.
    pub(crate) fn into_track(mut self) -> Box<EventTrack> {
        self.t.take().expect("a handle holds its track until dropped")
    }

    fn t(&mut self) -> &mut EventTrack {
        self.t.as_mut().expect("a handle holds its track until dropped")
    }

    fn track(&self) -> &EventTrack {
        self.t.as_ref().expect("a handle holds its track until dropped")
    }

    /// The track's number in the run.
    pub fn number(&self) -> u32 {
        self.track().number
    }

    /// The track's identity id.
    pub fn id(&self) -> TrackId {
        TrackId(self.track().id)
    }

    /// The track's kind: instants or spans, with or without flags.
    pub fn kind(&self) -> EventsDef {
        self.track().kind
    }

    /// The track as readers in this process see it.
    pub fn live(&self) -> Arc<LiveTrack> {
        Arc::clone(&self.track().live)
    }

    /// Append an item: its start, end (the start for an instant), flags and payload. Items may come in any order of
    /// start, and none is too late: one starting before the newest final item goes to the backfill run, which takes
    /// every item. An item is final once the track holds W later items (its reorder window, at once when W is 0); one
    /// that starts at or after the newest final item goes in after every item with the same start, so a final item
    /// never moves. On a state track the item is the track's state from then on: it is put at once, in write order, and
    /// again at the start of each later piece. A push of the payload in force, at a later tick, writes nothing: the
    /// state keeps the tick it was first pushed at. A put at a tick before the newest put stays in this run, since a
    /// state is read by tick, but changes the state in force over a stretch a reader may have read: it is counted late
    /// ([TrackSnapshot::late_items](crate::TrackSnapshot::late_items)). A state track's items have no stable ordinals.
    ///
    /// A track whose relations carry values refuses it ([ItemRule::RelationValues]): use [Self::push_related].
    pub fn push(&mut self, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), StoreError> {
        self.push_related(start, end, flags, payload, &[])
    }

    /// [Self::push] with the item's relation values: one per relation of the track that keeps values
    /// ([ww_tape::RelationValues::Stored]), in the order of the definition's relations ([ItemRule::RelationValues]
    /// for another count). A value of a relation that never decreases ([ww_tape::RelationDef::monotone]) is refused
    /// below the value of the item before the item's place or above the one after it ([ItemRule::RelationDecrease]
    /// names the side and the neighbour's value); a late item goes to the backfill run unchecked.
    ///
    /// The rule orders values by place, not by arrival: once an item with a high value is in, every item placed after
    /// it (a start at or past its start) with a lower value is refused, however many items the window still holds
    /// open. In a noisy stream one high value refuses many. A producer whose values follow its starts never meets it;
    /// one whose values may run against them declares the relation without [ww_tape::RelationDef::monotone].
    pub fn push_related(&mut self, start: Tick, end: Tick, flags: u32, payload: &[u8], values: &[u64]) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().push(&shared, (start, end, flags, payload), values)
    }

    /// Seal the whole open chunk now, so its items are in the files (a live writer's flush); the backfill run's
    /// open items of this track too.
    pub fn seal(&mut self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().seal_all(&shared)
    }
}

impl core::fmt::Debug for EventsWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EventsWriter")
            .field("number", &self.t.as_ref().map(|t| t.number))
            .finish_non_exhaustive()
    }
}

impl Drop for EventsWriter {
    fn drop(&mut self) {
        if let Some(mut t) = self.t.take() {
            // the backfill handle goes back to its own run first
            t.backfill = None;
            self.shared.park(t.number, Parked::Events(t));
        }
    }
}

/// Relation values `range` of `batch`, a column per relation of `stored`.
fn encode_relations(stored: &StoredValues, batch: &OpenChunk, range: core::ops::Range<usize>) -> Result<Vec<EncodedRelation>, StoreError> {
    stored
        .0
        .iter()
        .zip(&batch.relations)
        .map(|(r, column)| {
            let values = column.get(range.clone()).expect("a value per item");
            EncodedRelation::encode(r.index, values, r.monotone).map_err(|e| StoreError::Codec(CodecError::Relation(e)))
        })
        .collect()
}

/// Whether a chunk of this one item, with its relation `values`, fits a block.
pub(crate) fn item_fits(
    kind: EventsDef,
    (start, end, flags, payload): (i64, i64, u32, &[u8]),
    stored: &StoredValues,
    values: &[u64],
) -> Result<bool, StoreError> {
    let times = EncodedTimes::encode(&[start], (kind.ends == Ends::Spans).then_some(&[end][..]), kind.flags.then_some(&[flags][..]))
        .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
    let payloads = match EncodedPayloads::encode([payload]) {
        Ok(p) => p,
        Err(ww_tape::payloads::EncodeError::TooLong { .. }) => return Ok(false),
        Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
    };
    let one = OpenChunk {
        relations: values.iter().map(|v| vec![*v]).collect(),
        ..OpenChunk::default()
    };
    let relations = encode_relations(stored, &one, 0..1)?;
    let specs: Vec<ColumnSpec> = times
        .columns()
        .chain(payloads.columns())
        .chain(relations.iter().map(EncodedRelation::column))
        .map(|(spec, _)| spec)
        .collect();
    Ok(chunk_len(&EVENTS_HEAD, &specs, 0) <= MAX_BLOCK_LEN)
}
