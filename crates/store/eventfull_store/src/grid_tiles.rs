//! A grid track of one time step written a tile at a time, [GridTiles]: a grid too large to be held whole, whose cells
//! come tile by tile (DATA-1).
//!
//! A [GridWriter](crate::GridWriter) takes whole time steps, every cell at once. Here each tile goes through a handle of
//! the project's mux over that tile alone, so memory holds one tile. The file is the same: a chunk per tile, read by
//! [ChainReader::grid_cells](crate::ChainReader::grid_cells).

use std::collections::BTreeSet;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::{StoreNote, TrackId};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{Codec, SeriesError, TileCoords, TileLayout, TrackDefOwned, TrackNum};
use ww_tape_mux::GridOptions;

use crate::describe::Scope;
use crate::error::{CodecError, StoreError};
use crate::grid_writer::{GridValue, checked};
use crate::read::GridShape;
use crate::write::{Core, Parked, Shared};

/// Numbers of an overview's cell: the least, the greatest and the mean.
const OVERVIEW_COLUMNS: u64 = 3;

fn refused(why: &'static str) -> StoreError {
    StoreError::Codec(CodecError::Series(SeriesError::Def(why)))
}

impl Core {
    /// Define grid track `def`, identity `id`, in the project file with the run's describe items; its number there.
    fn define_grid_in_project(&mut self, def: &TrackDefOwned, id: u64) -> Result<TrackNum, StoreError> {
        let items = self.describe.whole_items(Scope::Shared)?;
        let number = self.project.define_grid(def, id)?;
        self.project.put_items(&items)?;
        Ok(number)
    }
}

/// The handle of a grid track of one time step, written a tile at a time, of values `S`.
///
/// Every tile is written once, in any order, then [Self::finish]. Until then the run holds the track as unfinished: a
/// close as [CloseAs::Closed](crate::CloseAs::Closed) is refused, one as aborted is not.
pub struct GridTiles<S: GridValue> {
    shared: Arc<Shared>,
    number: u32,
    /// The track's number in the project file
    placed: TrackNum,
    layout: TileLayout,
    /// Values of one cell
    lanes: u64,
    options: GridOptions,
    /// The tiles written, by their numbers
    written: BTreeSet<u128>,
    /// A tile failed on its way: what the file holds of it is not known
    failed: bool,
    values: PhantomData<fn(S)>,
}

impl<S: GridValue> GridTiles<S> {
    /// Add grid track `def` to the run of `shared`, see [RunWriter::add_grid_tiles](crate::RunWriter::add_grid_tiles).
    pub(crate) fn add(shared: &Arc<Shared>, def: &TrackDefOwned, tick: Tick, codec: Option<Codec>) -> Result<Self, StoreError> {
        shared.check_open()?;
        let (grid, _, codec) = checked::<S>(def, tick, codec)?;
        let shape = GridShape::of(def).ok_or_else(|| refused("a grid's axes have no tiles"))?;
        let lanes = shape.shape.lanes().map(u64::from).ok_or_else(|| refused("a grid's cells have values"))?;
        let tile = grid.axes.iter().try_fold(lanes, |n, a| n.checked_mul(u64::from(a.tile_extent.0)));
        // an overview of the largest tile, the first, holds three numbers for each of its cells
        let overview = shape.layout.overview(1).filter(|_| shape.layout.overview_levels() > 0);
        let overview = overview.and_then(|l| l.tile_cells(&TileCoords::new(&vec![0; grid.axes.len()])?));
        let overview = overview.unwrap_or(0).saturating_mul(OVERVIEW_COLUMNS).saturating_mul(lanes);
        let tile = tile
            .and_then(|n| n.max(overview).checked_mul(size_of::<S>() as u64))
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| refused("a tile is larger than a chunk"))?;
        let options = GridOptions {
            chunk_steps: 1,
            chunk_bytes: Bytes::new(tile),
            latency: None,
            codec,
            summaries: grid.summaries.is_some(),
            first_tick: tick.0,
            ..GridOptions::default()
        };
        let id = shared.check_track(def)?;
        let note = shape.shape.element.scalar().is_float().then_some(StoreNote::FloatSeries { track: TrackId(id) });
        let mut core = shared.core();
        let id = shared.add_track(&mut core, def, Scope::Shared, note)?;
        let placed = match core.define_grid_in_project(def, id) {
            Ok(placed) => placed,
            Err(e) => {
                // added: the run keeps the track as dead
                drop(core);
                shared.park(def.number.get(), Parked::Dead);
                return Err(e);
            }
        };
        drop(core);
        Ok(Self {
            shared: Arc::clone(shared),
            number: def.number.get(),
            placed,
            layout: shape.layout,
            lanes,
            options,
            written: BTreeSet::new(),
            failed: false,
            values: PhantomData,
        })
    }

    /// The tile whose cells are exactly `cells`.
    fn tile_of(&self, cells: &[Range<u32>]) -> Option<TileCoords> {
        let extents = self.layout.extents();
        if cells.len() != extents.len() {
            return None;
        }
        let coords = cells.iter().zip(extents).enumerate().map(|(axis, (cells, (_, tile)))| {
            let coord = cells.start.checked_div(*tile)?;
            (self.layout.cell_range(axis, coord)? == *cells).then_some(coord)
        });
        TileCoords::new(&coords.collect::<Option<Vec<u32>>>()?)
    }

    /// Write the tile of the cells `cells`, one range per fixed axis: its values row-major, the last axis fastest, each
    /// cell's channels interleaved. It is in the project file once this returns.
    ///
    /// Refused: cells that are not exactly one tile of the grid, a tile written before, another number of values than the
    /// tile has, and every call after one that failed on its way to the file.
    pub fn write(&mut self, cells: &[Range<u32>], values: &[S]) -> Result<(), StoreError> {
        self.shared.check_data()?;
        self.check_whole()?;
        let coords = self.tile_of(cells).ok_or_else(|| refused("the cells are not one tile of the grid"))?;
        let has = self.layout.tile_cells(&coords).and_then(|n| n.checked_mul(self.lanes));
        if has != Some(values.len() as u64) {
            return Err(refused("the values are not those of the tile's cells"));
        }
        let tile = self.layout.pack(&coords).ok_or_else(|| refused("the cells are not one tile of the grid"))?;
        if !self.written.insert(tile) {
            return Err(refused("the tile was written before"));
        }
        let sent = self.send(cells, values);
        self.failed = sent.is_err();
        sent?;
        self.shared.check_left()
    }

    fn send(&self, cells: &[Range<u32>], values: &[S]) -> Result<(), StoreError> {
        let mut handle = self.shared.core().project.grid_box::<S>(self.placed, cells, self.options)?;
        handle.push(values).map_err(StoreError::Mux)?;
        handle.finish().map_err(StoreError::Mux)
    }

    fn check_whole(&self) -> Result<(), StoreError> {
        if self.failed {
            return Err(refused("a tile of the grid was not written"));
        }
        Ok(())
    }

    /// The tiles not written yet.
    pub fn missing(&self) -> u64 {
        let all = self.layout.tiles().iter().fold(1u64, |n, tiles| n.saturating_mul(u64::from(*tiles)));
        all.saturating_sub(self.written.len() as u64)
    }

    /// Say the grid is whole. Refused while a tile is missing: the run then closes as aborted only.
    pub fn finish(self) -> Result<(), StoreError> {
        self.shared.check_open()?;
        self.check_whole()?;
        if self.missing() > 0 {
            return Err(refused("a tile of the grid was not written"));
        }
        // nothing left to seal, and held by no handle
        self.shared.park(self.number, Parked::Dead);
        Ok(())
    }
}
