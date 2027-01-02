//! An events track being written through its handle, [EventsWriter]: its open chunk shared with readers
//! ([LiveTrack]), and the encoding of sealed items into chunk blocks of the shared chain or of a stream file of its
//! own ([EventsChain::Own](crate::EventsChain::Own)).
//!
//! A track in a stream file writes its chunks from its handle's thread, aligned, and builds its item tree there: one
//! tree per piece, from the piece's first chunk of it, its blocks deferred into the piece, as the project file's mux
//! builds one. Its open items never go to the live log: what a crash keeps of it is its sealed chunks.

use logweaver_marks::span;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::chunk::chunk_len;
use ww_tape::lz4::lz4_max_len;
use ww_tape::payloads::{EncodedPayloads, PayloadCodec};
use ww_tape::times::{EncodedRelation, EncodedTimes};
use ww_tape::{
    ALIGNMENT, BlockKind, ChunkHead, CloseReason, ColumnSpec, EndMode, Ends, EventFields, EventsDef, KeyedItem, MAX_BLOCK_LEN,
    TrackDefOwned, TrackKindOwned,
};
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

use crate::chain::{Chain, ClosedPiece};
use crate::describe::{DescribeState, Scope};
use crate::error::{CodecError, ItemRule, Refused, StoreError};
use crate::live::{ChunkLoc, LiveTrack, OpenChunk, PieceHome, PieceLoc, Sealed, TrackRules};
use crate::pieces_writer::PiecesWriter;
use crate::project::own_chains::{Gate, Items, OwnTold};
use crate::project::run::{Sends, TrackOut};
use crate::read::LeafNode;
use crate::read::chunk::group_sums_of;
use crate::relations::StoredValues;
use crate::run_ends::NotedEvents;
use crate::write::{CHUNK_ITEMS_MAX, EventsChain, Parked, Shared};

/// Where an events track's chunks go.
pub(crate) enum EventsOut {
    /// The project file, through its mux.
    Shared(Box<TrackOut>),
    /// A stream file of its own, or pieces of its own.
    Own(Box<OwnEvents>),
}

/// An events track's own chain, a stream file or pieces that go alone: its chain, and the item tree of the piece being written.
pub(crate) struct OwnEvents {
    chain: Chain,
    /// The fields of its item tree; None for a backfill run's track, whose chunks may overlap: it has no tree
    fields: Option<EventFields>,
    /// The item tree of the piece being written, from the piece's first chunk of the track on
    tree: Option<EventTree>,
    /// The stream file or the pieces, where readers in the process read its chunks
    home: PieceHome,
    /// The piece being written as its chunks name it
    loc: Option<Arc<PieceLoc>>,
    /// Of pieces that go alone, in memory or a folder; None for a stream file
    pieces: Option<PiecesWriter>,
}

fn summary_err(e: ww_tape_summary::BuildError) -> StoreError {
    StoreError::Codec(CodecError::Summary(e))
}

impl OwnEvents {
    /// The pieces at `home` written through `chain`, those that go alone with `pieces`; its item tree of `fields`, none
    /// for None.
    pub(crate) fn new(chain: Chain, fields: Option<EventFields>, home: PieceHome, pieces: Option<PiecesWriter>) -> Self {
        Self { chain, fields, tree: None, home, loc: None, pieces }
    }

    /// Before a chunk of head `head`, its items starting as `starts` says, in order: a cut when due (the piece's tree
    /// ended in it), then what the run added since the chain last took it. Every cut of the chain is made here or at
    /// its close.
    fn before_chunk(&mut self, shared: &Shared, head: &ChunkHead, starts: (i64, i64)) -> Result<(), StoreError> {
        let of_rules = self.pieces.as_mut().is_some_and(|p| p.cut_due(&mut self.chain, starts));
        if of_rules || self.chain.cut_due(Some(head.track_number.get()), shared.describe_len.load(Ordering::Acquire)) {
            self.end_tree()?;
            match &mut self.pieces {
                Some(p) => p.cut(&mut self.chain, head.first_item.get())?,
                None => self.chain.cut()?,
            }
        }
        shared.sync_stream(&mut self.chain)?;
        let first = head.first_item.get();
        let items = (first, first + u64::from(head.count));
        self.pieces.as_mut().map_or(Ok(()), |p| p.before_chunk(&self.chain, items, starts.0))
    }

    /// End the item tree of the piece being written, its blocks deferred into the piece.
    fn end_tree(&mut self) -> Result<(), StoreError> {
        if let Some(mut tree) = self.tree.take() {
            tree.finish().map_err(summary_err)?;
            let mut out = self.chain.out()?;
            for b in tree.take_blocks() {
                out.defer_block(b)?;
            }
        }
        Ok(())
    }

    /// Write the chunk of `head` and `columns`, holding the items `starts`, `ends`, `flags`, with its tree's
    /// finished nodes; where it was placed: its piece, where its block starts in the file, its unit hash, its length.
    fn write(
        &mut self,
        shared: &Shared,
        (head, columns): (&ChunkHead, &[(ColumnSpec, &[u8])]),
        (starts, ends, flags): (&[i64], &[i64], &[u32]),
    ) -> Result<(Arc<PieceLoc>, u64, ww_tape::UnitHash, u32), StoreError> {
        let range = (head.first_tick, head.last_tick);
        self.before_chunk(shared, head, range)?;
        let seq = self.chain.seq();
        let mut out = self.chain.out()?;
        let base = ww_tape::TapeSink::base(out.w.sink());
        let placed = out.write_chunk(head, columns)?;
        if let Some(fields) = self.fields {
            let tree = self
                .tree
                .get_or_insert_with(|| EventTree::new(head.track_id, head.track_number, fields, head.first_item));
            for ((s, e), f) in starts.iter().zip(ends).zip(flags) {
                tree.push(*s, *e, *f).map_err(summary_err)?;
            }
            for b in tree.take_blocks() {
                out.defer_block(b)?;
            }
        }
        let loc = match &self.loc {
            Some(l) if l.seq == seq => Arc::clone(l),
            _ => {
                let l = Arc::new(PieceLoc {
                    run: shared.id,
                    chain: head.track_id.get(),
                    home: self.home.clone(),
                    seq,
                });
                self.loc = Some(Arc::clone(&l));
                l
            }
        };
        if let Some(p) = &mut self.pieces {
            let first = head.first_item.get();
            p.wrote(seq, Items { first, end: first + u64::from(head.count), starts: range })?;
        }
        Ok((loc, base.saturating_add(placed.offset), placed.unit, placed.len))
    }

    /// Close the stream file for `close`: the item tree ended, what the run added since it last took it, a
    /// [Declared](eventfull_core::Declared) item for a track with no chunk, the close; its pieces, None for those of a memory
    /// project, which end with it.
    pub(crate) fn finish(mut self, describe: &DescribeState, close: CloseReason) -> Result<Option<Vec<ClosedPiece>>, StoreError> {
        let told = self.pieces.as_ref().map(PiecesWriter::told);
        let gate = told.as_ref().map(|t| t.gate());
        if gate.as_ref().is_some_and(|g| matches!(**g, Gate::Moved(_))) {
            return Ok(None);
        }
        if self.chain.close_cut_due() {
            self.end_tree()?;
            self.chain.cut()?;
        }
        self.end_tree()?;
        self.chain.sync(describe)?;
        self.chain.declare()?;
        if let Some(p) = &mut self.pieces {
            p.before_close(&mut self.chain)?;
        }
        let closed = self.chain.close(close)?;
        let Some(p) = self.pieces else { return Ok(Some(closed)) };
        p.closed()?;
        Ok(p.is_in_files().then_some(closed))
    }
}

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
    /// The latest gap this writer said, from and to: an item starting in it is refused
    pub gap: Option<(i64, i64)>,
    /// Where a state track's value is unknown from, until its next write
    pub open_gap: Option<i64>,
    /// The open chunk and the sealed chunks, shared with readers
    pub live: Arc<LiveTrack>,
    /// The backfill run's handle of this track, taken with the first late item
    pub backfill: Option<Box<EventsWriter>>,
    /// Where its chunks go: the project file, or a stream file of its own
    pub out: EventsOut,
    /// Where its sealed items end, for the run's close to say; None for a track whose earlier items another session
    /// sealed
    pub noted: Option<NotedEvents>,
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
    /// Put `value` of key `key` at `at`, or its deletion for None; see [EventsWriter::put_key].
    fn put_key(&mut self, shared: &Shared, at: Tick, key: &[u8], value: Option<&[u8]>) -> Result<(), StoreError> {
        let number = self.number;
        let EventsOut::Shared(out) = &mut self.out else {
            return Err(StoreError::Refused(Refused::WrongKind { number }));
        };
        if !self.def.repeat.is_keyed() {
            return Err(StoreError::Refused(Refused::WrongKind { number }));
        }
        if let Some((from, to)) = self.gap
            && (from..to).contains(&at.0)
        {
            return Err(StoreError::Refused(Refused::BadItem { track: number, why: ItemRule::InGap { from, to } }));
        }
        out.put_key(at.0, key, value)?;
        if self.final_last.is_some_and(|last| at.0 < last) {
            self.live.count_late();
        }
        self.final_last = Some(at.0).max(self.final_last);
        // readers in this process see the record as a state track's open item, its payload the keyed item
        let mut item = Vec::new();
        KeyedItem { key, value }
            .encode_into(&mut item)
            .expect("the writer took the key: it is within the length a keyed item holds");
        self.live.insert((at.0, at.0, 0, &item), &[], None)?;
        shared.flush_log_if_due()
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
        if let Some((from, to)) = self.gap
            && (from..to).contains(&start.0)
        {
            return Err(bad(ItemRule::InGap { from, to }));
        }
        if self.state {
            let EventsOut::Shared(out) = &mut self.out else {
                return Err(StoreError::Refused(Refused::WrongKind { number: track }));
            };
            // a keyed track's items are keys' values and deletions: put by key
            if self.def.repeat.is_keyed() {
                return Err(StoreError::Refused(Refused::WrongKind { number: track }));
            }
            let put = out.put(start.0, payload)?;
            if put {
                // a put before the newest stays in the run, read by tick, but changes the state in force over a
                // stretch a reader may have read already: it is counted late
                if self.final_last.is_some_and(|last| start.0 < last) {
                    self.live.count_late();
                }
                // readers in this process see the item as open: it is never sealed into a chunk
                self.live.insert((start.0, end.0, flags, payload), &[], None)?;
            }
            self.end_open_gap(shared, start.0)?;
            // a write of the item in force too: the value is known there
            self.final_last = Some(start.0).max(self.final_last);
            return shared.flush_log_if_due();
        }
        if !self.unordered && self.final_last.is_some_and(|last| start.0 < last) {
            return self.push_late(shared, (start, end, flags, payload), values);
        }
        // an item that may not fit a block with others must at least fit one alone; the window holds it like any other
        if lz4_max_len(payload.len()) >= MAX_BLOCK_LEN / 2
            && !item_fits(
                self.kind,
                (start.0, end.0, flags, payload),
                (&self.stored, values),
                (self.pad(), self.payload_codec()),
            )?
        {
            return Err(bad(ItemRule::TooLarge { len: payload.len() }));
        }
        self.take_rules(shared)?;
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

    /// Look whether the keep rules of the track changed: the items open now were recorded before, so no new rule covers them.
    fn take_rules(&mut self, shared: &Shared) -> Result<(), StoreError> {
        let pieces = |out: &mut EventsOut| if let EventsOut::Own(own) = out { own.pieces.take() } else { None };
        let Some(mut p) = pieces(&mut self.out) else { return Ok(()) };
        let changed = p.rules_changed();
        // late items lie in no order, so no tick tells theirs apart: they are sealed before the rules cover anything
        let seals = changed && self.unordered;
        if seals {
            p.cover_later();
        } else if changed {
            p.cover_after(self.live.with_open(|o| o.starts.last().copied()));
        }
        if let EventsOut::Own(own) = &mut self.out {
            own.pieces = Some(p);
        }
        if seals {
            self.seal_all(shared)?;
            if let EventsOut::Own(own) = &mut self.out
                && let Some(p) = own.pieces.as_mut()
            {
                p.cover_after(None);
            }
        }
        Ok(())
    }

    /// Append a late item to the backfill run's handle of this track, taken with the first one, and count it.
    fn push_late(&mut self, shared: &Shared, item: (Tick, Tick, u32, &[u8]), values: &[u64]) -> Result<(), StoreError> {
        if self.backfill.is_none() {
            let b = shared.backfill()?;
            let id = crate::describe::track_def_id(&self.def);
            // a reopened backfill run has the track already, under the number the project file gives it
            let h = if let Some(number) = b.track_number(id) {
                b.take_events(number).ok_or(StoreError::Refused(Refused::TrackHeld { number }))?
            } else {
                if let Some(hints) = shared.hints(id) {
                    b.hint(id, hints)?;
                }
                let chain = match &self.out {
                    EventsOut::Own(own) if own.pieces.is_some() => EventsChain::Pieces,
                    EventsOut::Own(_) => EventsChain::Own,
                    EventsOut::Shared(_) => EventsChain::Shared,
                };
                EventsWriter::add(&b, &shared.backfill_track(&b, &self.def)?, None, (self.window, chain))?
            };
            self.backfill = Some(Box::new(h));
        }
        self.live.count_late();
        let (start, end, flags, payload) = item;
        self.backfill.as_mut().expect("taken above").push_related(start, end, flags, payload, values)
    }

    /// End the state track's open gap at a write at `at`, unless it lies before the gap. The write is in the file
    /// before: one that is no new item, the value from before the gap again, ends it by this entry alone.
    pub(crate) fn end_open_gap(&mut self, shared: &Shared, at: i64) -> Result<(), StoreError> {
        let Some(span) = self.open_gap.and_then(|from| TickSpan::new(Tick(from), Tick(at))) else {
            return Ok(());
        };
        shared.core().project.gap(self.id, span)?;
        self.live.entry_said();
        self.open_gap = None;
        self.gap = Some((span.start().0, span.end().0));
        Ok(())
    }

    /// Refused for a track no gap says a value unknown of: not a state track, a keyed one, a backfill run's.
    fn check_state_gap(&self) -> Result<(), StoreError> {
        if !self.state || self.unordered || self.def.repeat.is_keyed() {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number }));
        }
        Ok(())
    }

    /// Say the state track's value is unknown from `at` on, or from the tick after its last write when that is later;
    /// where it is unknown from. None for a track without items, whose value is unknown already.
    fn state_gap(&mut self, shared: &Shared, at: Tick) -> Result<Option<Tick>, StoreError> {
        self.check_state_gap()?;
        if let Some(from) = self.open_gap {
            return Ok(Some(Tick(from)));
        }
        let Some(after) = self.after_last_write() else {
            return Ok(None);
        };
        let from = at.0.max(after);
        shared.core().project.gap_from(self.id, Tick(from))?;
        self.live.entry_said();
        self.open_gap = Some(from);
        Ok(Some(Tick(from)))
    }

    /// The tick after a state track's last write; None before one.
    fn after_last_write(&self) -> Option<i64> {
        self.final_last.map(|last| last.saturating_add(1))
    }

    /// Seal the open items; where the sealed items end then, None with none.
    fn seal_for_gap(&mut self, shared: &Shared) -> Result<Option<i64>, StoreError> {
        if self.state || self.unordered {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number }));
        }
        self.seal_all(shared)?;
        Ok(self.live.snapshot().sealed.end())
    }

    /// Say the track recorded nothing over `span`, which starts at or past the sealed items' end `end`.
    fn put_gap(&mut self, shared: &Shared, span: TickSpan, end: Option<i64>) -> Result<(), StoreError> {
        if let Some(end) = end.filter(|e| span.start().0 < *e) {
            return Err(StoreError::Refused(Refused::GapOverItems { track: self.number, end }));
        }
        shared.core().project.gap(self.id, span)?;
        self.live.entry_said();
        self.gap = Some((span.start().0, span.end().0));
        Ok(())
    }

    /// Close the track's stream file for `close`, see [OwnEvents::finish]; None for a track in the project file, which
    /// ends with it.
    pub(crate) fn finish_own(
        self: Box<Self>,
        describe: &DescribeState,
        close: CloseReason,
    ) -> Result<Option<Vec<ClosedPiece>>, StoreError> {
        match self.out {
            EventsOut::Own(own) => own.finish(describe, close),
            EventsOut::Shared(_) => Ok(None),
        }
    }

    /// Where its sealed items end, as an entry of the shared chain, for the run's close to put: of a track in a stream
    /// file of its own, whose end a reader else opens the file for. None for a track in the project file, a state
    /// track, a backfill run's, one without a sealed item and one not noted from its first item.
    pub(crate) fn noted_end(&self) -> Option<eventfull_core::TrackEndOwned> {
        let in_file = matches!(&self.out, EventsOut::Own(own) if own.pieces.as_ref().is_none_or(PiecesWriter::is_in_files));
        if self.state || self.unordered || !in_file {
            return None;
        }
        self.noted?.end(eventfull_core::TrackId(self.id), self.next_item)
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
        let mut marked = shared
            .marks()
            .span(|| span!(Level::Debug, "store.seal", track: u64 = self.id, items: u64 = n, bytes: u64 = _));
        let told = self.told();
        let mut gate = told.as_ref().map(|t| t.gate());
        if let Some(out) = gate.as_mut().and_then(|g| g.take()) {
            // the project moved to a file: its chain took over the chunks written so far
            self.out = EventsOut::Shared(out);
        }
        let batch = self.live.take_front(n);
        let chunks = match self.write_front(shared, &batch) {
            Ok(c) => c,
            Err(e) => {
                self.live.seal_failed();
                return Err(e);
            }
        };
        marked.set("bytes", chunks.iter().map(|(loc, ..)| u64::from(loc.len)).sum::<u64>());
        if let Some(noted) = &mut self.noted {
            for (loc, ..) in &chunks {
                noted.sealed(loc.last_tick, loc.latest_end);
            }
        }
        self.live.sealed(n, chunks, shared.log_at().map(|l| l.now));
        // a flush seals open items that were not final yet
        self.final_last = batch.starts.last().copied().max(self.final_last);
        self.next_item += n as u64;
        Ok(())
    }

    /// What the chain of a track in pieces of its own shares with who moves it.
    fn told(&self) -> Option<Arc<OwnTold>> {
        match &self.out {
            EventsOut::Own(own) => own.pieces.as_ref().map(PiecesWriter::told),
            EventsOut::Shared(_) => None,
        }
    }

    /// Bytes of alignment padding a chunk block may take: in a stream file, its payload starts on an [ALIGNMENT]
    /// boundary.
    fn pad(&self) -> usize {
        match self.out {
            EventsOut::Shared(_) => 0,
            EventsOut::Own(_) => ALIGNMENT as usize - 1,
        }
    }

    /// How its payloads are encoded: raw in a stream file, so a reader maps them and reads each in place; in the
    /// shared chain lz4 where that is smaller.
    fn payload_codec(&self) -> PayloadCodec {
        match self.out {
            EventsOut::Shared(_) => PayloadCodec::Auto,
            EventsOut::Own(_) => PayloadCodec::Raw,
        }
    }

    /// Write `batch`, items that never were open, as chunks now: the store's own track, in the project file, written
    /// at a checkpoint under the run's lock.
    pub(crate) fn write_now(&mut self, batch: &OpenChunk) -> Result<(), StoreError> {
        let mut prepared = Vec::new();
        self.prepare(batch, 0, batch.len(), &mut prepared)?;
        let mut chunks = Vec::with_capacity(prepared.len());
        for p in &prepared {
            chunks.push(self.send_shared(batch, p)?);
        }
        self.live.sealed(0, chunks, None);
        self.final_last = batch.starts.last().copied().max(self.final_last);
        self.next_item += batch.len() as u64;
        Ok(())
    }

    /// Encode `batch` and send its chunks to the project file, a slow track's items logged before the chunk that
    /// seals them; where they are.
    fn write_front(&mut self, shared: &Shared, batch: &OpenChunk) -> Result<Vec<Sealed>, StoreError> {
        let mut prepared = Vec::new();
        self.prepare(batch, 0, batch.len(), &mut prepared)?;
        // a track of its own stream file has nothing in the live log
        if let (Some(log), EventsOut::Shared(_)) = (shared.log_at(), &self.out) {
            shared.core().write_log(&log)?;
        }
        prepared.iter().map(|p| self.send_out(shared, batch, p)).collect()
    }

    /// Encode items `from..to` of `batch` as chunk blocks: one, or halves of it where one would be longer than a block.
    fn prepare(&self, batch: &OpenChunk, from: usize, to: usize, out: &mut Vec<Prepared>) -> Result<(), StoreError> {
        let starts = batch.starts.get(from..to).expect("a range of the batch");
        let ends = batch.ends.get(from..to).expect("a range of the batch");
        let flags = batch.flags.get(from..to).expect("a range of the batch");
        let times = EncodedTimes::encode(starts, (self.kind.ends == Ends::Spans).then_some(ends), self.kind.flags.then_some(flags))
            .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
        let payloads = match EncodedPayloads::encode_with(self.payload_codec(), batch.payloads().skip(from).take(to - from)) {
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
            chunk_len(&EVENTS_HEAD, &specs, self.pad())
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

    /// Write chunk `p` of `batch` to the project file or the track's stream file; where it was placed.
    fn send_out(&mut self, shared: &Shared, batch: &OpenChunk, p: &Prepared) -> Result<Sealed, StoreError> {
        if matches!(self.out, EventsOut::Shared(_)) {
            return self.send_shared(batch, p);
        }
        let first_item = self.next_item + p.from as u64;
        let starts = batch.starts.get(p.from..p.to).expect("a range of the batch");
        let ends = batch.ends.get(p.from..p.to).expect("a range of the batch");
        let flags = batch.flags.get(p.from..p.to).expect("a range of the batch");
        let EventsOut::Own(own) = &mut self.out else {
            unreachable!("checked above")
        };
        // a stream file may number the track otherwise than the run
        let head = p
            .times
            .head
            .chunk_head(ww_tape::TrackId::new(self.id), own.chain.track(), ww_tape::ItemNum::new(first_item));
        let columns: Vec<(ColumnSpec, &[u8])> = p
            .times
            .columns()
            .chain(p.payloads.columns())
            .chain(p.relations.iter().map(EncodedRelation::column))
            .collect();
        let at = own.write(shared, (&head, &columns), (starts, ends, flags))?;
        Ok(self.sealed(batch, p, first_item, at))
    }

    /// Write chunk `p` of `batch` through the track's sender of a project file; where it was placed.
    fn send_shared(&mut self, batch: &OpenChunk, p: &Prepared) -> Result<Sealed, StoreError> {
        let first_item = self.next_item + p.from as u64;
        let starts = batch.starts.get(p.from..p.to).expect("a range of the batch");
        let ends = batch.ends.get(p.from..p.to).expect("a range of the batch");
        let flags = batch.flags.get(p.from..p.to).expect("a range of the batch");
        let EventsOut::Shared(out) = &mut self.out else {
            return Err(StoreError::Refused(Refused::WrongKind { number: self.number }));
        };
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
        let len = u32::try_from(p.len).expect("a chunk block is at most MAX_BLOCK_LEN");
        Ok(self.sealed(batch, p, first_item, (placed.piece, placed.offset, placed.unit, len)))
    }

    /// Where chunk `p` of `batch`, first item `first_item`, is: in `piece` at `offset`, unit hash `unit`, its block
    /// `len` bytes long.
    fn sealed(
        &self,
        batch: &OpenChunk,
        p: &Prepared,
        first_item: u64,
        (piece, offset, unit, len): (Arc<crate::live::PieceLoc>, u64, ww_tape::UnitHash, u32),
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
            len,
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

/// What the definition of an events track says of how its items are written.
pub(crate) struct EventsKind {
    kind: ww_tape::EventsDef,
    stored: StoredValues,
    /// Its items are puts
    state: bool,
    /// Its chunks may overlap: a backfill run's
    unordered: bool,
}

impl EventsKind {
    /// Of `def` in a run whose chunks may overlap when `unordered`. Refused for a definition of another kind, and for a
    /// state track with ends, flags or relation values: a state record has a tick and an item alone.
    pub(crate) fn of(def: &TrackDefOwned, unordered: bool) -> Result<Self, StoreError> {
        let wrong = || StoreError::Refused(Refused::WrongKind { number: def.number.get() });
        let TrackKindOwned::Events(kind) = def.kind else {
            return Err(wrong());
        };
        let state = def.repeat.state().is_some();
        let stored = StoredValues::of(def);
        if state && (kind.ends == Ends::Spans || kind.flags || !stored.is_empty()) {
            return Err(wrong());
        }
        Ok(Self { kind, stored, state, unordered })
    }

    /// The fields of its item tree.
    fn fields(&self) -> EventFields {
        EventFields {
            flags: self.kind.flags,
            latest_end: self.kind.ends == Ends::Spans,
        }
    }

    /// What it sends into the project file.
    pub(crate) fn sends(&self) -> Sends {
        match (self.state, self.unordered) {
            (true, _) => Sends::State,
            (false, true) => Sends::Unordered,
            (false, false) => Sends::Events(self.fields()),
        }
    }

    /// Start the writer of track `def` of the run of `shared`, added just before, with reorder window `window`: its
    /// items go to `out`.
    pub(crate) fn start(self, shared: &Arc<Shared>, def: &TrackDefOwned, window: u32, out: EventsOut) -> Result<EventsWriter, StoreError> {
        let Self { kind, stored, state, unordered } = self;
        let own = matches!(out, EventsOut::Own(_));
        let gone = match &out {
            EventsOut::Own(own) => Some(own.home.gone()),
            EventsOut::Shared(_) => None,
        };
        let id = crate::describe::track_def_id(def).0;
        let clock = shared.clock_key(def.clock.get());
        // a backfill run's open items are never final, nor a state track's, which is read by tick, never by ordinal;
        // a stream file's track is never logged
        let rules = TrackRules {
            window,
            ordered: !unordered && !state,
            puts: state,
            logs: !own,
            gone,
        };
        let live = shared.live.add_track(def.clone(), kind, TrackId(id), clock, rules);
        let t = EventTrack {
            id,
            number: def.number.get(),
            kind,
            unordered,
            state,
            def: def.clone(),
            stored,
            next_item: 0,
            window,
            final_last: None,
            gap: None,
            open_gap: None,
            live,
            backfill: None,
            out,
            noted: Some(NotedEvents::default()),
        };
        if let Some(log) = shared.log_at()
            // a state track's items are puts, in no chunk and no log; a stream file's track is never logged
            && !state
            && !own
            // a new track is slow until a chunk of it fills within the latency
            && let Err(e) = t.live.log_from_start(&log)
        {
            // added: the run keeps it, a handle takes it again
            shared.park(t.number, Parked::Events(Box::new(t)));
            return Err(e);
        }
        Ok(EventsWriter::new(Arc::clone(shared), Box::new(t)))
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

    /// Add events track `def` to the run of `shared` with reorder window `window`, in the chain `chain` names, and
    /// make its handle. A state track is refused a chain of its own ([Refused::WrongKind]): its items are puts.
    pub(crate) fn add(
        shared: &Arc<Shared>,
        def: &TrackDefOwned,
        note: Option<StoreNote>,
        (window, chain): (u32, EventsChain),
    ) -> Result<Self, StoreError> {
        let kind = EventsKind::of(def, shared.unordered)?;
        // a state track's items are puts: no chain of its own
        if kind.state && chain != EventsChain::Shared {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        }
        let own = chain == EventsChain::Own && shared.reserve_stream()?;
        let out = if chain == EventsChain::Pieces && shared.takes_pieces()? {
            let (chain, pieces, home) = shared.add_pieces_track(def, note, kind.sends())?;
            let fields = (!shared.unordered).then(|| kind.fields());
            EventsOut::Own(Box::new(OwnEvents::new(chain, fields, home, Some(pieces))))
        } else if own {
            let (chain, path) = shared.add_stream_track(def, note)?;
            // a backfill run's chunks may overlap: no item tree
            EventsOut::Own(Box::new(OwnEvents::new(
                chain,
                (!shared.unordered).then(|| kind.fields()),
                PieceHome::File(path),
                None,
            )))
        } else {
            let mut core = shared.core();
            let id = shared.add_track(&mut core, def, Scope::Shared, note)?;
            EventsOut::Shared(Box::new(core.add_to_project(def, id, kind.sends())?))
        };
        kind.start(shared, def, window, out)
    }

    /// Whether the track has a chain of its own: a stream file, or pieces of a memory project.
    pub fn has_own_chain(&self) -> bool {
        matches!(self.track().out, EventsOut::Own(_))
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
    /// Refused as [Refused::Closed] once the run is closed or its writer was dropped. An item refused while the writer
    /// is dropped on another thread may still be in the run: don't write it again elsewhere as if it were lost.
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
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().push(&shared, (start, end, flags, payload), values)?;
        shared.check_left()
    }

    /// Put `value` of key `key` at `at` on a keyed state track ([ww_tape::TrackRepeat::Keyed]): the key's value from
    /// then on. Each key's value in force is put again at the start of every later piece, so a piece read alone, its
    /// earlier pieces gone, names every live key ([ChainReader::keys_at](crate::ChainReader::keys_at)). The call
    /// returns once the project's writer took the record, so a refusal is this call's and nothing of it is written:
    /// a key longer than [STATE_KEY_LEN_MAX](ww_tape::STATE_KEY_LEN_MAX), one whose [KeyId](ww_tape::KeyId) is a
    /// live key's, or one more live key than a piece's carry holds ([KeyedRefused](crate::KeyedRefused)). A reader
    /// of the pieces finds the record once [ProjectFile::flush](crate::ProjectFile::flush) returns, as a state
    /// track's puts. A put at a tick before the newest put is counted late, as on a state track ([Self::push]).
    ///
    /// Refused on a track that is not keyed ([Refused::WrongKind]); [Self::push] is refused on a keyed one.
    pub fn put_key(&mut self, at: Tick, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().put_key(&shared, at, key, Some(value))?;
        shared.check_left()
    }

    /// Delete key `key` at `at` on a keyed state track: it has no value from then on, and later pieces don't carry it.
    /// Refused as [Self::put_key] is; deleting a key that has no value is no error.
    pub fn delete_key(&mut self, at: Tick, key: &[u8]) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().put_key(&shared, at, key, None)?;
        shared.check_left()
    }

    /// Seal the whole open chunk now, so its items are in the files (a live writer's flush); the backfill run's
    /// open items of this track too.
    pub fn seal(&mut self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().seal_all(&shared)
    }

    /// Say the track recorded nothing from the end of its items to `to`: its source was lost there (a capture stopped
    /// while the stream went on, a stream that dropped). The open items are sealed first, so the gap starts where the
    /// sealed items end: past the latest end and the last start of every item, of this session and the ones before a
    /// reopen. A [Gap](eventfull_core::Call::Gap) entry in the project file keeps it; nothing undoes it.
    ///
    /// Reads see it as a hole ([HoleWhy::Gap](crate::HoleWhy::Gap)) and a layer of the run does not own its ticks, so a
    /// layer below shows through. Items starting in it are refused from then on ([ItemRule::InGap]); one starting
    /// before it is late, as any item before the newest final one.
    ///
    /// Gives the span said; None where there is none: a track without items, or `to` not past their end. Refused for a
    /// keyed state track and a backfill run's ([Refused::WrongKind]).
    ///
    /// A state track's gap says its value is unknown, from the tick after its last write until its next write, at `to`
    /// or later: [Self::gap_from] with the tick it was lost at keeps the value known up to there.
    pub fn gap(&mut self, to: Tick) -> Result<Option<TickSpan>, StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        let t = self.t();
        if t.state {
            t.check_state_gap()?;
            let from = t.open_gap.or_else(|| t.after_last_write());
            let Some(span) = from.and_then(|a| TickSpan::new(Tick(a), to)).filter(|s| !s.is_instant()) else {
                return Ok(None);
            };
            t.state_gap(&shared, span.start())?;
            t.gap = Some((span.start().0, to.0));
            return Ok(Some(span));
        }
        let end = t.seal_for_gap(&shared)?;
        let Some(span) = end.and_then(|from| TickSpan::new(Tick(from), to)).filter(|s| !s.is_instant()) else {
            return Ok(None);
        };
        t.put_gap(&shared, span, end)?;
        Ok(Some(span))
    }

    /// [Self::gap] over `span`, said by the caller: the same span on two tracks of one source (a packet track and its
    /// keys). The open items are sealed first; refused when `span` starts before the sealed items end
    /// ([Refused::GapOverItems]). An instant says nothing. A state track's lasts past `span` until its next write.
    pub fn gap_over(&mut self, span: TickSpan) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        let t = self.t();
        if t.state && !span.is_instant() {
            t.check_state_gap()?;
            if let Some(end) = t.after_last_write().filter(|e| span.start().0 < *e) {
                return Err(StoreError::Refused(Refused::GapOverItems { track: t.number, end }));
            }
            t.state_gap(&shared, span.start())?;
            t.gap = Some((span.start().0, span.end().0));
            return Ok(());
        }
        let end = t.seal_for_gap(&shared)?;
        if span.is_instant() {
            return Ok(());
        }
        t.put_gap(&shared, span, end)
    }

    /// Say the value of a state track is unknown from `at` on until its next write: its source was lost at `at`, and
    /// may come back with the same value or another. A [GapFrom](eventfull_core::Call::GapFrom) entry in the project
    /// file keeps it, so a writer that stops before the next write leaves the value unknown; nothing undoes it.
    ///
    /// A read at a tick in it gives no item ([StateAt::unknown_since](crate::StateAt::unknown_since)), and a timeline
    /// shows it as a hole ([HoleWhy::Gap](crate::HoleWhy::Gap)). The next write, at the tick it starts or later, ends
    /// it, also one of the value in force before.
    ///
    /// Gives where it starts: `at`, or the tick after the last write when that is later, or the start of the gap it is
    /// in already. None for a track without items, whose value is not known anyway. Refused for a track that is not a
    /// state track, a keyed one and a backfill run's ([Refused::WrongKind]).
    pub fn gap_from(&mut self, at: Tick) -> Result<Option<Tick>, StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().state_gap(&shared, at)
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

/// Whether a chunk of this one item, with its relation `values`, fits a block whose payload may take `pad` bytes of
/// alignment, its payload encoded by `codec`.
pub(crate) fn item_fits(
    kind: EventsDef,
    (start, end, flags, payload): (i64, i64, u32, &[u8]),
    (stored, values): (&StoredValues, &[u64]),
    (pad, codec): (usize, PayloadCodec),
) -> Result<bool, StoreError> {
    let times = EncodedTimes::encode(&[start], (kind.ends == Ends::Spans).then_some(&[end][..]), kind.flags.then_some(&[flags][..]))
        .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
    let payloads = match EncodedPayloads::encode_with(codec, [payload]) {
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
    Ok(chunk_len(&EVENTS_HEAD, &specs, pad) <= MAX_BLOCK_LEN)
}
