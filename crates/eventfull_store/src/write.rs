//! [ResultWriter]: one producer run written as a result folder.
//!
//! The event and span tracks go into one chain of tape pieces, `events/<seq>.wwt`; each series track into a chain of
//! its own, `<track id>/<seq>.wwt`, whose chunk payloads are aligned to 4 KiB. Each piece starts with a piece head
//! and its chain's describe set (producer, bundles, clocks, maps, the chain's tracks, run record), holds sealed
//! chunks with their summaries, and ends with ww_tape's final index, finish block and tail.
//!
//! An events track's items are sealed into a chunk when it holds [ResultOptions::chunk_items] items or
//! [ResultOptions::chunk_bytes] bytes of payload. A series track's samples are sealed at [ResultOptions::chunk_bytes]
//! bytes of values, and at every [SeriesSegment]: a gap, a restart or a change of scale. A segment is a record of the
//! track, repeated in every later describe set, so each piece holds the segment its samples are in. A piece is cut
//! before a chunk by [ResultOptions::cut]. Each piece carries the summaries of its own items, a series' on across a change of scale,
//! so a piece reads alone and a chain whose first pieces were deleted keeps its summaries.
//!
//! In deterministic mode ([ResultOptions::deterministic]) the same calls give the same bytes: the nonce is 0, chunks
//! and pieces are cut by counts and bytes only, tracks are sealed in order of number at the finish.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eventfull_core::{ResultId, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::{Clock, ClockMap, Tick};
use shrink_wrap::prelude::*;
use ww_tape::chunk::chunk_len;
use ww_tape::lz4::lz4_max_len;
use ww_tape::payloads::EncodedPayloads;
use ww_tape::piece::piece_name;
use ww_tape::summary::{EventTree, SeriesStart};
use ww_tape::times::EncodedTimes;
use ww_tape::{
    ALIGNMENT, BlockKind, BlockWriter, ClockTime, Codec, ColumnKind, ColumnSpec, CutPolicy, Ends, EventFields, EventRecord, EventsDef,
    FinishState, Finished, IndexPolicy, MAX_BLOCK_LEN, Magnitude, PieceHead, PieceId, PieceIdent, Ratio64, RunTag, Sample, SampleShape,
    SeriesSegment, SeriesTimeline, Sticky, SyncPolicy, TapeWriter, TrackDefOwned, TrackKindOwned,
};

use crate::describe::{DescribeState, Scope, track_def_id};
use crate::error::{CodecError, ItemRule, Refused, StoreError, io};
use crate::layout::ResultDir;
use crate::series::{AnySeries, SealAt, SeriesBuf, series_buf};

/// Most items in an events chunk (time-storage Q26).
pub const CHUNK_ITEMS_MAX: u32 = 4096;
/// Default bytes of payload (events) or of sample values (series) after which a chunk is sealed.
pub const CHUNK_BYTES_DEFAULT: usize = 1 << 20;
/// Default size after which a piece is cut: 256 MiB.
pub const PIECE_BYTES_DEFAULT: u64 = 256 << 20;
/// Most bytes of a segment record block: one record of a [SeriesSegment] and the block's head.
const SEGMENT_BLOCK_BYTES: usize = 256;
/// Chain number of the events chain in its piece ids; a series chain's is its track id.
const EVENTS_CHAIN: u64 = 0;

/// How a [ResultWriter] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultOptions {
    /// The result id's nonce: 0 in deterministic mode, else unique to the writer ([ResultOptions::live]).
    pub nonce: u64,
    pub sync: SyncPolicy,
    pub index: IndexPolicy,
    /// When a piece of any chain is cut, checked before each chunk. An interval makes the bytes depend on time.
    pub cut: CutPolicy,
    /// Items after which an events chunk is sealed, 1 to [CHUNK_ITEMS_MAX].
    pub chunk_items: u32,
    /// Bytes of payload (events) or of sample values as stored in memory (series) after which a chunk is sealed.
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
    /// The pieces of each series track's chain, in order, by track id.
    pub series: BTreeMap<TrackId, Vec<Finished>>,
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

    /// Each item's payload, in order.
    fn payloads(&self) -> impl Iterator<Item = &[u8]> {
        let mut at = 0usize;
        self.lengths.iter().map(move |&len| {
            let from = at;
            at += len as usize;
            self.payload.get(from..at).expect("lengths add up to the payload bytes, pushed together")
        })
    }
}

/// Whether a chunk of this one item fits a block.
fn item_fits(kind: EventsDef, start: i64, end: i64, flags: u32, payload: &[u8]) -> Result<bool, StoreError> {
    let times = EncodedTimes::encode(&[start], (kind.ends == Ends::Spans).then_some(&[end][..]), kind.flags.then_some(&[flags][..]))
        .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
    let payloads = match EncodedPayloads::encode([payload]) {
        Ok(p) => p,
        Err(ww_tape::payloads::EncodeError::TooLong { .. }) => return Ok(false),
        Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
    };
    let specs: Vec<ColumnSpec> = times.columns().chain(payloads.columns()).map(|(spec, _)| spec).collect();
    Ok(chunk_len(&specs, 0) <= MAX_BLOCK_LEN)
}

/// The record item of an event: its end and flags as the track's kind says, then the payload ([EventRecord]).
fn event_record(kind: EventsDef, start: i64, end: i64, flags: u32, payload: &[u8]) -> Result<Vec<u8>, StoreError> {
    let r = EventRecord { end: (kind.ends == Ends::Spans).then_some(end), flags, payload };
    let len = r.encoded_len(kind, start).map_err(|e| StoreError::Codec(CodecError::EventRecord(e)))?;
    let mut out = vec![0u8; len];
    r.encode(kind, start, &mut out).map_err(|e| StoreError::Codec(CodecError::EventRecord(e)))?;
    Ok(out)
}

/// The most frames, at most `wanted`, whose chunk fits a block in `codec` whatever the alignment padding; None when
/// not even one does.
fn series_chunk_frames(codec: Codec, shape: SampleShape, wanted: u64) -> Option<u64> {
    let fits = |frames: u64| {
        usize::try_from(frames)
            .ok()
            .and_then(|f| ww_tape::samples::max_encoded_len(codec, shape, f).ok())
            .is_some_and(|len| {
                let spec = ColumnSpec { kind: ColumnKind::Samples, codec, param: 0, len };
                chunk_len(&[spec], ALIGNMENT as usize - 1) <= MAX_BLOCK_LEN
            })
    };
    if fits(wanted) {
        return Some(wanted);
    }
    if !fits(1) {
        return None;
    }
    // fits(lo) and not fits(hi)
    let (mut lo, mut hi) = (1, wanted);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) { lo = mid } else { hi = mid }
    }
    Some(lo)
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
    /// The start and record item ([EventRecord]) of the newest item in a sealed chunk, kept for a sticky track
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

/// One series track being written, with its own chain.
struct SeriesTrack {
    id: u64,
    number: u32,
    clock: u32,
    codec: Codec,
    shape: SampleShape,
    period: Ratio64,
    /// Frames after which the open chunk is sealed
    chunk_frames: u64,
    /// Index of the open chunk's first sample
    next_index: u64,
    /// The segments so far, checked as they come; the last is the current one
    timeline: SeriesTimeline,
    buf: Box<dyn AnySeries>,
    chain: Chain,
}

impl SeriesTrack {
    fn segment(&self) -> SeriesSegment {
        *self.timeline.segments().last().expect("a series track starts with its first segment")
    }

    /// Where the series' summaries start again at sample `index`, in the current segment.
    fn start_at(&self, index: u64) -> SeriesStart {
        SeriesStart {
            track_id: self.id,
            track_number: self.number,
            shape: self.shape,
            first_item: index,
            segment: self.segment(),
            period: self.period,
        }
    }

    /// Write segment `s` as a record of the track at its first sample's tick.
    fn write_segment(&mut self, s: &SeriesSegment) -> Result<(), StoreError> {
        let tick = s.first_tick(self.period).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        let item = s.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let writer = self.chain.writer()?;
        let mut buf = vec![0u8; SEGMENT_BLOCK_BYTES];
        let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.next_id(), &[self.clock]);
        b.push(self.number, ClockTime::new(self.clock, tick), &[&item])
            .map_err(|_full| StoreError::Refused(Refused::TooMany))?;
        let len = b.finish();
        writer.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
        Ok(())
    }
}

/// One chain of tape pieces: the piece being written and those before it.
struct Chain {
    scope: Scope,
    dir: PathBuf,
    /// None once the chain failed or ended
    writer: Option<TapeWriter>,
    seq: u64,
    chunks: u64,
    started: Instant,
    finished: Vec<Finished>,
    /// The describe set changed since it was last written to this chain; it is written before the next chunk or the
    /// finish
    describe_dirty: bool,
    /// The manifest grew since the describe set was last written to this chain; the next piece and the finish get a
    /// new set
    manifest_stale: bool,
}

impl Chain {
    /// Start chain `number` of result `id` in `dir` (which must not exist) with its first piece: the events chain is
    /// 0, a series track's chain its track id, so each chain has its own piece ids and run tag.
    fn create(dir: PathBuf, scope: Scope, id: ResultId, number: u64, options: &ResultOptions) -> Result<Self, StoreError> {
        std::fs::create_dir(&dir).map_err(io("creating a chain folder", &dir))?;
        let mut writer = TapeWriter::create(&dir.join(piece_name(0)), options.sync)?;
        writer.set_index_policy(options.index);
        if let Scope::Series(_) = scope {
            writer.set_alignment(ALIGNMENT);
        }
        let tape_id = id.to_tape();
        writer.begin_piece(
            &PieceHead {
                ident: PieceIdent { id: PieceId::first_of(&tape_id, number), result: tape_id, seq: 0 },
                prev: None,
                // a new file: no run before it
                prev_run: RunTag::NONE,
            },
            &[],
        )?;
        Ok(Chain {
            scope,
            dir,
            writer: Some(writer),
            seq: 0,
            chunks: 0,
            started: Instant::now(),
            finished: Vec::new(),
            describe_dirty: true,
            manifest_stale: false,
        })
    }

    fn writer(&mut self) -> Result<&mut TapeWriter, StoreError> {
        self.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))
    }

    fn cut_due(&mut self, c: &CutPolicy) -> Result<bool, StoreError> {
        let bytes = self.writer()?.bytes();
        Ok((c.bytes > 0 && bytes >= c.bytes)
            || (c.chunks > 0 && self.chunks >= c.chunks)
            || c.interval.is_some_and(|t: Duration| self.started.elapsed() >= t))
    }

    /// End the current piece as continued and start the next.
    fn cut(&mut self) -> Result<(), StoreError> {
        let next_path = self.dir.join(piece_name(self.seq + 1));
        let current = self.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        let (done, next) = current.cut(&next_path)?;
        self.finished.push(done);
        self.writer = Some(next);
        self.seq += 1;
        self.chunks = 0;
        self.started = Instant::now();
        if self.manifest_stale {
            self.describe_dirty = true;
        }
        Ok(())
    }

    /// Write the chain's describe set when it changed, with the newest records of its sticky tracks.
    fn flush_describe(&mut self, describe: &DescribeState, sticky: &[Sticky<'_>]) -> Result<(), StoreError> {
        if self.describe_dirty {
            let writer = self.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
            for b in describe.blocks(self.scope, writer.next_id(), sticky)? {
                writer.write_block(&b)?;
            }
            self.describe_dirty = false;
            self.manifest_stale = false;
        }
        Ok(())
    }

    fn finish(mut self, state: FinishState) -> Result<Vec<Finished>, StoreError> {
        let writer = self.writer.take().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        self.finished.push(writer.finish_as(state)?);
        Ok(self.finished)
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
    /// Series tracks by number
    series: BTreeMap<u32, SeriesTrack>,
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
        let describe = DescribeState::new(run, id, options.embed_bundles.then_some(options.bundles.as_slice()))?;
        let chain = Chain::create(dir.events(), Scope::Events, id, EVENTS_CHAIN, &options)?;
        let mut w = ResultWriter {
            dir,
            options,
            describe,
            chain,
            tracks: BTreeMap::new(),
            series: BTreeMap::new(),
        };
        w.flush_events_describe()?;
        Ok(w)
    }

    /// The result's folder.
    pub fn dir(&self) -> &ResultDir {
        &self.dir
    }

    /// The manifest grew: every chain writes it with its next piece and its finish, except series track `written`'s,
    /// which has it already.
    fn manifest_grew(&mut self, written: Option<u32>) {
        self.chain.manifest_stale = true;
        for (n, s) in &mut self.series {
            if Some(*n) != written {
                s.chain.manifest_stale = true;
            }
        }
    }

    /// Mark every chain's describe set as changed.
    fn describe_changed(&mut self) {
        self.chain.describe_dirty = true;
        for s in self.series.values_mut() {
            s.chain.describe_dirty = true;
        }
    }

    /// Write the events chain's describe set when it changed, with the newest item of each sticky track.
    fn flush_events_describe(&mut self) -> Result<(), StoreError> {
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
        self.chain.flush_describe(&self.describe, &sticky)
    }

    /// Add a clock; returns its number in the result's files, which [TrackDefOwned::clock] names. Refused when a
    /// clock with its key was added before.
    pub fn add_clock(&mut self, clock: &Clock) -> Result<u32, StoreError> {
        let n = self.describe.add_clock(clock)?;
        self.describe_changed();
        Ok(n)
    }

    /// Add a map between two clocks added before.
    pub fn add_map(&mut self, map: &ClockMap) -> Result<(), StoreError> {
        self.describe.add_map(map)?;
        self.describe_changed();
        Ok(())
    }

    /// Refused when a track with `def`'s identity was added before.
    fn check_new_identity(&self, def: &TrackDefOwned) -> Result<u64, StoreError> {
        let id = track_def_id(def).0;
        if self.tracks.values().any(|t| t.id == id) || self.series.values().any(|t| t.id == id) {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.0 }));
        }
        Ok(id)
    }

    /// Add an events track: ww_tape's definition of kind events, with a new number and a clock added before.
    pub fn add_events_track(&mut self, def: &TrackDefOwned) -> Result<(), StoreError> {
        let TrackKindOwned::Events(kind) = def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.0 }));
        };
        let id = self.check_new_identity(def)?;
        self.describe.add_track(def)?;
        let number = def.number.0;
        let fields = EventFields { flags: kind.flags, latest_end: kind.ends == Ends::Spans };
        let t = EventTrack {
            id,
            number,
            clock: def.clock.0,
            kind,
            sticky: def.sticky,
            next_item: 0,
            last_start: None,
            open: OpenChunk::default(),
            tree: EventTree::new(id, number, fields, 0),
            newest: None,
        };
        self.tracks.insert(number, t);
        self.chain.describe_dirty = true;
        self.manifest_grew(None);
        Ok(())
    }

    /// Add a series track: ww_tape's definition of kind series (sticky, its sample type in the definition), its first
    /// sample's tick and the codec of its sample columns ([default_codec](crate::default_codec) gives the usual one).
    /// The track gets a chain of its own. A track of floats gets a [StoreNote::FloatSeries] in every chain's describe
    /// set: fixed point is the default for data a producer controls.
    pub fn add_series_track(&mut self, def: &TrackDefOwned, first_tick: Tick, codec: Codec) -> Result<(), StoreError> {
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.0 }));
        };
        let number = def.number.0;
        let series_err = |e| StoreError::Codec(CodecError::Series(e));
        if !def.sticky {
            return Err(series_err(ww_tape::SeriesError::Def("a series track is sticky")));
        }
        if def.item.is_some() {
            return Err(series_err(ww_tape::SeriesError::Def(
                "a series names its sample type in its definition, not as the item",
            )));
        }
        if series.media.is_some() {
            return Err(series_err(ww_tape::SeriesError::Def("samples in a media file are not written to a result")));
        }
        let shape = series.shape;
        // checks the element, channels and summaries as a decoded definition is checked
        let bytes = series.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        ww_tape::SeriesDef::from_ww_bytes(&bytes).map_err(|_e| series_err(ww_tape::SeriesError::Def("an invalid series definition")))?;
        ww_tape::samples::max_encoded_len(codec, shape, 1).map_err(|e| StoreError::Codec(CodecError::Samples(e)))?;
        let buf =
            series_buf(shape, series.summaries).ok_or(series_err(ww_tape::SeriesError::Def("an element this writer doesn't know")))?;
        let id = self.check_new_identity(def)?;
        let mut timeline = SeriesTimeline::new(series.period);
        timeline.push(SeriesSegment::start(0, first_tick.0, series.scale)).map_err(series_err)?;
        let frame_bits = u64::from(shape.element.scalar_bits()) * shape.lanes().map_or(1, u64::from);
        let wanted = ((self.options.chunk_bytes as u64).saturating_mul(8) / frame_bits.max(1)).clamp(1, u64::from(u32::MAX));
        let chunk_frames =
            series_chunk_frames(codec, shape, wanted).ok_or(series_err(ww_tape::SeriesError::Def("a sample too large for a block")))?;
        self.describe.add_track(def)?;
        if shape.element.scalar().is_float() {
            self.describe.add_note(StoreNote::FloatSeries { track: TrackId(id) })?;
            self.describe_changed();
        }
        let chain = Chain::create(self.dir.series(TrackId(id)), Scope::Series(number), self.dir.id(), id, &self.options)?;
        let mut t = SeriesTrack {
            id,
            number,
            clock: def.clock.0,
            codec,
            shape,
            period: series.period,
            chunk_frames,
            next_index: 0,
            timeline,
            buf,
            chain,
        };
        let first = t.segment();
        Self::flush_series_describe(&self.describe, &mut t)?;
        t.write_segment(&first)?;
        let start = t.start_at(0);
        let writer = t.chain.writer()?;
        t.buf.restart_summaries(writer, Some(start))?;
        self.series.insert(number, t);
        self.manifest_grew(Some(number));
        Ok(())
    }

    /// Write a series chain's describe set when it changed, with the track's current segment.
    fn flush_series_describe(describe: &DescribeState, t: &mut SeriesTrack) -> Result<(), StoreError> {
        let s = t.segment();
        let item = s.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let tick = s.first_tick(t.period).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        let sticky = [Sticky { track: t.number, at: ClockTime::new(t.clock, tick), item: &item }];
        t.chain.flush_describe(describe, &sticky)
    }

    /// Append an item to events track `track`: its start, end (the start for an instant), flags and payload. Items
    /// of a track come in order of start.
    pub fn push(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), StoreError> {
        let t = self.tracks.get_mut(&track).ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))?;
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        if t.last_start.is_some_and(|last| start.0 < last) {
            return Err(bad(ItemRule::StartsBefore));
        }
        if end < start {
            return Err(bad(ItemRule::EndsBeforeStart));
        }
        if t.kind.ends == Ends::Instants && end != start {
            return Err(bad(ItemRule::SpanOnInstants));
        }
        if !t.kind.flags && flags != 0 {
            return Err(bad(ItemRule::FlagsWithout));
        }
        let len = u32::try_from(payload.len()).map_err(|_e| bad(ItemRule::TooLarge { len: payload.len() }))?;
        // an item that may not fit a block with others is checked alone and gets a chunk of its own
        let big = lz4_max_len(payload.len()) >= self.options.chunk_bytes.min(MAX_BLOCK_LEN / 2);
        if big {
            if !item_fits(t.kind, start.0, end.0, flags, payload)? {
                return Err(StoreError::Refused(Refused::BadItem { track, why: ItemRule::TooLarge { len: payload.len() } }));
            }
            self.seal(track)?;
        }
        let t = self.tracks.get_mut(&track).expect("looked up above");
        t.open.starts.push(start.0);
        t.open.ends.push(end.0);
        t.open.flags.push(flags);
        t.open.lengths.push(len);
        t.open.payload.extend_from_slice(payload);
        t.last_start = Some(start.0);
        let full = big
            || t.open.starts.len() >= self.options.chunk_items.clamp(1, CHUNK_ITEMS_MAX) as usize
            || t.open.payload.len() >= self.options.chunk_bytes;
        if full { self.seal(track) } else { Ok(()) }
    }

    /// Append samples to series track `track`: whole frames (every channel of a sample, a complex value as its two
    /// parts), interleaved, as numbers of the track's element at the current segment's scale.
    pub fn push_samples<T: Sample + Send + 'static>(&mut self, track: u32, values: &[T]) -> Result<(), StoreError> {
        let t = self.series.get_mut(&track).ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))?;
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        let buf = t.buf.as_any_mut().downcast_mut::<SeriesBuf<T>>().ok_or(bad(ItemRule::WrongSampleType))?;
        let lanes = buf.lanes;
        if values.len() % lanes != 0 {
            return Err(bad(ItemRule::NotWholeFrames));
        }
        let mut rest = values;
        while !rest.is_empty() {
            let t = self.series.get_mut(&track).expect("looked up above");
            let open = t.buf.open_frames();
            let room = usize::try_from(t.chunk_frames.saturating_sub(open)).unwrap_or(usize::MAX).max(1);
            let take = room.min(rest.len() / lanes) * lanes;
            let (now, later) = rest.split_at(take);
            let buf = t.buf.as_any_mut().downcast_mut::<SeriesBuf<T>>().expect("the type was checked above");
            buf.open.extend_from_slice(now);
            rest = later;
            if t.buf.open_frames() >= t.chunk_frames {
                self.seal_series(track)?;
            }
        }
        Ok(())
    }

    /// Start a new stretch of series track `track` after a gap or a restart: its next sample is at `tick`, on a new
    /// grid, at the current scale. Refused when `tick` is not after the last sample.
    pub fn series_gap(&mut self, track: u32, tick: Tick) -> Result<(), StoreError> {
        self.new_segment(track, |s, next| SeriesSegment::start(next, tick.0, s.scale))
    }

    /// Change the scale of series track `track` from its next sample on, keeping its time grid: what a stored number
    /// is worth in the sample type's unit (a prefix change of an autoranging device).
    pub fn series_rescale(&mut self, track: u32, scale: Magnitude) -> Result<(), StoreError> {
        self.new_segment(track, |s, next| s.rescaled(next, scale))
    }

    fn new_segment(&mut self, track: u32, make: impl FnOnce(&SeriesSegment, u64) -> SeriesSegment) -> Result<(), StoreError> {
        self.seal_series(track)?;
        let t = self.series.get_mut(&track).ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))?;
        let current = t.segment();
        let s = make(&current, t.next_index);
        if s.scale == current.scale && s.same_grid(&current) {
            return Ok(());
        }
        if t.next_index == current.first_index {
            // no sample in the current segment: it gives way to the new one
            return Err(StoreError::Refused(Refused::BadItem { track, why: ItemRule::EmptySegment }));
        }
        t.timeline.push(s).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        // the record is the segment; describe sets written from here on repeat it as the track's sticky record
        t.write_segment(&s)?;
        let start = t.start_at(t.next_index);
        let writer = t.chain.writer()?;
        t.buf.segment(writer, s, start)?;
        Ok(())
    }

    /// Seal every track's open chunk now, so its items and samples are in the files (a live writer's flush).
    pub fn seal_all(&mut self) -> Result<(), StoreError> {
        let numbers: Vec<u32> = self.tracks.keys().copied().collect();
        numbers.into_iter().try_for_each(|n| self.seal(n))?;
        let numbers: Vec<u32> = self.series.keys().copied().collect();
        numbers.into_iter().try_for_each(|n| self.seal_series(n))
    }

    /// Seal events track `number`'s open chunk, cutting to a new piece first when the policy says so.
    fn seal(&mut self, number: u32) -> Result<(), StoreError> {
        let Some(t) = self.tracks.get(&number) else {
            return Ok(());
        };
        if t.open.starts.is_empty() {
            return Ok(());
        }
        if self.chain.cut_due(&self.options.cut)? {
            self.cut_events()?;
        }
        self.flush_events_describe()?;
        let n = self.tracks.get(&number).map_or(0, |t| t.open.starts.len());
        self.write_events(number, 0, n)?;
        let t = self.tracks.get_mut(&number).expect("looked up above");
        if t.sticky
            && let (Some(&start), Some(&end), Some(&flags), Some(payload)) =
                (t.open.starts.last(), t.open.ends.last(), t.open.flags.last(), t.open.payloads().last())
        {
            t.newest = Some((start, event_record(t.kind, start, end, flags, payload)?));
        }
        t.next_item += n as u64;
        t.open.clear();
        Ok(())
    }

    /// Write items `from..to` of events track `number`'s open chunk as chunks: one, or halves of them when one chunk
    /// would be longer than a block.
    fn write_events(&mut self, number: u32, from: usize, to: usize) -> Result<(), StoreError> {
        let t = self.tracks.get_mut(&number).expect("sealed tracks exist");
        let starts = t.open.starts.get(from..to).expect("a range of the open chunk");
        let ends = t.open.ends.get(from..to).expect("a range of the open chunk");
        let flags = t.open.flags.get(from..to).expect("a range of the open chunk");
        let times = EncodedTimes::encode(starts, (t.kind.ends == Ends::Spans).then_some(ends), t.kind.flags.then_some(flags))
            .map_err(|e| StoreError::Codec(CodecError::Times(e)))?;
        let payloads = match EncodedPayloads::encode(t.open.payloads().skip(from).take(to - from)) {
            Ok(p) => Some(p),
            Err(ww_tape::payloads::EncodeError::TooLong { .. }) => None,
            Err(e) => return Err(StoreError::Codec(CodecError::Payloads(e))),
        };
        let columns: Option<Vec<_>> = payloads.as_ref().map(|p| times.columns().chain(p.columns()).collect());
        let fits = columns.as_ref().is_some_and(|c| {
            let specs: Vec<ColumnSpec> = c.iter().map(|(spec, _)| *spec).collect();
            chunk_len(&specs, 0) <= MAX_BLOCK_LEN
        });
        if !fits {
            if to - from < 2 {
                // push checks every item that may not fit alone
                return Err(StoreError::Refused(Refused::BadItem { track: number, why: ItemRule::TooLarge { len: 0 } }));
            }
            let mid = from + (to - from) / 2;
            self.write_events(number, from, mid)?;
            return self.write_events(number, mid, to);
        }
        let columns = columns.expect("checked by fits");
        let head = times.head.chunk_head(t.id, t.number, t.next_item + from as u64);
        self.chain.chunks += 1;
        let writer = self.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        writer.write_chunk(&head, &columns)?;
        for ((s, e), f) in starts.iter().zip(ends).zip(flags) {
            t.tree.push(*s, *e, *f).map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
        }
        for b in t.tree.take_blocks() {
            writer.defer_block(b)?;
        }
        Ok(())
    }

    /// Seal series track `number`'s open chunk, cutting its chain to a new piece first when the policy says so.
    fn seal_series(&mut self, number: u32) -> Result<(), StoreError> {
        let Some(t) = self.series.get_mut(&number) else {
            return Ok(());
        };
        let frames = t.buf.open_frames();
        if frames == 0 {
            return Ok(());
        }
        if t.chain.cut_due(&self.options.cut)? {
            let writer = t.chain.writer()?;
            t.buf.restart_summaries(writer, None)?;
            t.chain.cut()?;
            t.chain.describe_dirty = true;
            let start = t.start_at(t.next_index);
            let writer = t.chain.writer()?;
            t.buf.restart_summaries(writer, Some(start))?;
        }
        Self::flush_series_describe(&self.describe, t)?;
        let count = u32::try_from(frames).map_err(|_e| StoreError::Refused(Refused::TooMany))?;
        let (first_tick, last_tick) = t.timeline.chunk_ticks(t.next_index, count).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        let at = SealAt {
            track_id: t.id,
            track_number: t.number,
            first_item: t.next_index,
            first_tick,
            last_tick,
            codec: t.codec,
        };
        let writer = t.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        t.buf.seal(writer, &at)?;
        t.chain.chunks += 1;
        t.next_index += frames;
        Ok(())
    }

    /// End every events track's item tree in the current piece of the events chain.
    fn finish_trees(&mut self) -> Result<(), StoreError> {
        let writer = self.chain.writer.as_mut().ok_or(StoreError::Write(ww_tape::WriteError::Failed))?;
        for t in self.tracks.values_mut() {
            t.tree.finish().map_err(|e| StoreError::Codec(CodecError::Summary(e)))?;
            for b in t.tree.take_blocks() {
                writer.defer_block(b)?;
            }
        }
        Ok(())
    }

    /// End the current piece of the events chain and start the next, with new item trees and the describe set with
    /// the newest sticky items.
    fn cut_events(&mut self) -> Result<(), StoreError> {
        self.finish_trees()?;
        self.chain.cut()?;
        for t in self.tracks.values_mut() {
            t.tree = EventTree::new(t.id, t.number, t.fields(), t.next_item);
        }
        if self.tracks.values().any(|t| t.newest.is_some()) {
            self.chain.describe_dirty = true;
        }
        Ok(())
    }

    /// Seal everything and end the result as complete: every piece of every chain finished, the last ones renamed to
    /// their final names.
    pub fn finish(self) -> Result<ResultFinished, StoreError> {
        self.end(FinishState::Complete, None)
    }

    /// Seal everything written so far and end the result as aborted, with `reason` in every chain's describe set.
    pub fn abort(self, reason: &str) -> Result<ResultFinished, StoreError> {
        self.end(FinishState::Aborted, Some(reason))
    }

    fn end(mut self, state: FinishState, reason: Option<&str>) -> Result<ResultFinished, StoreError> {
        self.seal_all()?;
        self.finish_trees()?;
        if let Some(reason) = reason {
            self.describe.add_abort(reason)?;
            self.describe_changed();
        }
        // each chain's finish follows a describe set with the whole manifest
        self.chain.describe_dirty |= self.chain.manifest_stale;
        self.flush_events_describe()?;
        let mut series = BTreeMap::new();
        for mut t in std::mem::take(&mut self.series).into_values() {
            let writer = t.chain.writer()?;
            t.buf.restart_summaries(writer, None)?;
            t.chain.describe_dirty |= t.chain.manifest_stale;
            Self::flush_series_describe(&self.describe, &mut t)?;
            series.insert(TrackId(t.id), t.chain.finish(state)?);
        }
        let events = self.chain.finish(state)?;
        Ok(ResultFinished { dir: self.dir, state, events, series })
    }
}
