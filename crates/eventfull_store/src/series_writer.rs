//! A series track being written through its handle, [SeriesWriter]: in the shared chain with the events tracks, or
//! in a chain of its own when its rate is high.
//!
//! A series in the shared chain keeps its open frames in its handle and its summaries under the shared lock
//! ([SharedSeries]): a seal encodes the frames first, then writes the chunk and feeds the summaries under the lock, so
//! a cut of the chain by any track ends the summaries in their piece. A series with a chain of its own keeps both in
//! its handle, with its chain's definitions, and takes the shared lock only to take what the run added since.
//!
//! Each series chunk's head carries its samples' [SeriesGrid] and scale: a gap or a change of scale holds from the
//! next chunk on, and a series track has no records.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::{Clock, Tick};
use shrink_wrap::prelude::*;
use ww_tape::chunk::{SERIES_GRID_LEN, chunk_len};
use ww_tape::series::SeriesStretch;
use ww_tape::{
    ALIGNMENT, BlockKind, ChunkHead, CloseReason, Codec, ColumnKind, ColumnSpec, EndMode, MAX_BLOCK_LEN, Magnitude, Ratio64, Sample,
    SampleShape, SeriesError, SeriesGrid, TrackDefOwned, TrackKindOwned,
};
use ww_tape_summary::SeriesStart;

use crate::chain::{Chain, ClosedPiece};
use crate::describe::{DescribeState, Scope};
use crate::error::{CodecError, ItemRule, Refused, StoreError};
use crate::project::run::{Sends, TrackOut};
use crate::series::{AnyOpen, AnySummaries, FLAG_RUNS_MAX, SealAt, SeriesOpen, default_codec, series_buf};
use crate::write::{Parked, SeriesChain, Shared, SharedSeries};

/// The most frames, at most `wanted`, whose chunk fits a block in `codec` whatever the alignment padding; None when
/// not even one does.
fn series_chunk_frames(codec: Codec, shape: SampleShape, wanted: u64) -> Option<u64> {
    let fits = |frames: u64| {
        usize::try_from(frames)
            .ok()
            .and_then(|f| ww_tape::samples::max_encoded_len(codec, shape, f).ok())
            .is_some_and(|len| {
                let spec = ColumnSpec { kind: ColumnKind::Samples, codec, param: 0, len };
                // a head without a grid, plus the longest grid a later scale may take
                let grid_max = SERIES_GRID_LEN + ww_tape::series::SCALE_LEN_MAX;
                chunk_len(&HEAD_NO_GRID, &[spec], ALIGNMENT as usize - 1).saturating_add(grid_max) <= MAX_BLOCK_LEN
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

/// Bytes per second of sample values a series of `shape` and `period` (ticks per sample) declares on `clock`; None
/// when it is not known: a clock rate that is not a ratio of 64-bit integers, or a zero period.
fn declared_bytes_per_s(clock: &Clock, shape: SampleShape, period: Ratio64) -> Option<u128> {
    let (rate_num, rate_den) = clock.rate().to_ratio64()?.parts();
    let (period_num, period_den) = period.parts();
    let frame_bits = u128::from(shape.element.container_bits()) * u128::from(shape.lanes()?);
    // frame bytes x ticks per second / ticks per sample
    let num = frame_bits.checked_mul(u128::from(rate_num))?.checked_mul(u128::from(period_den))?;
    let den = 8u128.checked_mul(u128::from(rate_den))?.checked_mul(u128::from(period_num))?;
    num.checked_div(den)
}

/// A series chunk head with no grid: what [series_chunk_frames] measures a chunk's other bytes with.
const HEAD_NO_GRID: ChunkHead = ChunkHead {
    kind: BlockKind::Series,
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

/// Whether series track `def` keeps summaries.
fn def_summaries(def: &TrackDefOwned) -> bool {
    matches!(&def.kind, TrackKindOwned::Series(s) if s.summaries.is_some())
}

fn series_err(e: SeriesError) -> StoreError {
    StoreError::Codec(CodecError::Series(e))
}

/// A series' own chain and its summaries.
struct Own {
    chain: Chain,
    summaries: Box<dyn AnySummaries>,
}

/// One series track's writer: what its handle holds, and the run while no handle does.
pub(crate) struct SeriesTrack {
    pub id: u64,
    number: u32,
    codec: Codec,
    shape: SampleShape,
    period: Ratio64,
    /// Frames after which the open chunk is sealed
    chunk_frames: u64,
    /// Index of the open chunk's first sample
    next_index: u64,
    /// The grid and scale of the open chunk's samples
    grid: SeriesGrid,
    /// The first sample on [Self::grid] at its scale
    grid_from: u64,
    open: Box<dyn AnyOpen>,
    /// Its own chain; None in the shared chain
    own: Option<Own>,
    /// Where its chunks go in a project file, with their summary leaves: the project's mux keeps its summaries
    out: Option<TrackOut>,
    /// Reopened, and not yet told when its next sample is: samples are refused until [SeriesWriter::gap],
    /// [SeriesWriter::restart] or [SeriesWriter::continue_grid]
    needs_time: bool,
}

impl SeriesTrack {
    /// Where the series' summaries start again at sample `index`, on the current grid.
    fn start_at(&self, index: u64) -> SeriesStart {
        SeriesStart {
            track_id: ww_tape::TrackId::new(self.id),
            track_number: ww_tape::TrackNum::new(self.number),
            shape: self.shape,
            first_item: ww_tape::ItemNum::new(index),
            grid: self.grid,
            period: self.period,
            tile: ww_tape::TileCoords::NONE,
            tile_cells: 1,
        }
    }

    /// Take what the run added to its describe state into the own chain `chain`, under the shared lock when there is
    /// anything to take.
    fn sync_own(chain: &mut Chain, shared: &Shared) -> Result<(), StoreError> {
        if chain.describe_due(shared.describe_len.load(Ordering::Acquire)) {
            let core = shared.core();
            chain.sync(&core.describe)?;
        }
        Ok(())
    }

    /// Before a chunk or a new grid of the own chain: a cut when due (summaries ended in the old piece, started in the
    /// new), then what the run added since the chain last took it. Every cut of an own chain is made here.
    fn before_own_chunk(&mut self, shared: &Shared) -> Result<(), StoreError> {
        let next = self.start_at(self.next_index);
        let number = self.number;
        let own = self.own.as_mut().expect("called for a series with its own chain");
        if own.chain.cut_due(Some(number), shared.describe_len.load(Ordering::Acquire)) {
            own.summaries.restart(&mut own.chain.out()?, None)?;
            own.chain.cut()?;
            Self::sync_own(&mut own.chain, shared)?;
            own.summaries.restart(&mut own.chain.out()?, Some(next))?;
        }
        Self::sync_own(&mut own.chain, shared)
    }

    /// Append whole frames handed with `flags`; see [SeriesWriter::push_flagged].
    fn push_samples<T: Sample + Send + 'static>(&mut self, shared: &Shared, values: &[T], flags: u32) -> Result<(), StoreError> {
        let track = self.number;
        if self.needs_time {
            return Err(StoreError::Refused(Refused::NeedsTime { track }));
        }
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        let lanes = self.open.as_any_mut().downcast_mut::<SeriesOpen<T>>().ok_or(bad(ItemRule::WrongSampleType))?.lanes;
        if !values.len().is_multiple_of(lanes) {
            return Err(bad(ItemRule::NotWholeFrames));
        }
        let mut rest = values;
        while !rest.is_empty() {
            if self.open.flag_runs() >= FLAG_RUNS_MAX {
                self.seal(shared)?;
            }
            let open = self.open.open_frames();
            let room = usize::try_from(self.chunk_frames.saturating_sub(open)).unwrap_or(usize::MAX).max(1);
            let take = room.min(rest.len() / lanes) * lanes;
            let (now, later) = rest.split_at(take);
            let buf = self.open.as_any_mut().downcast_mut::<SeriesOpen<T>>().expect("the type was checked above");
            buf.extend(now, flags);
            rest = later;
            if self.open.open_frames() >= self.chunk_frames {
                self.seal(shared)?;
            }
        }
        Ok(())
    }

    /// Seal the open frames as one chunk: encoded first, then written with the summaries fed.
    pub fn seal(&mut self, shared: &Shared) -> Result<(), StoreError> {
        let frames = self.open.open_frames();
        if frames == 0 {
            return Ok(());
        }
        let count = u32::try_from(frames).map_err(|_e| StoreError::Refused(Refused::TooMany))?;
        let (first_tick, last_tick) = self
            .grid
            .chunk_ticks(self.period, ww_tape::ItemNum::new(self.next_index), count)
            .map_err(series_err)?;
        let at = SealAt {
            track_id: self.id,
            track_number: self.number,
            first_item: self.next_index,
            first_tick,
            last_tick,
            grid: self.grid,
            codec: self.codec,
        };
        let chunk = self.open.encode(&at)?;
        if let Some(out) = self.out.as_mut() {
            chunk.send(out, self.open.as_ref())?;
        } else if self.own.is_some() {
            self.before_own_chunk(shared)?;
            let own = self.own.as_mut().expect("checked above");
            let mut out = own.chain.out()?;
            chunk.write(&mut out, self.open.as_ref())?;
            own.summaries.push(&mut out, self.open.as_ref())?;
        } else {
            let mut core = shared.core();
            core.before_chunk(shared, self.number)?;
            let core = &mut *core;
            let mut out = core.chain.out()?;
            chunk.write(&mut out, self.open.as_ref())?;
            let s = core.series.get_mut(&self.number).expect("a shared series keeps its summaries in the core");
            s.summaries.push(&mut out, self.open.as_ref())?;
            s.next.first_item = ww_tape::ItemNum::new(self.next_index + frames);
        }
        self.open.clear();
        self.next_index += frames;
        shared.live.series_sealed(eventfull_core::TrackId(self.id));
        Ok(())
    }

    /// Seal, then go on with the grid `make` gives from the current one and the next index. A new grid starts more
    /// than a period after the last sample ([ww_tape::series::is_gap]).
    fn new_grid(&mut self, shared: &Shared, make: impl FnOnce(&SeriesGrid, u64) -> SeriesGrid) -> Result<(), StoreError> {
        self.set_grid(shared, make)?;
        self.needs_time = false;
        Ok(())
    }

    /// [Self::new_grid], `needs_time` left as it is.
    fn set_grid(&mut self, shared: &Shared, make: impl FnOnce(&SeriesGrid, u64) -> SeriesGrid) -> Result<(), StoreError> {
        self.seal(shared)?;
        let current = self.grid;
        let g = make(&current, self.next_index);
        if g == current {
            return Ok(());
        }
        if self.next_index == 0 {
            // no sample yet: nothing names the first grid, the new one takes its place
            g.chunk_ticks(self.period, ww_tape::ItemNum::ZERO, 1).map_err(series_err)?;
            self.grid = g;
            let start = self.start_at(0);
            if self.out.is_some() {
                // the project's mux takes the grid from each chunk's head
            } else if let Some(own) = self.own.as_mut() {
                own.summaries.begin(start)?;
            } else {
                let mut core = shared.core();
                let s = core.series.get_mut(&self.number).expect("a shared series keeps its summaries in the core");
                s.summaries.begin(start)?;
                s.next = start;
            }
            return Ok(());
        }
        if self.next_index == self.grid_from {
            // no sample on the current grid: it gives way to the new one
            return Err(StoreError::Refused(Refused::BadItem { track: self.number, why: ItemRule::EmptySegment }));
        }
        let first_item = self.next_index;
        g.chunk_ticks(self.period, ww_tape::ItemNum::new(first_item), 1).map_err(series_err)?;
        if !g.same_grid(&current) {
            let last = current
                .tick(self.period, ww_tape::ItemNum::new(first_item - 1))
                .ok_or(series_err(SeriesError::NoSamples { first_item: ww_tape::ItemNum::new(first_item) }))?;
            if !ww_tape::series::is_gap(self.period, last, g.grid_tick) {
                return Err(series_err(SeriesError::GridTooClose { first_item: ww_tape::ItemNum::new(first_item) }));
            }
        }
        self.grid = g;
        self.grid_from = first_item;
        let start = self.start_at(first_item);
        if self.out.is_some() {
            // the project's mux takes the grid from each chunk's head
        } else if self.own.is_some() {
            self.before_own_chunk(shared)?;
            let own = self.own.as_mut().expect("checked above");
            own.summaries.set_grid(&mut own.chain.out()?, g, start)?;
        } else {
            let mut core = shared.core();
            core.flush_describe()?;
            // a restart of the summaries writes blocks of the track: room for its definitions
            core.make_room(Some(self.number))?;
            let core = &mut *core;
            let mut out = core.chain.out()?;
            let shared_series = core.series.get_mut(&self.number).expect("a shared series keeps its summaries in the core");
            shared_series.summaries.set_grid(&mut out, g, start)?;
            shared_series.next = start;
        }
        Ok(())
    }

    /// Series track `def` of a reopened run, parked as needing a time: `last` is the last stretch of its samples in
    /// the files, `own` its chain of its own, reopened and cut. Its summaries start in the current piece, at its next
    /// sample on its last grid. The codec is the one [RunWriter::add_series_track](crate::RunWriter::add_series_track)
    /// takes without one.
    pub(crate) fn reopened(
        shared: &Shared,
        def: &TrackDefOwned,
        last: Option<SeriesStretch>,
        own: Option<Chain>,
    ) -> Result<Box<Self>, StoreError> {
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        };
        let shape = crate::series::series_shape(def).ok_or(series_err(ww_tape::SeriesError::Def("a series' items are numbers")))?;
        let codec = if own.is_some() { Codec::RAW } else { default_codec(shape.element) };
        let (open, mut summaries) = series_buf(shape, series.summaries, shared.options.summary_block_bytes)
            .ok_or(series_err(ww_tape::SeriesError::Def("an element this writer doesn't know")))?;
        let frame_bits = u64::from(shape.element.container_bits()) * shape.lanes().map_or(1, u64::from);
        let wanted = ((shared.options.chunk_bytes as u64).saturating_mul(8) / frame_bits.max(1)).clamp(1, u64::from(u32::MAX));
        let chunk_frames =
            series_chunk_frames(codec, shape, wanted).ok_or(series_err(ww_tape::SeriesError::Def("a sample too large for a block")))?;
        let (next_index, grid, grid_from) = match last {
            Some(l) => (l.end_item.get(), l.grid, l.first_item.get()),
            // no sample: the first gap names the first grid
            None => (0, SeriesGrid::start(0, 0, series.scale), 0),
        };
        let mut t = Self {
            id: crate::describe::track_def_id(def).0,
            number: def.number.get(),
            codec,
            shape,
            period: series.period,
            chunk_frames,
            next_index,
            grid,
            grid_from,
            open,
            own: None,
            out: None,
            needs_time: true,
        };
        let start = t.start_at(next_index);
        summaries.begin(start)?;
        match own {
            Some(chain) => t.own = Some(Own { chain, summaries }),
            None => {
                shared.core().series.insert(t.number, SharedSeries { summaries, next: start });
            }
        }
        Ok(Box::new(t))
    }

    /// Close the own chain for `close`: summaries ended, what the run added since it last took it, the close. None
    /// for a series in the shared chain, which ends with it.
    pub fn finish_own(
        self: Box<Self>,
        describe: &DescribeState,
        close: CloseReason,
        facts: &[eventfull_core::EntryOwned],
    ) -> Result<Option<Vec<ClosedPiece>>, StoreError> {
        let Some(mut own) = self.own else {
            return Ok(None);
        };
        own.chain.close_in_place();
        if own.chain.close_cut_due() {
            own.chain.cut()?;
        }
        own.summaries.restart(&mut own.chain.out()?, None)?;
        own.chain.sync(describe)?;
        own.chain.declare()?;
        crate::facts::write(&mut own.chain.out()?, facts)?;
        own.chain.close(close).map(Some)
    }
}

/// The handle of one series track of a run: owns the track's open frames, used from one thread at a time.
/// Dropped, it goes back to its run ([RunWriter::series](crate::RunWriter::series) takes it again).
pub struct SeriesWriter {
    shared: Arc<Shared>,
    /// Some until dropped
    t: Option<Box<SeriesTrack>>,
}

impl SeriesWriter {
    pub(crate) fn new(shared: Arc<Shared>, t: Box<SeriesTrack>) -> Self {
        Self { shared, t: Some(t) }
    }

    /// Add series track `def` to the run of `shared` and make its handle; see
    /// [RunWriter::add_series_track](crate::RunWriter::add_series_track).
    pub(crate) fn add(
        shared: &Arc<Shared>,
        def: &TrackDefOwned,
        first_tick: Tick,
        codec: Option<Codec>,
        chain: SeriesChain,
    ) -> Result<Self, StoreError> {
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        };
        if def.repeat.state().is_some() {
            return Err(series_err(SeriesError::Def("a series track is a stream track")));
        }
        let Some(shape) = crate::series::series_shape(def) else {
            return Err(series_err(ww_tape::SeriesError::Def("a series' items are numbers")));
        };
        if series.media.is_some() {
            return Err(series_err(ww_tape::SeriesError::Def("samples in a media file are not written to a run")));
        }
        // checks the element, channels and summaries as a decoded definition is checked
        let bytes = series.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        ww_tape::GridDef::from_ww_bytes(&bytes).map_err(|_e| series_err(ww_tape::SeriesError::Def("an invalid series definition")))?;
        let own = Self::reserve_own(shared, def, shape, series.period, chain)?;
        let made = Self::make(shared, def, series, first_tick, codec, own);
        if made.is_err() && own {
            shared.core().own_chains -= 1;
        }
        let (t, summaries) = made?;
        Self::start(shared, def, t, summaries, own)
    }

    /// The track of series `def` before it is added, and its summaries begun; `own`: in a chain of its own.
    fn make(
        shared: &Shared,
        def: &TrackDefOwned,
        series: &ww_tape::GridDefOwned,
        first_tick: Tick,
        codec: Option<Codec>,
        own: bool,
    ) -> Result<(SeriesTrack, Box<dyn AnySummaries>), StoreError> {
        let shape = crate::series::series_shape(def).ok_or(series_err(ww_tape::SeriesError::Def("a series' items are numbers")))?;
        // samples in their device format in a chain of their own, read in place; compact in the shared chain
        let codec = codec.unwrap_or(if own { Codec::RAW } else { default_codec(shape.element) });
        ww_tape::samples::max_encoded_len(codec, shape, 1).map_err(|e| StoreError::Codec(CodecError::Samples(e)))?;
        let (open, mut summaries) = series_buf(shape, series.summaries, shared.options.summary_block_bytes)
            .ok_or(series_err(ww_tape::SeriesError::Def("an element this writer doesn't know")))?;
        let grid = SeriesGrid::start(0, first_tick.0, series.scale);
        grid.chunk_ticks(series.period, ww_tape::ItemNum::ZERO, 1).map_err(series_err)?;
        let frame_bits = u64::from(shape.element.container_bits()) * shape.lanes().map_or(1, u64::from);
        let wanted = ((shared.options.chunk_bytes as u64).saturating_mul(8) / frame_bits.max(1)).clamp(1, u64::from(u32::MAX));
        let chunk_frames =
            series_chunk_frames(codec, shape, wanted).ok_or(series_err(ww_tape::SeriesError::Def("a sample too large for a block")))?;
        let id = shared.check_track(def)?;
        let t = SeriesTrack {
            id,
            number: def.number.get(),
            codec,
            shape,
            period: series.period,
            chunk_frames,
            next_index: 0,
            grid,
            grid_from: 0,
            open,
            own: None,
            out: None,
            needs_time: false,
        };
        summaries.begin(t.start_at(0))?;
        Ok((t, summaries))
    }

    /// Add track `t` of `def` to the run, in a chain of its own when `own`, and make its handle.
    fn start(
        shared: &Arc<Shared>,
        def: &TrackDefOwned,
        mut t: SeriesTrack,
        summaries: Box<dyn AnySummaries>,
        own: bool,
    ) -> Result<Self, StoreError> {
        let (id, number, shape) = (t.id, t.number, t.shape);
        let start = t.start_at(0);
        let mut summaries = Some(summaries);
        let scope = if own { Scope::Series(number) } else { Scope::Events };
        let note = shape.element.scalar().is_float().then_some(StoreNote::FloatSeries { track: TrackId(id) });
        let own_chain = if own {
            let dir = shared
                .dir
                .as_ref()
                .expect("a run kept in memory gives no series a chain of its own")
                .series(TrackId(id));
            let made = Chain::create(&shared.sinks, &dir, (scope, shared.producer()), shared.id, id, &shared.options);
            let added = made.and_then(|chain| {
                let mut core = shared.core();
                shared.add_track(&mut core, def, scope, note).map(|_| (chain, core))
            });
            match added {
                Ok((mut chain, core)) => {
                    let synced = chain.sync(&core.describe);
                    drop(core);
                    if let Err(e) = synced {
                        // added: the run keeps the track as dead, its chain as written so far
                        shared.park(number, Parked::Dead);
                        return Err(e);
                    }
                    Some(chain)
                }
                Err(e) => {
                    shared.core().own_chains -= 1;
                    // nothing names the folder: a later try makes it again
                    std::fs::remove_dir_all(&dir).ok();
                    return Err(e);
                }
            }
        } else {
            let mut core = shared.core();
            shared.add_track(&mut core, def, scope, note)?;
            let sends = Sends::Series { summaries: def_summaries(def) };
            match core.add_to_project(def, id, sends) {
                Ok(Some(out)) => t.out = Some(out),
                Ok(None) => {
                    core.series
                        .insert(number, SharedSeries { summaries: summaries.take().expect("made above"), next: start });
                }
                Err(e) => {
                    // added: the run keeps the track as dead
                    drop(core);
                    shared.park(number, Parked::Dead);
                    return Err(e);
                }
            }
            None
        };
        if let (Some(chain), Some(summaries)) = (own_chain, summaries) {
            t.own = Some(Own { chain, summaries });
        }
        Ok(Self::new(Arc::clone(shared), Box::new(t)))
    }

    /// Whether the series gets a chain of its own, the chain counted when it does: [SeriesChain::Own] is refused
    /// past [RunOptions::own_chains_max](crate::RunOptions::own_chains_max), [SeriesChain::Auto] goes to the
    /// shared chain then, and when its rate is below the threshold or not known.
    fn reserve_own(
        shared: &Shared,
        def: &TrackDefOwned,
        shape: SampleShape,
        period: Ratio64,
        chain: SeriesChain,
    ) -> Result<bool, StoreError> {
        let mut core = shared.core();
        // TODO(CORE-121): a series of a project run with a chain of its own goes to a stream file
        if core.project.is_some() && chain == SeriesChain::Own {
            return Err(StoreError::Refused(Refused::NotInProject { what: "a series chain of its own" }));
        }
        let room = core.own_chains < shared.options.own_chains_max && core.project.is_none();
        let own = match chain {
            SeriesChain::Own if !room => return Err(StoreError::Refused(Refused::OwnChainsMax { max: shared.options.own_chains_max })),
            SeriesChain::Own => true,
            SeriesChain::Shared => false,
            SeriesChain::Auto => {
                let clock = (def.clock.get() as usize).checked_sub(1).and_then(|i| core.clocks.get(i));
                let clock = clock.ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: def.clock.get() }))?;
                room && declared_bytes_per_s(clock, shape, period).is_some_and(|b| b >= u128::from(shared.options.own_chain_bytes_per_s))
            }
        };
        if own {
            core.own_chains += 1;
        }
        Ok(own)
    }

    fn t(&mut self) -> &mut SeriesTrack {
        self.t.as_mut().expect("a handle holds its track until dropped")
    }

    fn track(&self) -> &SeriesTrack {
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

    /// Whether the track has a chain of its own.
    pub fn has_own_chain(&self) -> bool {
        self.track().own.is_some()
    }

    /// Append samples: whole frames (every channel of a sample, a complex value as its two parts), interleaved, as
    /// numbers of the track's element at the current scale.
    pub fn push_samples<T: Sample + Send + 'static>(&mut self, values: &[T]) -> Result<(), StoreError> {
        self.push_flagged(values, 0)
    }

    /// Append samples as [Self::push_samples] does, handed with `flags`: the summaries' flags statistic is the OR of
    /// the flags of a node's samples (a driver's overrun or a lost lock).
    pub fn push_flagged<T: Sample + Send + 'static>(&mut self, values: &[T], flags: u32) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().push_samples(&shared, values, flags)
    }

    /// Start a new stretch after a gap or a restart: the next sample is at `tick`, on a new grid, at the current
    /// scale. Refused when `tick` is not more than a period after the last sample ([SeriesError::GridTooClose]).
    /// Before the first sample, `tick` replaces the first sample's tick the track was added with: a producer that
    /// declares its tracks before its first sample learns the tick later.
    pub fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().new_grid(&shared, |g, next| SeriesGrid::start(next, tick.0, g.scale))
    }

    /// Start a new stretch after a gap or a restart at another scale: the next sample is at `tick`, on a new grid,
    /// each stored number worth `scale` (a device restarted in another range). [Self::gap] then [Self::rescale]
    /// would leave the stretch between them without a sample, which is refused.
    pub fn restart(&mut self, tick: Tick, scale: Magnitude) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().new_grid(&shared, |_, next| SeriesGrid::start(next, tick.0, scale))
    }

    /// Change the scale from the next sample on, keeping the time grid: what a stored number is worth in the sample
    /// type's unit (a prefix change of an autoranging device).
    pub fn rescale(&mut self, scale: Magnitude) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        let t = self.t();
        if t.needs_time {
            return Err(StoreError::Refused(Refused::NeedsTime { track: t.number }));
        }
        t.set_grid(&shared, |g, _| g.rescaled(scale))
    }

    /// Go on with the next sample on the last grid of a reopened run's series, as if no time passed while the run was
    /// closed. A reopened series refuses samples until told when the next one is: by this, or by [Self::gap] or
    /// [Self::restart] when time passed. Nothing to do elsewhere. Refused with [Refused::NeedsTime] for a series with
    /// no sample: it has no grid to go on with, so [Self::gap] names its first tick.
    pub fn continue_grid(&mut self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let t = self.t();
        if t.needs_time && t.next_index == 0 {
            return Err(StoreError::Refused(Refused::NeedsTime { track: t.number }));
        }
        t.needs_time = false;
        Ok(())
    }

    /// Seal the open frames now, so they are in the files (a live writer's flush).
    pub fn seal(&mut self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().seal(&shared)
    }
}

impl core::fmt::Debug for SeriesWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SeriesWriter")
            .field("number", &self.t.as_ref().map(|t| t.number))
            .finish_non_exhaustive()
    }
}

impl Drop for SeriesWriter {
    fn drop(&mut self) {
        if let Some(t) = self.t.take() {
            self.shared.park(t.number, Parked::Series(t));
        }
    }
}
