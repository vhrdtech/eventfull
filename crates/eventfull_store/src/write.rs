//! [ResultWriter]: one producer run written as a result folder.
//!
//! The event and span tracks go into one chain of tape pieces, `events/<seq>.wwt`. Each piece starts with a piece
//! head and the describe set (producer, bundles, clocks, maps, tracks, run record), holds sealed chunks of every
//! track with their item trees, and ends with ww_tape's final index, finish block and tail. A track's items are
//! sealed into a chunk when it holds [ResultOptions::chunk_items] items or [ResultOptions::chunk_bytes] bytes of
//! payload; a piece is cut before a chunk by [ResultOptions::cut]. Each piece carries the item tree of its own items,
//! so a piece reads alone and a chain whose first pieces were deleted keeps its summaries.
//!
//! In deterministic mode ([ResultOptions::deterministic]) the same calls give the same bytes: the nonce is 0, chunks
//! and pieces are cut by counts and bytes only, tracks are sealed in order of number at the finish.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eventfull_core::{Ends, EventsDef, ResultId, RunRecordOwned};
use eventfull_time::{Clock, ClockMap, Tick};
use shrink_wrap::prelude::*;
use ww_tape::piece::piece_name;
use ww_tape::summary::EventTree;
use ww_tape::times::EncodedTimes;
use ww_tape::{
    ClockTime, CutPolicy, EventFields, FinishState, Finished, IndexPolicy, PieceHead, PieceId, PieceIdent, Sticky, SyncPolicy, TapeWriter,
    TrackDefOwned,
};

use crate::describe::{DescribeState, track_def_id};
use crate::error::{Refused, StoreError, io};
use crate::layout::ResultDir;
use crate::payload::EncodedPayloads;

/// Most items in an events chunk (time-storage Q26).
pub const CHUNK_ITEMS_MAX: u32 = 4096;
/// Default bytes of payload after which an events chunk is sealed early.
pub const CHUNK_BYTES_DEFAULT: usize = 1 << 20;
/// Default size after which a piece is cut: 256 MiB.
pub const PIECE_BYTES_DEFAULT: u64 = 256 << 20;

/// How a [ResultWriter] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultOptions {
    /// The result id's nonce: 0 in deterministic mode, else unique to the writer ([ResultOptions::live]).
    pub nonce: u64,
    pub sync: SyncPolicy,
    pub index: IndexPolicy,
    /// When a piece is cut, checked before each chunk. An interval makes the bytes depend on time.
    pub cut: CutPolicy,
    /// Items after which an events chunk is sealed, 1 to [CHUNK_ITEMS_MAX].
    pub chunk_items: u32,
    /// Bytes of payload after which an events chunk is sealed.
    pub chunk_bytes: usize,
    /// API bundles of the item types, as (hash, bytes), written with `eventfull_core`'s own.
    pub bundles: Vec<(Vec<u8>, Vec<u8>)>,
    /// Write the bundles into every piece's describe set; without them a reader looks the types up by hash.
    pub embed_bundles: bool,
}

impl ResultOptions {
    /// Same calls, same bytes: nonce 0, checkpoints and cuts by bytes only.
    pub fn deterministic() -> Self {
        ResultOptions {
            nonce: 0,
            sync: SyncPolicy::default(),
            index: IndexPolicy::default(),
            cut: CutPolicy { bytes: PIECE_BYTES_DEFAULT, chunks: 0, interval: None },
            chunk_items: CHUNK_ITEMS_MAX,
            chunk_bytes: CHUNK_BYTES_DEFAULT,
            bundles: Vec::new(),
            embed_bundles: true,
        }
    }

    /// As [Self::deterministic] with a nonce unique to this writer, so two machines running the same record make two
    /// ids (R4).
    pub fn live() -> Self {
        ResultOptions { nonce: unique_nonce(), ..Self::deterministic() }
    }
}

/// 64 bits no other writer is likely to pick: std's per-process random hash keys over the time and process id.
fn unique_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    h.finish()
}

/// What a finished or aborted result is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultFinished {
    pub dir: ResultDir,
    pub state: FinishState,
    /// The pieces of the events chain, in order.
    pub events: Vec<Finished>,
}

/// A track's items not sealed yet.
#[derive(Default)]
struct OpenChunk {
    starts: Vec<i64>,
    ends: Vec<i64>,
    flags: Vec<u32>,
    lengths: Vec<u32>,
    payload: Vec<u8>,
}

impl OpenChunk {
    fn clear(&mut self) {
        self.starts.clear();
        self.ends.clear();
        self.flags.clear();
        self.lengths.clear();
        self.payload.clear();
    }
}

/// One events track being written.
struct EventTrack {
    id: u64,
    number: u32,
    clock: u32,
    kind: EventsDef,
    sticky: bool,
    /// Item number of the open chunk's first item
    next_item: u64,
    /// The newest item's start; the next may not start before it
    last_start: Option<i64>,
    open: OpenChunk,
    /// The item tree of the current piece
    tree: EventTree,
    /// The newest item's start and payload, kept for a sticky track
    newest: Option<(i64, Vec<u8>)>,
}

impl EventTrack {
    fn fields(&self) -> EventFields {
        EventFields {
            flags: self.kind.flags,
            latest_end: self.kind.ends == Ends::Spans,
        }
    }
}

/// The events chain: the piece being written and those before it.
struct Chain {
    dir: PathBuf,
    /// None once the chain failed or ended
    writer: Option<TapeWriter>,
    seq: u64,
    chunks: u64,
    started: Instant,
    finished: Vec<Finished>,
}

impl Chain {
    fn writer(&mut self) -> Result<&mut TapeWriter, StoreError> {
        self.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))
    }
}

/// Writes one producer run as a result folder, see the [module docs](self).
pub struct ResultWriter {
    dir: ResultDir,
    options: ResultOptions,
    describe: DescribeState,
    chain: Chain,
    /// Events tracks by number
    tracks: BTreeMap<u32, EventTrack>,
    /// The describe set changed since it was last written; it is written before the next chunk or the finish
    describe_dirty: bool,
}

impl ResultWriter {
    /// Start the result of `run` under `root` (which must exist): its folder, the first piece of its events chain and
    /// the describe set. Refused when the result's folder is there already.
    pub fn create(root: &Path, run: &RunRecordOwned, options: ResultOptions) -> Result<Self, StoreError> {
        run.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let id: ResultId = run.result_id(options.nonce).expect("the record encodes, checked above");
        let dir = ResultDir::new(root, id);
        match std::fs::create_dir(dir.path()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(StoreError::Refused(Refused::Exists)),
            Err(e) => return Err(io("creating the result folder", dir.path())(e)),
        }
        let events = dir.events();
        std::fs::create_dir(&events).map_err(io("creating the events folder", &events))?;
        let mut writer = TapeWriter::create(&events.join(piece_name(0)), options.sync)?;
        writer.set_index_policy(options.index);
        let tape_id = id.to_tape();
        writer.begin_piece(
            &PieceHead {
                ident: PieceIdent { id: PieceId::first(&tape_id), result: tape_id, seq: 0 },
                prev: None,
            },
            &[],
        )?;
        let describe = DescribeState::new(run, options.embed_bundles.then_some(options.bundles.as_slice()))?;
        let mut w = ResultWriter {
            dir,
            options,
            describe,
            chain: Chain {
                dir: events,
                writer: Some(writer),
                seq: 0,
                chunks: 0,
                started: Instant::now(),
                finished: Vec::new(),
            },
            tracks: BTreeMap::new(),
            describe_dirty: true,
        };
        w.flush_describe()?;
        Ok(w)
    }

    /// The result's folder.
    pub fn dir(&self) -> &ResultDir {
        &self.dir
    }

    /// Write the describe set when it changed since it was last written.
    fn flush_describe(&mut self) -> Result<(), StoreError> {
        if self.describe_dirty {
            self.write_describe()?;
            self.describe_dirty = false;
        }
        Ok(())
    }

    /// Write the describe set as it is now, with the newest item of each sticky track.
    fn write_describe(&mut self) -> Result<(), StoreError> {
        let sticky: Vec<Sticky<'_>> = self
            .tracks
            .values()
            .filter(|t| t.sticky)
            .filter_map(|t| {
                t.newest
                    .as_ref()
                    .map(|(at, item)| Sticky { track: t.number, at: ClockTime::new(t.clock, *at), item })
            })
            .collect();
        let writer = self.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        for b in self.describe.blocks(writer.next_seq(), &sticky)? {
            writer.write_block(&b)?;
        }
        Ok(())
    }

    /// Add a clock; returns its number in the result's files, which [TrackDefOwned::clock] names. Refused when a
    /// clock with its key was added before.
    pub fn add_clock(&mut self, clock: &Clock) -> Result<u32, StoreError> {
        let n = self.describe.add_clock(clock)?;
        self.describe_dirty = true;
        Ok(n)
    }

    /// Add a map between two clocks added before.
    pub fn add_map(&mut self, map: &ClockMap) -> Result<(), StoreError> {
        self.describe.add_map(map)?;
        self.describe_dirty = true;
        Ok(())
    }

    /// Add an events track: ww_tape's definition (a new number, a clock added before) and whether its items are
    /// spans and carry flags.
    pub fn add_events_track(&mut self, def: &TrackDefOwned, kind: EventsDef) -> Result<(), StoreError> {
        let id = track_def_id(def).0;
        if self.tracks.values().any(|t| t.id == id) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.0 }));
        }
        self.describe.add_track(def)?;
        let number = def.number.0;
        let mut t = EventTrack {
            id,
            number,
            clock: def.clock.0,
            kind,
            sticky: def.sticky,
            next_item: 0,
            last_start: None,
            open: OpenChunk::default(),
            tree: EventTree::new(id, number, EventFields::default(), 0),
            newest: None,
        };
        t.tree = EventTree::new(id, number, t.fields(), 0);
        self.tracks.insert(number, t);
        self.describe_dirty = true;
        Ok(())
    }

    /// Append an item to events track `track`: its start, end (the start for an instant), flags and payload. Items
    /// of a track come in order of start.
    pub fn push(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), StoreError> {
        let t = self.tracks.get_mut(&track).ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))?;
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        if t.last_start.is_some_and(|last| start.0 < last) {
            return Err(bad("starts before the item before it"));
        }
        if end < start {
            return Err(bad("ends before it starts"));
        }
        if t.kind.ends == Ends::Instants && end != start {
            return Err(bad("a span on a track of instants"));
        }
        if !t.kind.flags && flags != 0 {
            return Err(bad("flags on a track without them"));
        }
        let len = u32::try_from(payload.len()).map_err(|_e| bad("a payload over 4 GiB"))?;
        t.open.starts.push(start.0);
        t.open.ends.push(end.0);
        t.open.flags.push(flags);
        t.open.lengths.push(len);
        t.open.payload.extend_from_slice(payload);
        t.last_start = Some(start.0);
        if t.sticky {
            t.newest = Some((start.0, payload.to_vec()));
        }
        let full = t.open.starts.len() >= self.options.chunk_items.clamp(1, CHUNK_ITEMS_MAX) as usize
            || t.open.payload.len() >= self.options.chunk_bytes;
        if full { self.seal(track) } else { Ok(()) }
    }

    /// Seal every track's open chunk now, so its items are in the file (a live writer's flush).
    pub fn seal_all(&mut self) -> Result<(), StoreError> {
        let numbers: Vec<u32> = self.tracks.keys().copied().collect();
        numbers.into_iter().try_for_each(|n| self.seal(n))
    }

    /// Seal track `number`'s open chunk, cutting to a new piece first when the policy says so.
    fn seal(&mut self, number: u32) -> Result<(), StoreError> {
        let Some(t) = self.tracks.get(&number) else {
            return Ok(());
        };
        if t.open.starts.is_empty() {
            return Ok(());
        }
        if self.cut_due()? {
            self.cut()?;
        }
        self.flush_describe()?;
        let t = self.tracks.get_mut(&number).expect("looked up above");
        let ends = (t.kind.ends == Ends::Spans).then_some(t.open.ends.as_slice());
        let flags = t.kind.flags.then_some(t.open.flags.as_slice());
        let times = EncodedTimes::encode(&t.open.starts, ends, flags).map_err(StoreError::Times)?;
        let payloads = EncodedPayloads::encode(&t.open.lengths, &t.open.payload);
        let head = times.head.chunk_head(t.id, t.number, t.next_item);
        let columns: Vec<_> = times.columns().chain(payloads.columns()).collect();
        let writer = self.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        writer.write_chunk(&head, &columns)?;
        self.chain.chunks += 1;
        for ((s, e), f) in t.open.starts.iter().zip(&t.open.ends).zip(&t.open.flags) {
            t.tree.push(*s, *e, *f).map_err(StoreError::Summary)?;
        }
        for b in t.tree.take_blocks() {
            writer.defer_block(b)?;
        }
        t.next_item += t.open.starts.len() as u64;
        t.open.clear();
        Ok(())
    }

    fn cut_due(&mut self) -> Result<bool, StoreError> {
        let c = self.options.cut;
        let bytes = self.chain.writer()?.bytes();
        Ok((c.bytes > 0 && bytes >= c.bytes)
            || (c.chunks > 0 && self.chain.chunks >= c.chunks)
            || c.interval.is_some_and(|t: Duration| self.chain.started.elapsed() >= t))
    }

    /// End every track's item tree in the current piece.
    fn finish_trees(&mut self) -> Result<(), StoreError> {
        let writer = self.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        for t in self.tracks.values_mut() {
            t.tree.finish().map_err(StoreError::Summary)?;
            for b in t.tree.take_blocks() {
                writer.defer_block(b)?;
            }
        }
        Ok(())
    }

    /// End the current piece as continued and start the next, with new item trees and the describe set with the
    /// newest sticky items.
    fn cut(&mut self) -> Result<(), StoreError> {
        self.finish_trees()?;
        let next_path = self.chain.dir.join(piece_name(self.chain.seq + 1));
        let current = self.chain.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let (done, next) = current.cut(&next_path)?;
        self.chain.finished.push(done);
        self.chain.writer = Some(next);
        self.chain.seq += 1;
        self.chain.chunks = 0;
        self.chain.started = Instant::now();
        for t in self.tracks.values_mut() {
            t.tree = EventTree::new(t.id, t.number, t.fields(), t.next_item);
        }
        if self.tracks.values().any(|t| t.newest.is_some()) {
            self.describe_dirty = true;
        }
        Ok(())
    }

    /// Seal everything and end the result as complete: every piece finished, the last renamed to its final name.
    pub fn finish(self) -> Result<ResultFinished, StoreError> {
        self.end(FinishState::Complete, None)
    }

    /// Seal everything written so far and end the result as aborted, with `reason` in its describe set.
    pub fn abort(self, reason: &str) -> Result<ResultFinished, StoreError> {
        self.end(FinishState::Aborted, Some(reason))
    }

    fn end(mut self, state: FinishState, reason: Option<&str>) -> Result<ResultFinished, StoreError> {
        self.seal_all()?;
        self.finish_trees()?;
        if let Some(reason) = reason {
            self.describe.add_abort(reason)?;
            self.describe_dirty = true;
        }
        self.flush_describe()?;
        let writer = self.chain.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let last = writer.finish_as(state)?;
        self.chain.finished.push(last);
        Ok(ResultFinished { dir: self.dir, state, events: self.chain.finished })
    }
}
