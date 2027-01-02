//! A series track being written through its handle, [SeriesWriter]: in the project file with the events tracks, or
//! in a stream file of its own when its producer asks for one.
//!
//! A series in the project file keeps its open frames in its handle: a seal encodes the frames and sends the chunk
//! with its summary leaves through the track's sender; the project's mux keeps its summaries. A series with a stream
//! file keeps its summaries in its handle, with its file's definitions, and takes the run's lock only to take what the
//! run added since.
//!
//! Each series chunk's head carries its samples' [SeriesGrid] and scale: a gap or a change of scale holds from the
//! next chunk on, and a series track has no records.

use logweaver_marks::span;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::chunk::{SERIES_GRID_LEN, chunk_len};
use ww_tape::flag_runs::FLAG_RUN_LEN;
use ww_tape::{
    ALIGNMENT, BlockKind, ChunkHead, CloseReason, Codec, ColumnKind, ColumnSpec, EndMode, MAX_BLOCK_LEN, Magnitude, Ratio64, Sample,
    SampleShape, SeriesError, SeriesGrid, TrackDefOwned, TrackKindOwned,
};
use ww_tape_summary::SeriesStart;

use crate::chain::{Chain, ClosedPiece};
use crate::describe::{DescribeState, Scope};
use crate::error::{CodecError, ItemRule, Refused, StoreError};
use crate::pieces_writer::PiecesWriter;
use crate::project::own_chains::{Gate, Items, OwnTold};
use crate::project::run::{Sends, TrackOut};
use crate::run_ends::NotedSeries;
use crate::series::{AnyOpen, AnySummaries, FLAG_RUNS_MAX, SealAt, SeriesOpen, default_codec, series_buf};
use crate::write::{Parked, SeriesChain, Shared};

/// The most frames, at most `wanted`, whose chunk fits a block in `codec` whatever their flags and the alignment
/// padding; None when not even one does.
fn series_chunk_frames(codec: Codec, shape: SampleShape, wanted: u64) -> Option<u64> {
    let fits = |frames: u64| {
        usize::try_from(frames)
            .ok()
            .and_then(|f| Some((f, ww_tape::samples::max_encoded_len(codec, shape, f).ok()?)))
            .is_some_and(|(f, len)| {
                let samples = ColumnSpec { kind: ColumnKind::Samples, codec, param: 0, len };
                // each frame flagged otherwise than the one before
                let flags = ColumnSpec {
                    kind: ColumnKind::Flags,
                    codec: Codec::FLAG_RUNS,
                    param: 0,
                    len: f.min(FLAG_RUNS_MAX) * FLAG_RUN_LEN,
                };
                // a head without a grid, plus the longest grid a later scale may take
                let grid_max = SERIES_GRID_LEN + ww_tape::series::SCALE_LEN_MAX;
                chunk_len(&HEAD_NO_GRID, &[samples, flags], ALIGNMENT as usize - 1).saturating_add(grid_max) <= MAX_BLOCK_LEN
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
pub(crate) fn def_summaries(def: &TrackDefOwned) -> bool {
    matches!(&def.kind, TrackKindOwned::Series(s) if s.summaries.is_some())
}

fn series_err(e: SeriesError) -> StoreError {
    StoreError::Codec(CodecError::Series(e))
}

/// Where a reopened series' chunks go: its stream file or its own pieces in memory, taken again, or the project file through the
/// mux.
pub(crate) enum Retaken {
    Own(Box<Chain>),
    Pieces(Box<(Chain, PiecesWriter)>),
    Out(Box<TrackOut>),
}

/// A series' own chain and its summaries.
struct Own {
    chain: Chain,
    summaries: Box<dyn AnySummaries>,
    of: OwnOf,
}

/// What the chain of a series of its own is.
enum OwnOf {
    /// A stream file
    File,
    /// Kept in memory only, beside the project file ([SeriesChain::Memory])
    Beside,
    /// Pieces that go alone, in memory or a folder ([SeriesChain::Pieces])
    Pieces(Box<PiecesWriter>),
}

impl OwnOf {
    fn pieces(&mut self) -> Option<&mut PiecesWriter> {
        if let Self::Pieces(p) = self { Some(p) } else { None }
    }
}

/// Where a series' chunks go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The shared chain, through the project's mux
    Shared,
    /// A stream file of its own
    Own,
    /// A memory chain of its own, beside the project file
    Memory,
    /// Pieces of its own, in memory or a folder
    Pieces,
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
    /// The grid is that of a reopen behind samples lost from memory, and no chunk and no summary names it yet
    is_grid_unnamed: bool,
    open: Box<dyn AnyOpen>,
    /// Its own chain; None in the shared chain
    own: Option<Own>,
    /// Where its chunks go in a project file, with their summary leaves: the project's mux keeps its summaries
    out: Option<TrackOut>,
    /// Reopened, and not yet told when its next sample is: samples are refused until [SeriesWriter::gap],
    /// [SeriesWriter::restart] or [SeriesWriter::continue_grid]
    needs_time: bool,
    /// Its sealed stretches, for the run's close to say where it ends
    noted: NotedSeries,
}

impl SeriesTrack {
    /// Series track `def` of a reopened run, to be parked as needing a time: `last` is the last stretch of its samples
    /// in the files, `place` where its chunks go now. Its summaries start at its next sample on its last grid. The
    /// codec is the one [RunWriter::add_series_track](crate::RunWriter::add_series_track) takes without one.
    pub(crate) fn reopened(
        shared: &Shared,
        def: &TrackDefOwned,
        last: Option<ww_tape::series::SeriesStretch>,
        place: Retaken,
    ) -> Result<Box<Self>, StoreError> {
        let TrackKindOwned::Series(series) = &def.kind else {
            return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
        };
        let shape = crate::series::series_shape(def).ok_or(series_err(ww_tape::SeriesError::Def("a series' items are numbers")))?;
        let own = matches!(place, Retaken::Own(_) | Retaken::Pieces(_));
        let codec = if own { Codec::RAW } else { default_codec(shape.element) };
        let (open, mut summaries) = series_buf(shape, series.summaries, (shared.options.summary_block_bytes, shared.marks()))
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
            is_grid_unnamed: grid_from == next_index,
            open,
            own: None,
            out: None,
            needs_time: true,
            // the stretches before its last are in the files alone
            noted: if next_index == 0 {
                NotedSeries::new(series.period)
            } else {
                NotedSeries::unknown()
            },
        };
        t.open.restart(next_index, grid);
        shared.live.add_series(eventfull_core::TrackId(t.id), t.open.frames());
        let (chain, of) = match place {
            Retaken::Own(chain) => (*chain, OwnOf::File),
            Retaken::Pieces(own) => (own.0, OwnOf::Pieces(Box::new(own.1))),
            Retaken::Out(out) => {
                t.out = Some(*out);
                return Ok(Box::new(t));
            }
        };
        summaries.begin(SeriesStart { track_number: chain.track(), ..t.start_at(next_index) })?;
        t.own = Some(Own { chain, summaries, of });
        Ok(Box::new(t))
    }

    /// The number its chunks and summaries name: its stream file may number it otherwise than the run.
    fn number_written(&self) -> ww_tape::TrackNum {
        let own = self.own.as_ref().map(|own| own.chain.track());
        own.unwrap_or(ww_tape::TrackNum::new(self.number))
    }

    /// Where the series' summaries start again at sample `index`, on the current grid.
    fn start_at(&self, index: u64) -> SeriesStart {
        SeriesStart {
            track_id: ww_tape::TrackId::new(self.id),
            track_number: self.number_written(),
            shape: self.shape,
            first_item: ww_tape::ItemNum::new(index),
            grid: self.grid,
            period: self.period,
            tile: ww_tape::TileCoords::NONE,
            tile_cells: 1,
        }
    }

    /// Before a new grid of the own chain, or a chunk whose samples lie from the first to the last of `ticks`: a cut when due
    /// (summaries ended in the old piece, started in the new), then what the run added since the chain last took it. Every cut
    /// of an own chain is made here.
    fn before_own_chunk(&mut self, shared: &Shared, ticks: Option<(i64, i64)>) -> Result<(), StoreError> {
        let next = self.start_at(self.next_index);
        let own = self.own.as_mut().expect("called for a series with its own chain");
        let items = (self.next_index, self.next_index + self.open.open_frames());
        let of_rules = match (own.of.pieces(), ticks) {
            (Some(p), Some(ticks)) => p.cut_due(&mut own.chain, ticks),
            _ => false,
        };
        if of_rules || own.chain.cut_due(Some(own.chain.track().get()), shared.describe_len.load(Ordering::Acquire)) {
            own.summaries.restart(&mut own.chain.out()?, None)?;
            match own.of.pieces() {
                Some(p) => p.cut(&mut own.chain, items)?,
                None => own.chain.cut()?,
            }
            shared.sync_stream(&mut own.chain)?;
            own.summaries.restart(&mut own.chain.out()?, Some(next))?;
        }
        shared.sync_stream(&mut own.chain)?;
        match (own.of.pieces(), ticks) {
            (Some(p), Some((first, _))) => p.before_chunk(&own.chain, items, first),
            _ => Ok(()),
        }
    }

    /// Refused when the last of `frames` more frames has no tick: past the last tick, no seal could write them.
    fn check_room(&self, frames: u64) -> Result<(), StoreError> {
        let Some(more) = frames.checked_sub(1) else { return Ok(()) };
        // an index past u64 has no tick either
        let last = self.next_index.saturating_add(self.open.open_frames()).saturating_add(more);
        let index = ww_tape::ItemNum::new(last);
        self.grid
            .tick(self.period, index)
            .map_or(Err(series_err(SeriesError::TickOverflow { index })), |_| Ok(()))
    }

    /// Append whole frames handed with `flags`; see [SeriesWriter::push_flagged].
    fn push_samples<T: Sample + Send + Sync + 'static>(&mut self, shared: &Shared, values: &[T], flags: u32) -> Result<(), StoreError> {
        let track = self.number;
        if self.needs_time {
            return Err(StoreError::Refused(Refused::NeedsTime { track }));
        }
        let bad = |why| StoreError::Refused(Refused::BadItem { track, why });
        let lanes = self.open.as_any_mut().downcast_mut::<SeriesOpen<T>>().ok_or(bad(ItemRule::WrongSampleType))?.lanes;
        if !values.len().is_multiple_of(lanes) {
            return Err(bad(ItemRule::NotWholeFrames));
        }
        self.check_room((values.len() / lanes) as u64)?;
        if self.own.as_mut().and_then(|o| o.of.pieces()).is_some_and(PiecesWriter::rules_changed) {
            // recorded before the rule: it does not cover them
            self.seal(shared)?;
            if let Some(p) = self.own.as_mut().and_then(|o| o.of.pieces()) {
                p.cover_after(None);
            }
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
            shared.live.series_changed(eventfull_core::TrackId(self.id));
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
        let mut marked = shared
            .marks()
            .span(|| span!(Level::Debug, "store.seal", track: u64 = self.id, items: u64 = frames, bytes: u64 = _));
        let (first_tick, last_tick) = self
            .grid
            .chunk_ticks(self.period, ww_tape::ItemNum::new(self.next_index), count)
            .map_err(series_err)?;
        let told = self.told();
        let mut gate = told.as_ref().map(|t| t.gate());
        self.pass(gate.as_deref_mut());
        let at = SealAt {
            track_id: self.id,
            track_number: self.number_written().get(),
            first_item: self.next_index,
            first_tick,
            last_tick,
            grid: self.grid,
            codec: self.codec,
        };
        let chunk = self.open.encode(&at)?;
        marked.set("bytes", self.open.column().len() + self.open.flag_column().len());
        if let Some(out) = self.out.as_mut() {
            chunk.send(out, self.open.as_ref())?;
        } else {
            self.before_own_chunk(shared, Some((first_tick, last_tick)))?;
            let own = self.own.as_mut().expect("a series sends to the project file or to its stream file");
            let mut out = own.chain.out()?;
            chunk.write(&mut out, self.open.as_ref())?;
            own.summaries.push(&mut out, self.open.as_ref())?;
            match &mut own.of {
                OwnOf::File => {}
                OwnOf::Beside => shared.memory_wrote(self.id, (first_tick, last_tick))?,
                OwnOf::Pieces(p) => {
                    let end = self.next_index + frames;
                    p.wrote(own.chain.seq(), Items { first: self.next_index, end, starts: (first_tick, last_tick) })?;
                }
            }
        }
        self.noted.sealed(self.next_index, count, self.grid);
        self.next_index += frames;
        // written first: a reader that took the frames open finds them in the chain, one that comes later too
        self.open.restart(self.next_index, self.grid);
        shared.live.series_changed(eventfull_core::TrackId(self.id));
        Ok(())
    }

    /// What the chain of a series in pieces of its own shares with who moves it.
    fn told(&self) -> Option<Arc<OwnTold>> {
        match &self.own.as_ref()?.of {
            OwnOf::Pieces(p) => Some(p.told()),
            OwnOf::File | OwnOf::Beside => None,
        }
    }

    /// Go on in the project's chain where `gate` says that it took over the chunks written so far, as the project moved to a
    /// file.
    fn pass(&mut self, gate: Option<&mut Gate>) {
        if let Some(out) = gate.and_then(Gate::take) {
            self.own = None;
            self.out = Some(*out);
        }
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
        if self.next_index == 0 || self.is_grid_unnamed && self.next_index == self.grid_from {
            // no sample yet: nothing names the grid, the new one takes its place
            let first = self.next_index;
            g.chunk_ticks(self.period, ww_tape::ItemNum::new(first), 1).map_err(series_err)?;
            if first > 0 && g.grid_tick < current.grid_tick {
                return Err(series_err(SeriesError::GridTooClose { first_item: ww_tape::ItemNum::new(first) }));
            }
            self.grid = g;
            self.open.restart(first, g);
            let start = self.start_at(first);
            // the project's mux takes the grid from each chunk's head
            if let Some(own) = self.own.as_mut() {
                own.summaries.begin(start)?;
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
        self.is_grid_unnamed = false;
        self.open.restart(first_item, g);
        let start = self.start_at(first_item);
        let told = self.told();
        let mut gate = told.as_ref().map(|t| t.gate());
        self.pass(gate.as_deref_mut());
        // the project's mux takes the grid from each chunk's head
        if self.own.is_some() {
            self.before_own_chunk(shared, None)?;
            let own = self.own.as_mut().expect("checked above");
            own.summaries.set_grid(&mut own.chain.out()?, g, start)?;
        }
        Ok(())
    }

    /// Where its sealed samples end, as an entry of the shared chain, for the run's close to put; None without a
    /// sample, in a memory chain and where its stretches were not noted ([NotedSeries]).
    pub fn noted_end(&self) -> Option<eventfull_core::TrackEndOwned> {
        if self.is_memory() {
            return None;
        }
        self.noted.end(eventfull_core::TrackId(self.id))
    }

    /// Whether the series is in a memory chain of its own beside the project file ([SeriesChain::Memory]).
    pub fn is_memory(&self) -> bool {
        self.own.as_ref().is_some_and(|o| matches!(o.of, OwnOf::Beside))
    }

    /// Close the stream file for `close`: summaries ended, what the run added since it last took it, the close. None
    /// for a series in the project's own chain or pieces, which end with it.
    pub fn finish_own(self: Box<Self>, describe: &DescribeState, close: CloseReason) -> Result<Option<Vec<ClosedPiece>>, StoreError> {
        let told = self.told();
        let gate = told.as_ref().map(|t| t.gate());
        let Some(mut own) = self.own else {
            return Ok(None);
        };
        if gate.as_ref().is_some_and(|g| matches!(**g, Gate::Moved(_))) {
            return Ok(None);
        }
        if own.chain.close_cut_due() {
            own.chain.cut()?;
        }
        own.summaries.restart(&mut own.chain.out()?, None)?;
        own.chain.sync(describe)?;
        own.chain.declare()?;
        if let OwnOf::Pieces(p) = &mut own.of {
            p.before_close(&mut own.chain)?;
        }
        let pieces = own.chain.close(close)?;
        if let OwnOf::Pieces(p) = &own.of {
            p.closed()?;
            return Ok(p.is_in_files().then_some(pieces));
        }
        Ok(Some(pieces))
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
        if crate::series::series_shape(def).is_none() {
            return Err(series_err(ww_tape::SeriesError::Def("a series' items are numbers")));
        }
        if series.media.is_some() {
            return Err(series_err(ww_tape::SeriesError::Def("samples in a media file are not written to a run")));
        }
        if !series.axes.is_empty() {
            return Err(series_err(ww_tape::SeriesError::Def("a grid with fixed axes is added as a grid track")));
        }
        // checks the element, channels and summaries as a decoded definition is checked
        let bytes = series.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        ww_tape::GridDef::from_ww_bytes(&bytes).map_err(|_e| series_err(ww_tape::SeriesError::Def("an invalid series definition")))?;
        let place = Self::place(shared, chain)?;
        let made = Self::make(shared, def, series, (first_tick, codec), place);
        if made.is_err() && place == Place::Own {
            shared.core().own_chains -= 1;
        }
        let (t, summaries) = made?;
        Self::start(shared, def, t, summaries, place)
    }

    /// The track of series `def` before it is added to the chain `place` names, and its summaries begun.
    fn make(
        shared: &Shared,
        def: &TrackDefOwned,
        series: &ww_tape::GridDefOwned,
        (first_tick, codec): (Tick, Option<Codec>),
        place: Place,
    ) -> Result<(SeriesTrack, Box<dyn AnySummaries>), StoreError> {
        let shape = crate::series::series_shape(def).ok_or(series_err(ww_tape::SeriesError::Def("a series' items are numbers")))?;
        // samples in their device format in a chain of their own, read in place; compact in the shared chain
        let codec = codec.unwrap_or(if place == Place::Shared {
            default_codec(shape.element)
        } else {
            Codec::RAW
        });
        ww_tape::samples::max_encoded_len(codec, shape, 1).map_err(|e| StoreError::Codec(CodecError::Samples(e)))?;
        let (open, mut summaries) = series_buf(shape, series.summaries, (shared.options.summary_block_bytes, shared.marks()))
            .ok_or(series_err(ww_tape::SeriesError::Def("an element this writer doesn't know")))?;
        let grid = SeriesGrid::start(0, first_tick.0, series.scale);
        grid.chunk_ticks(series.period, ww_tape::ItemNum::ZERO, 1).map_err(series_err)?;
        let frame_bits = u64::from(shape.element.container_bits()) * shape.lanes().map_or(1, u64::from);
        // a memory chain's chunk is small: the bound counts it once sealed and drops in steps of it
        let chunk_bytes = shared.options.chunk_bytes as u64;
        let chunk_bytes = if place == Place::Memory || (place == Place::Pieces && shared.is_in_memory()) {
            chunk_bytes.min(crate::project::MEMORY_CHUNK_BYTES_MAX)
        } else {
            chunk_bytes
        };
        let wanted = (chunk_bytes.saturating_mul(8) / frame_bits.max(1)).clamp(1, u64::from(u32::MAX));
        let chunk_frames =
            series_chunk_frames(codec, shape, wanted).ok_or(series_err(ww_tape::SeriesError::Def("a sample too large for a block")))?;
        let id = shared.check_track(def)?;
        let mut t = SeriesTrack {
            id,
            number: def.number.get(),
            codec,
            shape,
            period: series.period,
            chunk_frames,
            next_index: 0,
            grid,
            grid_from: 0,
            is_grid_unnamed: true,
            open,
            own: None,
            out: None,
            needs_time: false,
            noted: NotedSeries::new(series.period),
        };
        t.open.restart(0, grid);
        summaries.begin(t.start_at(0))?;
        Ok((t, summaries))
    }

    /// Add track `t` of `def` to the run, in the chain `place` names, and make its handle.
    fn start(
        shared: &Arc<Shared>,
        def: &TrackDefOwned,
        mut t: SeriesTrack,
        summaries: Box<dyn AnySummaries>,
        place: Place,
    ) -> Result<Self, StoreError> {
        let (id, number, shape) = (t.id, t.number, t.shape);
        let note = shape.element.scalar().is_float().then_some(StoreNote::FloatSeries { track: TrackId(id) });
        let own_chain = if place == Place::Pieces {
            let sends = Sends::Series { summaries: def_summaries(def) };
            let (chain, pieces, _) = shared.add_pieces_track(def, note, sends)?;
            Some((chain, OwnOf::Pieces(Box::new(pieces))))
        } else if place == Place::Own {
            // its definition put at once: a reader knows the series before its first chunk, its open frames with it
            Some((shared.add_stream_track(def, note)?.0, OwnOf::File))
        } else if place == Place::Memory {
            Some((shared.add_memory_track(def, note)?, OwnOf::Beside))
        } else {
            let mut core = shared.core();
            shared.add_track(&mut core, def, Scope::Shared, note)?;
            let sends = Sends::Series { summaries: def_summaries(def) };
            match core.add_to_project(def, id, sends) {
                Ok(out) => t.out = Some(out),
                Err(e) => {
                    // added: the run keeps the track as dead
                    drop(core);
                    shared.park(number, Parked::Dead);
                    return Err(e);
                }
            }
            None
        };
        if let Some((chain, of)) = own_chain {
            t.own = Some(Own { chain, summaries, of });
        }
        shared.live.add_series(TrackId(id), t.open.frames());
        Ok(Self::new(Arc::clone(shared), Box::new(t)))
    }

    /// Where the series' chunks go, a stream file counted when they go to one ([Shared::reserve_stream]):
    /// [SeriesChain::Own] is refused past [RunOptions::own_chains_max](crate::RunOptions::own_chains_max). A memory
    /// project keeps every series in its pieces, whatever `chain` asks.
    fn place(shared: &Shared, chain: SeriesChain) -> Result<Place, StoreError> {
        let own = |reserved: bool| if reserved { Place::Own } else { Place::Shared };
        match chain {
            SeriesChain::Memory => {
                let in_memory = shared.core().project.project().memory_bound().is_some();
                Ok(if in_memory { Place::Shared } else { Place::Memory })
            }
            SeriesChain::Own => shared.reserve_stream().map(own),
            SeriesChain::Pieces => shared.takes_pieces().map(|takes| if takes { Place::Pieces } else { Place::Shared }),
            SeriesChain::Shared => Ok(Place::Shared),
        }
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
    pub fn push_samples<T: Sample + Send + Sync + 'static>(&mut self, values: &[T]) -> Result<(), StoreError> {
        self.push_flagged(values, 0)
    }

    /// Append samples as [Self::push_samples] does, each flagged `flags` (a driver's overrun, a lost lock, a missing
    /// value): kept with the samples in their chunk ([ChainReader::visit_flags](crate::ChainReader::visit_flags)), as
    /// durable as they are, and ORed into the summaries' flags statistic. Flags 0 cost nothing. Flags that change more
    /// than 4096 times in one chunk end it early.
    ///
    /// Refused as [Refused::Closed] once the run is closed or its writer was dropped. Samples refused while the writer
    /// is dropped on another thread may still be in the run: don't write them again elsewhere as if they were lost.
    ///
    /// Samples of which one would lie past the last tick are refused whole ([SeriesError::TickOverflow]).
    pub fn push_flagged<T: Sample + Send + Sync + 'static>(&mut self, values: &[T], flags: u32) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let shared = Arc::clone(&self.shared);
        self.t().push_samples(&shared, values, flags)?;
        shared.check_left()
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

#[cfg(test)]
mod tests {
    use eventfull_core::{ProducerOwned, RunRecordOwned};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
    use ww_tape::{Element, ElementDesc, GridDefOwned};

    use super::*;
    use crate::{CloseAs, MemoryBound, ProjectOptions, RunOptions, Store, StoreOptions, StoreWriter};

    fn record() -> RunRecordOwned {
        RunRecordOwned {
            producer: ProducerOwned {
                id: "test".into(),
                version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 10, 1)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        }
    }

    /// Series `number`, a sample per tick, its first at `first`.
    fn series(w: &mut StoreWriter, number: u32, first: i64) -> SeriesWriter {
        let def = TrackDefOwned {
            number: ww_tape::TrackNum::new(number),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Index(number)]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: Vec::new(),
            items: ww_tape::ItemsOwned::Numbers { element: ElementDesc::of(Element::I32), unit: None },
            label: number.to_string(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKindOwned::Series(GridDefOwned {
                channels: UNib32(1),
                period: Ratio64::ONE,
                scale: Magnitude::ONE,
                summaries: None,
                media: None,
                axes: Vec::new(),
            }),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        };
        w.add_series_track(&def, Tick(first), None, SeriesChain::Shared).expect("a series")
    }

    /// A track whose chunk no seal can make, as a disk fault leaves it, between two that close (FEED-7).
    #[test]
    fn a_track_that_fails_to_seal_keeps_no_other_from_closing() {
        let root = tempfile::tempdir().expect("scratch");
        for in_file in [true, false] {
            let options = StoreOptions::new(ProjectOptions::deterministic());
            let store = if in_file {
                Store::open(&root.path().join("p.wwt"), options)
            } else {
                Store::memory(options, MemoryBound::default())
            };
            let store = store.expect("a store");
            let mut w = store.begin_run(&record(), RunOptions::deterministic()).expect("begin");
            let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "host".into());
            w.add_clock(&clock.expect("a clock")).expect("added");
            let mut tracks: Vec<SeriesWriter> = (1..=3).map(|n| series(&mut w, n, 0)).collect();
            for t in &mut tracks {
                t.push_samples(&[7i32, 8]).expect("taken");
            }
            // past the check of the push: the second sample has no tick any more
            let bad = tracks.get_mut(1).expect("three tracks").t();
            bad.grid = SeriesGrid::start(0, i64::MAX, Magnitude::ONE);
            let ids: Vec<TrackId> = tracks.iter().map(SeriesWriter::id).collect();
            drop(tracks);
            let run = w.id();
            let failed = w.close(CloseAs::Closed);
            let overflow = matches!(failed, Err(StoreError::Codec(CodecError::Series(SeriesError::TickOverflow { .. }))));
            assert!(overflow, "the failure is told: {failed:?}");
            assert!(
                store.project().state().runs.get(&run).is_some_and(|r| r.is_closed()),
                "the run is closed all the same"
            );
            let again = w.close(CloseAs::Closed);
            assert!(matches!(again, Err(StoreError::Refused(Refused::Closed))), "once: {again:?}");
            drop(w);
            let r = store.read_run(run).expect("reads");
            let samples = |id: TrackId| r.chain_of(id).chunks(id).expect("chunks").iter().map(|c| c.count).sum::<u64>();
            assert_eq!(ids.into_iter().map(samples).collect::<Vec<_>>(), [2, 0, 2], "the others hold their samples");
            store.close().expect("closes");
        }
    }
}
