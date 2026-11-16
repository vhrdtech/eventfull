//! A series track being written through its handle, [SeriesWriter]: in the shared chain with the events tracks, or
//! in a chain of its own when its rate is high.
//!
//! A series in the shared chain keeps its open frames in its handle and its summaries under the shared lock
//! ([SharedSeries]): a seal encodes the frames first, then writes the chunk and feeds the summaries under the lock, so
//! a cut of the chain by any track ends the summaries in their piece. A series with a chain of its own keeps both in
//! its handle and takes the shared lock only to write describe records added since its chain last wrote.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::{Clock, Tick};
use shrink_wrap::prelude::*;
use ww_tape::chunk::chunk_len;
use ww_tape::summary::SeriesStart;
use ww_tape::{
    ALIGNMENT, BlockKind, BlockWriter, ClockTime, Codec, ColumnKind, ColumnSpec, FinishState, Finished, MAX_BLOCK_LEN, Magnitude, Ratio64,
    Sample, SampleShape, SeriesSegment, SeriesTimeline, Sticky, TapeWriter, TrackDefOwned, TrackKindOwned,
};

use crate::chain::Chain;
use crate::describe::{DescribeState, Scope};
use crate::error::{CodecError, ItemRule, Refused, StoreError, push_error};
use crate::series::{AnyOpen, AnySummaries, FLAG_RUNS_MAX, SealAt, SeriesOpen, default_codec, series_buf};
use crate::write::{Parked, SeriesChain, Shared, SharedSeries, StickyRecord};

/// Most bytes of a segment record block: one record of a [SeriesSegment] and the block's head.
const SEGMENT_BLOCK_BYTES: usize = 256;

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

/// Bytes per second of sample values a series of `shape` and `period` (ticks per sample) declares on `clock`; None
/// when it is not known: a clock rate that is not a ratio of 64-bit integers, or a zero period.
fn declared_bytes_per_s(clock: &Clock, shape: SampleShape, period: Ratio64) -> Option<u128> {
    let (rate_num, rate_den) = clock.rate().to_ratio64()?.parts();
    let (period_num, period_den) = period.parts();
    let frame_bits = u128::from(shape.element.scalar_bits()) * u128::from(shape.lanes()?);
    // frame bytes x ticks per second / ticks per sample
    let num = frame_bits.checked_mul(u128::from(rate_num))?.checked_mul(u128::from(period_den))?;
    let den = 8u128.checked_mul(u128::from(rate_den))?.checked_mul(u128::from(period_num))?;
    num.checked_div(den)
}

/// Write segment `s` of track `number` on clock `clock` as a record at its first sample's tick.
fn write_segment(writer: &mut TapeWriter, clock: u32, number: u32, period: Ratio64, s: &SeriesSegment) -> Result<StickyRecord, StoreError> {
    let tick = s.first_tick(period).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
    let item = s.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let mut buf = vec![0u8; SEGMENT_BLOCK_BYTES];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.next_id(), &[clock])?;
    b.push(number, ClockTime::new(clock, tick), &[&item]).map_err(push_error)?;
    let len = b.finish();
    writer.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
    Ok(StickyRecord { clock, at: tick, item })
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
    open: Box<dyn AnyOpen>,
    /// Its own chain; None in the shared chain
    own: Option<Own>,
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

    /// Write what the own chain has not written of the describe records, the current segment as its sticky record.
    fn flush_own_describe(chain: &mut Chain, describe: &DescribeState, sticky: &StickyRecord, number: u32) -> Result<(), StoreError> {
        let sticky = [Sticky {
            track: number,
            at: ClockTime::new(sticky.clock, sticky.at),
            item: &sticky.item,
        }];
        chain.flush_describe(describe, &sticky)
    }

    /// The current segment as its sticky record.
    fn sticky(&self) -> Result<StickyRecord, StoreError> {
        let s = self.segment();
        let at = s.first_tick(self.period).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        Ok(StickyRecord {
            clock: self.clock,
            at,
            item: s.to_ww_bytes_owned().map_err(StoreError::Encode)?,
        })
    }

    /// Before a chunk of the own chain: a cut when due (summaries ended in the old piece, started in the new), and
    /// the describe records added since the chain last wrote.
    fn before_own_chunk(&mut self, shared: &Shared) -> Result<(), StoreError> {
        let next = self.start_at(self.next_index);
        let sticky = self.sticky()?;
        let own = self.own.as_mut().expect("called for a series with its own chain");
        if own.chain.cut_due(&shared.options.cut)? {
            own.summaries.restart(own.chain.writer()?, None)?;
            own.chain.cut(true)?;
            own.summaries.restart(own.chain.writer()?, Some(next))?;
        }
        if own.chain.describe_due(shared.describe_len.load(Ordering::Acquire)) {
            let core = shared.core();
            Self::flush_own_describe(&mut own.chain, &core.describe, &sticky, self.number)?;
        }
        Ok(())
    }

    /// Append whole frames handed with `flags`; see [SeriesWriter::push_flagged].
    fn push_samples<T: Sample + Send + 'static>(&mut self, shared: &Shared, values: &[T], flags: u32) -> Result<(), StoreError> {
        let track = self.number;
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
            .timeline
            .chunk_ticks(self.next_index, count)
            .map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        let at = SealAt {
            track_id: self.id,
            track_number: self.number,
            first_item: self.next_index,
            first_tick,
            last_tick,
            codec: self.codec,
        };
        let chunk = self.open.encode(&at)?;
        if self.own.is_some() {
            self.before_own_chunk(shared)?;
            let own = self.own.as_mut().expect("checked above");
            let writer = own.chain.writer()?;
            chunk.write(writer, self.open.as_ref())?;
            own.summaries.push(writer, self.open.as_ref())?;
            own.chain.chunks += 1;
        } else {
            let mut core = shared.core();
            core.before_chunk(shared)?;
            let core = &mut *core;
            let writer = core.chain.writer()?;
            chunk.write(writer, self.open.as_ref())?;
            let s = core.series.get_mut(&self.number).expect("a shared series keeps its summaries in the core");
            s.summaries.push(writer, self.open.as_ref())?;
            s.next.first_item = self.next_index + frames;
            core.chain.chunks += 1;
        }
        self.open.clear();
        self.next_index += frames;
        Ok(())
    }

    /// Seal, then go on with the segment `make` gives from the current one and the next index.
    fn new_segment(&mut self, shared: &Shared, make: impl FnOnce(&SeriesSegment, u64) -> SeriesSegment) -> Result<(), StoreError> {
        self.seal(shared)?;
        let current = self.segment();
        let s = make(&current, self.next_index);
        if s.scale == current.scale && s.same_grid(&current) {
            return Ok(());
        }
        if self.next_index == current.first_index {
            // no sample in the current segment: it gives way to the new one
            return Err(StoreError::Refused(Refused::BadItem { track: self.number, why: ItemRule::EmptySegment }));
        }
        self.timeline.push(s).map_err(|e| StoreError::Codec(CodecError::Series(e)))?;
        let start = self.start_at(self.next_index);
        // the record is the segment; whole describe sets from here on repeat it as the track's sticky record
        if let Some(own) = self.own.as_mut() {
            let writer = own.chain.writer()?;
            write_segment(writer, self.clock, self.number, self.period, &s)?;
            own.summaries.segment(writer, s, start)?;
        } else {
            let mut core = shared.core();
            core.flush_describe()?;
            let core = &mut *core;
            let writer = core.chain.writer()?;
            let sticky = write_segment(writer, self.clock, self.number, self.period, &s)?;
            core.sticky.insert(self.number, sticky);
            let shared_series = core.series.get_mut(&self.number).expect("a shared series keeps its summaries in the core");
            shared_series.summaries.segment(writer, s, start)?;
            shared_series.next = start;
        }
        Ok(())
    }

    /// End the own chain in `state`: summaries ended, the describe records added since it last wrote, the finish.
    /// None for a series in the shared chain, which ends with it.
    pub fn finish_own(self: Box<Self>, describe: &DescribeState, state: FinishState) -> Result<Option<Vec<Finished>>, StoreError> {
        let sticky = self.sticky()?;
        let number = self.number;
        let Some(mut own) = self.own else {
            return Ok(None);
        };
        own.summaries.restart(own.chain.writer()?, None)?;
        Self::flush_own_describe(&mut own.chain, describe, &sticky, number)?;
        own.chain.finish(state).map(Some)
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
        SeriesWriter { shared, t: Some(t) }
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
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.0 }));
        };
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
            return Err(series_err(ww_tape::SeriesError::Def("samples in a media file are not written to a run")));
        }
        let shape = series.shape;
        // checks the element, channels and summaries as a decoded definition is checked
        let bytes = series.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        ww_tape::SeriesDef::from_ww_bytes(&bytes).map_err(|_e| series_err(ww_tape::SeriesError::Def("an invalid series definition")))?;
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
        series: &ww_tape::SeriesDefOwned,
        first_tick: Tick,
        codec: Option<Codec>,
        own: bool,
    ) -> Result<(SeriesTrack, Box<dyn AnySummaries>), StoreError> {
        let series_err = |e| StoreError::Codec(CodecError::Series(e));
        let shape = series.shape;
        // samples in their device format in a chain of their own, read in place; compact in the shared chain
        let codec = codec.unwrap_or(if own { Codec::RAW } else { default_codec(shape.element) });
        ww_tape::samples::max_encoded_len(codec, shape, 1).map_err(|e| StoreError::Codec(CodecError::Samples(e)))?;
        let (open, mut summaries) =
            series_buf(shape, series.summaries).ok_or(series_err(ww_tape::SeriesError::Def("an element this writer doesn't know")))?;
        let mut timeline = SeriesTimeline::new(series.period);
        timeline.push(SeriesSegment::start(0, first_tick.0, series.scale)).map_err(series_err)?;
        let frame_bits = u64::from(shape.element.scalar_bits()) * shape.lanes().map_or(1, u64::from);
        let wanted = ((shared.options.chunk_bytes as u64).saturating_mul(8) / frame_bits.max(1)).clamp(1, u64::from(u32::MAX));
        let chunk_frames =
            series_chunk_frames(codec, shape, wanted).ok_or(series_err(ww_tape::SeriesError::Def("a sample too large for a block")))?;
        let id = shared.check_track(def)?;
        let t = SeriesTrack {
            id,
            number: def.number.0,
            clock: def.clock.0,
            codec,
            shape,
            period: series.period,
            chunk_frames,
            next_index: 0,
            timeline,
            open,
            own: None,
        };
        summaries.begin(t.start_at(0))?;
        t.sticky()?;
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
        let first = t.segment();
        let start = t.start_at(0);
        let sticky = t.sticky()?;
        let mut summaries = Some(summaries);
        let scope = if own { Scope::Series(number) } else { Scope::Events };
        let note = shape.element.scalar().is_float().then_some(StoreNote::FloatSeries { track: TrackId(id) });
        let own_chain = if own {
            let dir = shared.dir.series(TrackId(id));
            let made = Chain::create(dir.clone(), scope, shared.dir.id(), id, &shared.options);
            let added = made.and_then(|chain| {
                let mut core = shared.core();
                shared.add_track(&mut core, def, scope, note).map(|_| (chain, core))
            });
            match added {
                Ok((mut chain, core)) => {
                    let flushed = SeriesTrack::flush_own_describe(&mut chain, &core.describe, &sticky, number);
                    drop(core);
                    let written = flushed.and_then(|()| write_segment(chain.writer()?, t.clock, number, t.period, &first).map(drop));
                    if let Err(e) = written {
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
            let core = &mut *core;
            let written = core
                .flush_describe()
                .and_then(|()| write_segment(core.chain.writer()?, t.clock, number, t.period, &first));
            match written {
                Ok(segment) => {
                    core.sticky.insert(number, segment);
                    core.series
                        .insert(number, SharedSeries { summaries: summaries.take().expect("made above"), next: start });
                    None
                }
                Err(e) => {
                    shared.park(number, Parked::Dead);
                    return Err(e);
                }
            }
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
        let room = core.own_chains < shared.options.own_chains_max;
        let own = match chain {
            SeriesChain::Own if !room => return Err(StoreError::Refused(Refused::OwnChainsMax { max: shared.options.own_chains_max })),
            SeriesChain::Own => true,
            SeriesChain::Shared => false,
            SeriesChain::Auto => {
                let clock = (def.clock.0 as usize).checked_sub(1).and_then(|i| core.clocks.get(i));
                let clock = clock.ok_or(StoreError::Refused(Refused::UnknownClockNumber { number: def.clock.0 }))?;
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
    /// numbers of the track's element at the current segment's scale.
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
    /// scale. Refused when `tick` is not after the last sample.
    pub fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().new_segment(&shared, |s, next| SeriesSegment::start(next, tick.0, s.scale))
    }

    /// Change the scale from the next sample on, keeping the time grid: what a stored number is worth in the sample
    /// type's unit (a prefix change of an autoranging device).
    pub fn rescale(&mut self, scale: Magnitude) -> Result<(), StoreError> {
        self.shared.check_open()?;
        let shared = Arc::clone(&self.shared);
        self.t().new_segment(&shared, |s, next| s.rescaled(next, scale))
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
