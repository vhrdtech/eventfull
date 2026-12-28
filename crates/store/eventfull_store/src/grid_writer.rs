//! A grid track being written through its handle, [GridWriter]: a series track with fixed axes beside time (ww_tape's
//! grids), in the project file with the events tracks.
//!
//! The project's mux cuts each time step into its tiles' chunks, encodes them on the producer's thread and builds the
//! tiles' summaries and space overviews ([ww_tape_mux::GridHandle]). A grid has no stream file of its own. Its time
//! steps since the last seal are shared with the readers of this process as a series' open frames are ([Frames]), a
//! time step one frame: a reader sees a step as soon as it is pushed.

use logweaver_marks::span;
use std::any::Any;
use std::sync::Arc;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::Tick;
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::flag_runs::FLAG_RUNS_MAX;
use ww_tape::{Codec, GridDefOwned, Sample, SampleShape, SeriesError, SeriesGrid, TrackDefOwned, TrackKindOwned};
use ww_tape_mux::{GridHandle, GridOptions};

use crate::describe::Scope;
use crate::error::{CodecError, Refused, StoreError};
use crate::open_series::Frames;
use crate::series::default_codec;
use crate::sink::RunTapes;
use crate::sync::Mutex;
use crate::write::{Parked, Shared};

/// A scalar a grid's cells hold: the scalar of its track's element.
pub trait GridValue: ww_tape_summary::Scalar + Sample + Send + Sync + 'static {}

impl<S: ww_tape_summary::Scalar + Sample + Send + Sync + 'static> GridValue for S {}

/// Time steps a tile's chunk holds at least, however many tiles share a run's chunk bytes.
const TILE_CHUNK_STEPS_MIN: usize = 64;

/// Bytes of time steps a writer keeps open for readers before it seals them by itself; one step at least.
const OPEN_BYTES_MAX: usize = 4 << 20;

/// The bytes after which one tile's chunk of `grid`, of `value`-byte values, is sealed: the run's `chunk_bytes`
/// shared by the tiles of a time step, so the chunks of a time step span about as much time as a series chunk of
/// that size, and a short read decodes no more; at least [TILE_CHUNK_STEPS_MIN] steps, at most `chunk_bytes`.
fn tile_chunk_bytes(chunk_bytes: usize, grid: &GridDefOwned, value: usize) -> usize {
    let (tiles, cells) = grid.axes.iter().fold((1usize, 1usize), |(tiles, cells), a| {
        let (extent, tile) = (a.extent.0.max(1) as usize, a.tile_extent.0.max(1) as usize);
        (tiles.saturating_mul(extent.div_ceil(tile)), cells.saturating_mul(tile))
    });
    // a tile's step at its largest: its cells' channels, in an overview's three columns
    let step = cells.saturating_mul(grid.channels.0 as usize).saturating_mul(value).saturating_mul(3);
    (chunk_bytes / tiles).max(step.saturating_mul(TILE_CHUNK_STEPS_MIN)).min(chunk_bytes)
}

fn series_err(e: SeriesError) -> StoreError {
    StoreError::Codec(CodecError::Series(e))
}

/// A grid track's writer while no handle holds it, whatever its scalar.
pub(crate) trait AnyGrid: Send {
    /// Complete the open chunks and wait until they are placed.
    fn complete(&mut self) -> Result<(), StoreError>;
    fn as_any(&self) -> &dyn Any;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

/// One grid track's writer: the mux's handle of its whole grid, and what it is.
pub(crate) struct GridTrack<S: GridValue> {
    id: TrackId,
    number: u32,
    handle: GridHandle<RunTapes, S>,
    /// The time steps pushed since the last seal, shared with readers
    open: Arc<Mutex<Frames<S>>>,
    /// The grid the next time step lies on
    grid: SeriesGrid,
    /// The scale of the track's definition: a new grid keeps it
    scale: ww_tape::Magnitude,
}

/// Why the lock of a grid's open time steps is never poisoned.
const NO_PANIC: &str = "no panic holds a grid's open time steps";

impl<S: GridValue> AnyGrid for GridTrack<S> {
    fn complete(&mut self) -> Result<(), StoreError> {
        // the mux encodes a grid's tiles: their bytes are not known here
        let _marked = self.open.marks().span(|| {
            let steps = self.open.held(NO_PANIC).len() / self.handle.step_len().max(1);
            span!(Level::Debug, "store.seal", track: u64 = self.id.0, items: u64 = steps)
        });
        self.handle.complete().map_err(StoreError::Mux)?;
        self.handle.flush().map_err(StoreError::Mux)?;
        // placed first: a reader that took the steps open finds them in the chain, one that comes later too
        let next = self.handle.next_item().get();
        self.open.held(NO_PANIC).restart(next, self.grid);
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// What `def` defines, its cells and the codec of its values, where it is a grid track of values `S` from `first_tick` on.
pub(crate) fn checked<S: GridValue>(
    def: &TrackDefOwned,
    first_tick: Tick,
    codec: Option<Codec>,
) -> Result<(&GridDefOwned, SampleShape, Codec), StoreError> {
    let TrackKindOwned::Series(series) = &def.kind else {
        return Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() }));
    };
    if series.axes.is_empty() {
        return Err(series_err(SeriesError::Def("a grid has fixed axes; a series is added as one")));
    }
    if def.repeat.state().is_some() {
        return Err(series_err(SeriesError::Def("a grid track is a stream track")));
    }
    if series.media.is_some() {
        return Err(series_err(SeriesError::Def("samples in a media file are not written to a run")));
    }
    let Some(shape) = crate::series::series_shape(def) else {
        return Err(series_err(SeriesError::Def("a grid's items are numbers")));
    };
    if shape.element.scalar() != <S as Sample>::SCALAR {
        let why = crate::error::ItemRule::WrongSampleType;
        return Err(StoreError::Refused(Refused::BadItem { track: def.number.get(), why }));
    }
    // checks the element, channels, axes and summaries as a decoded definition is checked
    let bytes = series.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    ww_tape::GridDef::from_ww_bytes(&bytes).map_err(|_e| series_err(SeriesError::Def("an invalid grid definition")))?;
    SeriesGrid::start(0, first_tick.0, series.scale)
        .chunk_ticks(series.period, ww_tape::ItemNum::ZERO, 1)
        .map_err(series_err)?;
    let codec = codec.unwrap_or_else(|| default_codec(shape.element));
    ww_tape::samples::max_encoded_len(codec, shape, 1).map_err(|e| StoreError::Codec(CodecError::Samples(e)))?;
    Ok((series, shape, codec))
}

/// The handle of one grid track of a run: whole time steps of every cell of the grid, of values `S`.
///
/// A time step holds [Self::step_len] values: the cells row-major, the last fixed axis fastest, each cell's channels
/// interleaved. Dropped, it goes back to its run ([RunWriter::grid](crate::RunWriter::grid) takes it again); the run's
/// [seal_all](crate::RunWriter::seal_all) and close complete its open chunks.
pub struct GridWriter<S: GridValue> {
    shared: Arc<Shared>,
    /// Some until dropped
    t: Option<Box<GridTrack<S>>>,
}

impl<S: GridValue> GridWriter<S> {
    /// Add grid track `def` to the run of `shared` and make its handle; see
    /// [RunWriter::add_grid_track](crate::RunWriter::add_grid_track).
    pub(crate) fn add(shared: &Arc<Shared>, def: &TrackDefOwned, first_tick: Tick, codec: Option<Codec>) -> Result<Self, StoreError> {
        shared.check_open()?;
        let (series, shape, codec) = checked::<S>(def, first_tick, codec)?;
        let options = GridOptions {
            chunk_bytes: Bytes::new(
                u32::try_from(tile_chunk_bytes(shared.options.chunk_bytes, series, size_of::<S>())).unwrap_or(u32::MAX),
            ),
            codec,
            summaries: series.summaries.is_some(),
            first_tick: first_tick.0,
            ..GridOptions::default()
        };
        let id = shared.check_track(def)?;
        let note = shape.element.scalar().is_float().then_some(StoreNote::FloatSeries { track: TrackId(id) });
        let mut core = shared.core();
        let id = shared.add_track(&mut core, def, Scope::Shared, note)?;
        let handle = match core.add_grid_to_project::<S>(def, id, options) {
            Ok(h) => h,
            Err(e) => {
                // added: the run keeps the track as dead
                drop(core);
                shared.park(def.number.get(), Parked::Dead);
                return Err(e);
            }
        };
        drop(core);
        let mut frames = Frames::new(shape, handle.step_len());
        let grid = SeriesGrid::start(handle.next_item().get(), first_tick.0, series.scale);
        frames.restart(handle.next_item().get(), grid);
        let open = Arc::new(Mutex::new(shared.marks().lock("grid.open"), frames));
        let id = TrackId(id);
        shared.live.add_series(id, Arc::clone(&open) as _);
        let t = GridTrack {
            id,
            number: def.number.get(),
            handle,
            open,
            grid,
            scale: series.scale,
        };
        Ok(Self { shared: Arc::clone(shared), t: Some(Box::new(t)) })
    }

    /// The handle of the parked grid track `t`; `t` back when its values are not `S`.
    pub(crate) fn retake(shared: Arc<Shared>, t: Box<dyn AnyGrid>) -> Result<Self, Box<dyn AnyGrid>> {
        if !t.as_any().is::<GridTrack<S>>() {
            return Err(t);
        }
        let t = t.into_any().downcast::<GridTrack<S>>().expect("its type was checked above");
        Ok(Self { shared, t: Some(t) })
    }

    fn held(&self) -> &GridTrack<S> {
        self.t.as_ref().expect("Some until dropped")
    }

    fn track(&mut self) -> Result<&mut GridTrack<S>, StoreError> {
        self.shared.check_open()?;
        Ok(self.t.as_mut().expect("Some until dropped"))
    }

    /// The track's number in the run.
    pub fn number(&self) -> u32 {
        self.held().number
    }

    /// Values of one time step: the grid's cells times its channels' lanes.
    pub fn step_len(&self) -> usize {
        self.held().handle.step_len()
    }

    /// The number the next time step gets.
    pub fn next_step(&self) -> u64 {
        self.held().handle.next_item().get()
    }

    /// Append whole time steps ([Self::step_len] values each) on the current grid. Refused when `values` is not whole
    /// time steps, and once the run is closed.
    pub fn push(&mut self, values: &[S]) -> Result<(), StoreError> {
        self.push_flagged(values, 0)
    }

    /// [Self::push], each time step flagged `flags`: kept in the chunks' flag runs
    /// ([ChainReader::visit_flags](crate::ChainReader::visit_flags)) and ORed into the summaries. Flags that change more
    /// than 4096 times in one chunk end it early.
    ///
    /// Refused as [Refused::Closed] once the run is closed or its writer was dropped. Time steps refused while the
    /// writer is dropped on another thread may still be in the run: don't write them again elsewhere as if they were
    /// lost.
    pub fn push_flagged(&mut self, values: &[S], flags: u32) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let t = self.track()?;
        let step = t.handle.step_len().max(1);
        let steps_max = (OPEN_BYTES_MAX / size_of::<S>() / step).max(1);
        let mut rest = values;
        while !rest.is_empty() {
            let open = t.open.held(NO_PANIC).len() / step;
            let (now, later) = rest.split_at(((steps_max - open) * step).min(rest.len()));
            t.handle.push_flagged(now, flags).map_err(StoreError::Mux)?;
            let runs = {
                let mut open = t.open.held(NO_PANIC);
                open.extend_flagged(now, flags);
                open.flag_ends().len()
            };
            rest = later;
            // the open steps hold a bounded number of runs, as the chunks do
            if open + now.len() / step >= steps_max || runs >= FLAG_RUNS_MAX {
                t.complete()?;
            }
        }
        let id = t.id;
        self.shared.live.series_changed(id);
        self.shared.check_left()
    }

    /// Put the time steps from the next one on a new grid that starts at `tick`: a gap. Refused unless `tick` is more
    /// than a period after the last time step's.
    pub fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        let t = self.track()?;
        let g = SeriesGrid::start(t.handle.next_item().get(), tick.0, t.scale);
        t.complete()?;
        t.handle.regrid(g).map_err(StoreError::Mux)?;
        t.grid = g;
        t.open.held(NO_PANIC).restart(g.grid_index, g);
        Ok(())
    }

    /// Complete the open chunks and return once they are placed: a reader of the project file finds them. Readers of
    /// this process see the time steps without it.
    pub fn seal(&mut self) -> Result<(), StoreError> {
        let t = self.track()?;
        t.complete()?;
        let id = t.id;
        self.shared.live.series_changed(id);
        Ok(())
    }
}

impl<S: GridValue> Drop for GridWriter<S> {
    fn drop(&mut self) {
        if let Some(t) = self.t.take() {
            let number = t.number;
            self.shared.park(number, Parked::Grid(t));
        }
    }
}
