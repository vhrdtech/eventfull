//! A grid track being written through its handle, [GridWriter]: a series track with fixed axes beside time (ww_tape's
//! grids), in the project file with the events tracks.
//!
//! The project's mux cuts each time step into its tiles' chunks, encodes them on the producer's thread and builds the
//! tiles' summaries and space overviews ([ww_tape_mux::GridHandle]). A grid has no stream file of its own. A chunk is
//! cut when it is full, never by the clock: the time steps not in one yet are kept beside the mux as a series' open
//! frames are ([crate::open_series]), and readers in the process see them as soon as they are pushed.

use std::any::Any;
use std::sync::{Arc, Mutex};

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::Tick;
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::{Codec, GridDefOwned, Sample, SeriesError, SeriesGrid, TrackDefOwned, TrackKindOwned};
use ww_tape_mux::{GridHandle, GridOptions};

use crate::describe::Scope;
use crate::error::{CodecError, Refused, StoreError};
use crate::open_series::{AnyFrames, Frames};
use crate::series::default_codec;
use crate::sink::RunTapes;
use crate::sync::Guarded;
use crate::write::{Parked, Shared};

/// A scalar a grid's cells hold: the scalar of its track's element.
pub trait GridValue: ww_tape_summary::Scalar + Sample + Send + Sync + 'static {}

impl<S: ww_tape_summary::Scalar + Sample + Send + Sync + 'static> GridValue for S {}

/// Time steps a tile's chunk holds at least, however many tiles share a run's chunk bytes.
const TILE_CHUNK_STEPS_MIN: usize = 64;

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
    number: u32,
    id: TrackId,
    handle: GridHandle<RunTapes, S>,
    /// The scale of the track's definition: a new grid keeps it
    scale: ww_tape::Magnitude,
    /// The time steps no placed chunk is known to hold, shared with readers
    open: Arc<Mutex<Frames<S>>>,
}

impl<S: GridValue> GridTrack<S> {
    fn open(&self) -> std::sync::MutexGuard<'_, Frames<S>> {
        self.open.held("no panic holds a grid's open time steps")
    }

    /// Append time steps `values`, flagged `flags`, for the readers too.
    fn push(&mut self, values: &[S], flags: u32) -> Result<(), StoreError> {
        let cut = self.handle.push_flagged(values, flags).map_err(StoreError::Mux)?.is_some();
        self.open().extend(values);
        if cut {
            // the chunks completed hold every step pushed before; placed first, so a reader that took the steps open
            // finds them in the chain, one that comes later too. Which of `values` they hold the reader sees by the
            // chain ([OpenSeries::after](crate::OpenSeries))
            self.handle.flush().map_err(StoreError::Mux)?;
            self.open().keep_last(values.len() / self.handle.step_len().max(1));
        }
        Ok(())
    }
}

impl<S: GridValue> AnyGrid for GridTrack<S> {
    fn complete(&mut self) -> Result<(), StoreError> {
        self.handle.complete().map_err(StoreError::Mux)?;
        self.handle.flush().map_err(StoreError::Mux)?;
        let next = self.handle.next_item().get();
        let mut open = self.open();
        let grid = open.grid();
        open.restart(next, grid);
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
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
        let options = GridOptions {
            chunk_bytes: Bytes::new(
                u32::try_from(tile_chunk_bytes(shared.options.chunk_bytes, series, size_of::<S>())).unwrap_or(u32::MAX),
            ),
            codec,
            summaries: series.summaries.is_some(),
            first_tick: first_tick.0,
            // readers see the open steps: a chunk is cut when full, not after a while
            latency: None,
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
        let mut open = Frames::new(shape, handle.step_len());
        open.restart(0, SeriesGrid::start(0, first_tick.0, series.scale));
        let open = Arc::new(Mutex::new(open));
        shared.live.add_series(TrackId(id), Arc::clone(&open) as Arc<dyn AnyFrames>);
        let t = GridTrack {
            number: def.number.get(),
            id: TrackId(id),
            handle,
            scale: series.scale,
            open,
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

    /// [Self::push], each time step flagged `flags`: kept in the chunks' flag runs and ORed into the summaries.
    pub fn push_flagged(&mut self, values: &[S], flags: u32) -> Result<(), StoreError> {
        self.shared.check_data()?;
        let t = self.track()?;
        t.push(values, flags)?;
        let id = t.id;
        self.shared.live.series_changed(id);
        Ok(())
    }

    /// Put the time steps from the next one on a new grid that starts at `tick`: a gap. Refused unless `tick` is more
    /// than a period after the last time step's.
    pub fn gap(&mut self, tick: Tick) -> Result<(), StoreError> {
        let t = self.track()?;
        let g = SeriesGrid::start(t.handle.next_item().get(), tick.0, t.scale);
        t.handle.regrid(g).map_err(StoreError::Mux)?;
        // the steps before the gap are placed before the readers' copy of them goes
        t.handle.flush().map_err(StoreError::Mux)?;
        t.open().restart(g.grid_index, g);
        Ok(())
    }

    /// Complete the open chunks and return once they are placed: a reader of the project file finds them. A reader in
    /// this process sees the time steps without it: a seal after every few steps only cuts the grid into small chunks.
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
