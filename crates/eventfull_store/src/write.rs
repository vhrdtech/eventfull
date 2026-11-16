//! [ResultWriter]: one producer run written as a result folder.
//!
//! The event and span tracks go into one chain of tape pieces, `events/<seq>.wwt`; each series track into a chain of
//! its own, `<track id>/<seq>.wwt`, whose chunk payloads are aligned to 4 KiB. Each piece starts with a piece head
//! and its chain's describe set (producer, bundles, clocks, maps, the chain's tracks, run record), holds sealed
//! chunks with their summaries, and ends with ww_tape's final index, finish block and tail.
//!
//! An events track's items may come out of order by start: each goes into the track's open chunk where its start
//! puts it ([LiveTrack](crate::LiveTrack)). The oldest [ResultOptions::chunk_items] items are sealed into a chunk once the open chunk
//! holds [ResultOptions::window] more, or its payload [ResultOptions::chunk_bytes] bytes (time-storage Q27). An item
//! that starts before the newest sealed item is late: it goes to a backfill result of this one (A9), made when the
//! first late item comes, whose run record names this result as its input. A series track's samples are sealed at [ResultOptions::chunk_bytes]
//! bytes of values, and at every [SeriesSegment]: a gap, a restart or a change of scale. A segment is a record of the
//! track, repeated in every later describe set, so each piece holds the segment its samples are in. A piece is cut
//! before a chunk by [ResultOptions::cut]. Each piece carries the summaries of its own items, a series' on across a change of scale,
//! so a piece reads alone and a chain whose first pieces were deleted keeps its summaries.
//!
//! In deterministic mode ([ResultOptions::deterministic]) the same calls give the same bytes: the nonce is 0, chunks
//! and pieces are cut by counts and bytes only, tracks are sealed in order of number at the finish.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{InputReadOwned, LiveLogMark, ResultId, RunRecordOwned, StoreNote, TrackId};
use eventfull_time::{Clock, ClockMap, Tick};
use shrink_wrap::prelude::*;
use ww_tape::chunk::chunk_len;
use ww_tape::lz4::lz4_max_len;
use ww_tape::summary::{EventTree, SeriesStart};
use ww_tape::{
    ALIGNMENT, BlockKind, BlockWriter, ClockTime, Codec, ColumnKind, ColumnSpec, CutPolicy, Ends, EventFields, FinishState, Finished,
    IndexPolicy, MAX_BLOCK_LEN, Magnitude, Ratio64, Sample, SampleShape, SeriesSegment, SeriesTimeline, Sticky, SyncPolicy, TrackDefOwned,
    TrackKindOwned,
};

use crate::chain::Chain;
use crate::describe::{DescribeState, Scope, track_def_id};
use crate::error::{CodecError, ItemRule, Refused, StoreError, io, push_error};
use crate::events::{EventTrack, event_record, item_fits};
use crate::layout::ResultDir;
use crate::live::{LiveResult, OpenChunk, PieceLoc};
use crate::livelog::{LIVE_LOG_TRACK, LiveLog, LogWriter};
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
pub(crate) const EVENTS_CHAIN: u64 = 0;
/// Default of [ResultOptions::window]: items an events track keeps open past a full chunk, for items that come out
/// of order (time-storage Q27).
pub const REORDER_WINDOW_DEFAULT: u32 = 64;
/// Most backfill results below a result: a late item of the deepest is refused ([ItemRule::TooLate]).
pub const BACKFILL_DEPTH_MAX: u8 = 4;
/// Default of [ResultOptions::series_tracks_max].
pub const SERIES_TRACKS_MAX_DEFAULT: u32 = 256;
/// Bytes of live log records after which they are written without waiting for the latency.
const LOG_FLUSH_BYTES: usize = 32 << 10;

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
    /// Items an events track keeps open past a full chunk, for items that come out of order.
    pub window: u32,
    /// API bundles of the item types, as (hash, bytes), written with `eventfull_core`'s own.
    pub bundles: Vec<(Vec<u8>, Vec<u8>)>,
    /// Write the bundles into every piece's describe set; without them a reader looks the types up by hash.
    pub embed_bundles: bool,
    /// Log slow tracks' open items (time-storage Q44); None writes items only as chunks are sealed.
    pub live_log: Option<LiveLog>,
    /// Most series tracks in the result: each keeps its own chain open while written, one file and its buffers.
    pub series_tracks_max: u32,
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
            window: REORDER_WINDOW_DEFAULT,
            bundles: Vec::new(),
            embed_bundles: true,
            live_log: None,
            series_tracks_max: SERIES_TRACKS_MAX_DEFAULT,
        }
    }

    /// As [Self::deterministic] with a nonce unique to this writer, so two machines running the same record make two
    /// ids (R4), and slow tracks logged within [LIVE_LATENCY_DEFAULT](crate::livelog::LIVE_LATENCY_DEFAULT).
    pub fn live() -> Self {
        ResultOptions {
            nonce: unique_nonce(),
            live_log: Some(LiveLog::default()),
            ..Self::deterministic()
        }
    }
}

/// 64 bits no other writer is likely to pick: std's per-process random hash keys over the time and process id.
pub(crate) fn unique_nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    h.finish()
}

/// The run record of the backfill result of result `parent`, whose run record is `run`.
fn backfill_run(run: &RunRecordOwned, parent: ResultId) -> RunRecordOwned {
    let mut run = run.clone();
    run.inputs.push(InputReadOwned { result: parent, tracks: Vec::new(), range: None });
    run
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
    /// The result late items went to, when there were any.
    pub backfill: Option<Box<ResultFinished>>,
}

/// How many of the first `front` items of `open` to seal for the byte cap: the fewest whose payloads reach
/// `chunk_bytes`, 0 when all `front` together don't.
fn front_reaching(open: &OpenChunk, front: usize, chunk_bytes: usize) -> usize {
    let window_bytes: usize = open.lengths.get(front..).map_or(0, |l| l.iter().map(|n| *n as usize).sum());
    if open.payload.len().saturating_sub(window_bytes) < chunk_bytes {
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
        let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.next_id(), &[self.clock])?;
        b.push(self.number, ClockTime::new(self.clock, tick), &[&item]).map_err(push_error)?;
        let len = b.finish();
        writer.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
        Ok(())
    }
}

/// Writes one producer run as a result folder, see the [module docs](self).
pub struct ResultWriter {
    dir: ResultDir,
    options: ResultOptions,
    run: RunRecordOwned,
    describe: DescribeState,
    chain: Chain,
    /// The events chain's current piece, as sealed chunks name it
    piece: Arc<PieceLoc>,
    /// What readers in this process see
    live: Arc<LiveResult>,
    /// Records of the live log not written yet
    log: LogWriter,
    /// Clocks and maps in the order added, for a backfill result
    clocks: Vec<Clock>,
    maps: Vec<ClockMap>,
    /// How many backfill results this one is below
    depth: u8,
    /// Where late items go, made with the first one
    backfill: Option<Box<ResultWriter>>,
    /// Events tracks by number
    tracks: BTreeMap<u32, EventTrack>,
    /// Series tracks by number
    series: BTreeMap<u32, SeriesTrack>,
}

impl ResultWriter {
    /// Start the result of `run` under `root` (which must exist): its folder, the first piece of its events chain and
    /// the describe set. Refused when the result's folder is there already.
    pub fn create(root: &Path, run: &RunRecordOwned, options: ResultOptions) -> Result<Self, StoreError> {
        Self::create_at(root, run, options, 0)
    }

    /// The ids of the result of `run` and of each backfill result it may get, deepest last: what a store claims
    /// before anything of them is on disk.
    pub(crate) fn ids_of(run: &RunRecordOwned, options: &ResultOptions) -> Result<Vec<ResultId>, StoreError> {
        let mut run = run.clone();
        let mut ids = Vec::with_capacity(usize::from(BACKFILL_DEPTH_MAX) + 1);
        for _ in 0..=BACKFILL_DEPTH_MAX {
            run.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            let id = run.result_id(options.nonce).expect("the record encodes, checked above");
            ids.push(id);
            run = backfill_run(&run, id);
        }
        Ok(ids)
    }

    fn create_at(root: &Path, run: &RunRecordOwned, options: ResultOptions, depth: u8) -> Result<Self, StoreError> {
        run.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let id: ResultId = run.result_id(options.nonce).expect("the record encodes, checked above");
        let dir = ResultDir::new(root, id);
        match std::fs::create_dir(dir.path()) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(StoreError::Refused(Refused::Exists)),
            Err(e) => return Err(io("creating the result folder", dir.path())(e)),
        }
        let made = Self::start_in(dir.clone(), run, options, depth);
        if made.is_err() {
            // the folder is this call's own: a later try makes it again
            std::fs::remove_dir_all(dir.path()).ok();
        }
        made
    }

    /// Start the result in its folder `dir`, just made.
    fn start_in(dir: ResultDir, run: &RunRecordOwned, options: ResultOptions, depth: u8) -> Result<Self, StoreError> {
        let id = dir.id();
        let describe = DescribeState::new(run, id, options.embed_bundles.then_some(options.bundles.as_slice()))?;
        let chain = Chain::create(dir.events(), Scope::Events, id, EVENTS_CHAIN, &options)?;
        let piece = Arc::new(PieceLoc { result: id, chain: EVENTS_CHAIN, dir: dir.events(), seq: 0 });
        let mut w = ResultWriter {
            dir,
            options,
            run: run.clone(),
            describe,
            chain,
            piece,
            live: LiveResult::new(id),
            log: LogWriter::default(),
            clocks: Vec::new(),
            maps: Vec::new(),
            depth,
            backfill: None,
            tracks: BTreeMap::new(),
            series: BTreeMap::new(),
        };
        w.flush_events_describe()?;
        Ok(w)
    }

    /// Drop a result just made and remove its folder: a later try makes it again.
    pub(crate) fn discard(self) {
        let path = self.dir.path().to_path_buf();
        drop(self);
        std::fs::remove_dir_all(&path).ok();
    }

    /// The result's folder.
    pub fn dir(&self) -> &ResultDir {
        &self.dir
    }

    /// The result as readers in this process see it while it is written ([LiveResult::snapshot]).
    pub fn live(&self) -> Arc<LiveResult> {
        Arc::clone(&self.live)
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
        self.clocks.push(clock.clone());
        self.describe_changed();
        Ok(n)
    }

    /// Add a map between two clocks added before.
    pub fn add_map(&mut self, map: &ClockMap) -> Result<(), StoreError> {
        self.describe.add_map(map)?;
        self.maps.push(map.clone());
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
        if def.number.0 == LIVE_LOG_TRACK {
            return Err(StoreError::Refused(Refused::TrackNumberTaken { number: def.number.0 }));
        }
        let id = self.check_new_identity(def)?;
        self.describe.add_track(def)?;
        let number = def.number.0;
        let fields = EventFields { flags: kind.flags, latest_end: kind.ends == Ends::Spans };
        let live = self.live.add_track(def.clone(), TrackId(id));
        let t = EventTrack {
            id,
            number,
            clock: def.clock.0,
            kind,
            sticky: def.sticky,
            def: def.clone(),
            next_item: 0,
            sealed_last: None,
            live,
            tree: EventTree::new(id, number, fields, 0),
            newest: None,
            logged: self.options.live_log.is_some(),
            open_since: None,
        };
        if t.logged {
            // a new track is slow until a chunk of it fills within the latency
            self.log.mark(LiveLogMark { track: number, on: true, first_ordinal: 0 }, t.clock, 0)?;
        }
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
        if self.series.len() >= self.options.series_tracks_max as usize {
            return Err(StoreError::Refused(Refused::SeriesTracksMax { max: self.options.series_tracks_max }));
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
    /// may come out of order by start; one starting before the newest sealed item goes to the backfill result.
    pub fn push(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), StoreError> {
        let t = self.tracks.get(&track).ok_or(StoreError::Refused(Refused::UnknownTrack { number: track }))?;
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        if end < start {
            return Err(bad(ItemRule::EndsBeforeStart));
        }
        if t.kind.ends == Ends::Instants && end != start {
            return Err(bad(ItemRule::SpanOnInstants));
        }
        if !t.kind.flags && flags != 0 {
            return Err(bad(ItemRule::FlagsWithout));
        }
        if u32::try_from(payload.len()).is_err() {
            return Err(bad(ItemRule::TooLarge { len: payload.len() }));
        }
        if t.sealed_last.is_some_and(|last| start.0 < last) {
            return self.push_late(track, start, end, flags, payload);
        }
        // an item that may not fit a block with others must at least fit one alone; the window holds it like any other
        if lz4_max_len(payload.len()) >= MAX_BLOCK_LEN / 2 && !item_fits(t.kind, start.0, end.0, flags, payload)? {
            return Err(bad(ItemRule::TooLarge { len: payload.len() }));
        }
        let (_, open) = t.live.insert(start.0, end.0, flags, payload);
        self.logged_item(track, open, (start.0, end.0, flags, payload))?;
        let t = self.tracks.get(&track).expect("looked up above");
        let chunk = self.options.chunk_items.clamp(1, CHUNK_ITEMS_MAX) as usize;
        let window = self.options.window as usize;
        // only items past the window may be sealed: the newest `window` stay open for items out of order
        let front = open.saturating_sub(window);
        let seal = if front >= chunk {
            chunk
        } else {
            let chunk_bytes = self.options.chunk_bytes;
            t.live.with_open(|o| front_reaching(o, front, chunk_bytes))
        };
        if seal > 0 {
            self.check_fast(track)?;
            self.seal_front(track, seal)?;
        }
        self.flush_log_if_due()
    }

    /// The live log's part of a push: the item logged when its track is, the open chunk's age started when it was
    /// empty, a slow track's log switched on.
    fn logged_item(&mut self, track: u32, open: usize, item: (i64, i64, u32, &[u8])) -> Result<(), StoreError> {
        let Some(now) = self.options.live_log.as_ref().map(|l| l.clock.now()) else {
            return Ok(());
        };
        let t = self.tracks.get_mut(&track).expect("a pushed item's track exists");
        if open == 1 {
            t.open_since = Some(now);
        }
        if t.logged {
            self.log.item(t.kind, t.number, t.clock, item)?;
            return Ok(());
        }
        self.check_slow(track, now)
    }

    /// Switch track `track`'s log on when its open chunk is older than the latency: a mark, then every open item.
    fn check_slow(&mut self, track: u32, now: Duration) -> Result<(), StoreError> {
        let Some(latency) = self.options.live_log.as_ref().map(|l| l.latency) else {
            return Ok(());
        };
        let t = self.tracks.get_mut(&track).expect("checked tracks exist");
        if t.logged || t.open_since.is_none_or(|s| now.saturating_sub(s) < latency) {
            return Ok(());
        }
        t.logged = true;
        let open = t.live.with_open(OpenChunk::clone);
        let at = open.starts.first().copied().unwrap_or(0);
        self.log.mark(LiveLogMark { track, on: true, first_ordinal: t.next_item }, t.clock, at)?;
        self.log.open_chunk(t.kind, track, t.clock, &open)
    }

    /// Switch track `track`'s log off when its open chunk filled within the latency; called before a full chunk is
    /// sealed.
    fn check_fast(&mut self, track: u32) -> Result<(), StoreError> {
        let Some(live) = self.options.live_log.as_ref() else {
            return Ok(());
        };
        let now = live.clock.now();
        let t = self.tracks.get_mut(&track).expect("checked tracks exist");
        if t.logged && t.open_since.is_some_and(|s| now.saturating_sub(s) < live.latency) {
            t.logged = false;
            self.log.mark(LiveLogMark { track, on: false, first_ordinal: t.next_item }, t.clock, 0)?;
        }
        Ok(())
    }

    /// Write the live log when the latency allows no more waiting or a block's worth waits.
    fn flush_log_if_due(&mut self) -> Result<(), StoreError> {
        let Some(live) = self.options.live_log.as_ref() else {
            return Ok(());
        };
        let now = live.clock.now();
        if self.log.bytes() >= LOG_FLUSH_BYTES || now.saturating_sub(self.log.flushed) >= live.latency / 2 {
            self.write_log(now)?;
        }
        Ok(())
    }

    /// Write the live log now, after the describe set when it changed: a reader knows a track before its items.
    fn write_log(&mut self, now: Duration) -> Result<(), StoreError> {
        if self.log.bytes() > 0 {
            self.flush_events_describe()?;
        }
        self.log.flush(self.chain.writer()?, now)
    }

    /// Let time pass for the live log: tracks whose open chunk got old are logged, and the log is written when due.
    /// A live writer calls it at least every half latency while items may be open, also when none come.
    pub fn tick(&mut self) -> Result<(), StoreError> {
        if let Some(b) = self.backfill.as_mut() {
            b.tick()?;
        }
        let Some(now) = self.options.live_log.as_ref().map(|l| l.clock.now()) else {
            return Ok(());
        };
        let numbers: Vec<u32> = self.tracks.keys().copied().collect();
        for n in numbers {
            self.check_slow(n, now)?;
        }
        self.flush_log_if_due()
    }

    /// Append a late item of events track `track` to the backfill result, made with the first one.
    fn push_late(&mut self, track: u32, start: Tick, end: Tick, flags: u32, payload: &[u8]) -> Result<(), StoreError> {
        if self.depth >= BACKFILL_DEPTH_MAX {
            return Err(StoreError::Refused(Refused::BadItem { track, why: ItemRule::TooLate }));
        }
        if self.backfill.is_none() {
            let run = backfill_run(&self.run, self.dir.id());
            let root = self.dir.path().parent().expect("a result folder is under its root").to_path_buf();
            let mut b = ResultWriter::create_at(&root, &run, self.options.clone(), self.depth + 1)?;
            let ready = (|| {
                for c in &self.clocks {
                    b.add_clock(c)?;
                }
                for m in &self.maps {
                    b.add_map(m)?;
                }
                self.live.set_backfill(b.live())
            })();
            if let Err(e) = ready {
                b.discard();
                return Err(e);
            }
            self.backfill = Some(Box::new(b));
        }
        let def = &self.tracks.get(&track).expect("a late item's track exists").def;
        let b = self.backfill.as_mut().expect("made above");
        if !b.tracks.contains_key(&track) {
            b.add_events_track(def)?;
        }
        b.push(track, start, end, flags, payload)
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

    /// Seal every track's open chunk now, so its items and samples are in the files (a live writer's flush); the
    /// backfill result's too.
    pub fn seal_all(&mut self) -> Result<(), StoreError> {
        if let Some(b) = self.backfill.as_mut() {
            b.seal_all()?;
        }
        let numbers: Vec<u32> = self.tracks.keys().copied().collect();
        numbers.into_iter().try_for_each(|n| self.seal(n))?;
        let numbers: Vec<u32> = self.series.keys().copied().collect();
        numbers.into_iter().try_for_each(|n| self.seal_series(n))
    }

    /// Seal events track `number`'s whole open chunk.
    fn seal(&mut self, number: u32) -> Result<(), StoreError> {
        let n = self.tracks.get(&number).map_or(0, |t| t.live.with_open(OpenChunk::len));
        self.seal_front(number, n)
    }

    /// Seal the oldest `n` items of events track `number`'s open chunk, cutting to a new piece first when the policy
    /// says so. They are encoded and written while readers still see them open; then, in one short critical section,
    /// they leave the open chunk and their chunks join the sealed ones.
    fn seal_front(&mut self, number: u32, n: usize) -> Result<(), StoreError> {
        if n == 0 || !self.tracks.contains_key(&number) {
            return Ok(());
        }
        // a chunk follows the log records of its items
        let now = self.options.live_log.as_ref().map(|l| l.clock.now());
        if let Some(now) = now {
            self.write_log(now)?;
        }
        if self.chain.cut_due(&self.options.cut)? {
            self.cut_events()?;
        }
        self.flush_events_describe()?;
        let t = self.tracks.get_mut(&number).expect("checked above");
        let batch = t.live.with_open(|o| o.front(n));
        let chunks = t.write_batch(&mut self.chain, &self.piece, &batch)?;
        t.live.sealed(n, chunks);
        if now.is_some() {
            t.open_since = now.filter(|_| t.live.with_open(|o| !o.is_empty()));
        }
        t.sealed_last = batch.starts.last().copied();
        if t.sticky
            && let (Some(&start), Some(&end), Some(&flags), Some(payload)) =
                (batch.starts.last(), batch.ends.last(), batch.flags.last(), batch.payloads().last())
        {
            t.newest = Some((start, event_record(t.kind, start, end, flags, payload)?));
        }
        t.next_item += n as u64;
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
        self.piece = Arc::new(PieceLoc { seq: self.chain.seq, ..PieceLoc::clone(&self.piece) });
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
        let backfill = match self.backfill.take() {
            Some(b) => Some(Box::new(b.end(state, reason)?)),
            None => None,
        };
        self.seal_all()?;
        if let Some(now) = self.options.live_log.as_ref().map(|l| l.clock.now()) {
            self.write_log(now)?;
        }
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
        Ok(ResultFinished { dir: self.dir, state, events, series, backfill })
    }
}
