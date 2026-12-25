//! The cells of a grid, counted.

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_follow::InputError;
use eventfull_store::{ChainReader, GridBlocks, GridCells, GridIndex, GridShape, GridValue, GridValues, PieceSources, zero_of};
use exact_units::Magnitude;
use ww_tape::TrackDefOwned;
use ww_tape::samples::Scalar;

use crate::counter::{Error, Lanes, Tally, factor, lanes_of, ticks_of};
use crate::detail::{self, Along};

/// Values of one tile a piece reads at most, but for the last chunk: a tile's chunk is read whole.
const VALUES_MAX: u64 = 1 << 18;

/// A grid being counted.
#[derive(Debug)]
pub(crate) struct Cells {
    track: TrackId,
    scalar: Scalar,
    zero: f64,
    scale: Magnitude,
    /// Values a cell holds, and those counted
    width: usize,
    lanes: Range<usize>,
    /// The time steps being counted, and the next tile of them
    window: Range<u64>,
    tile: u64,
    detail: detail::Cells,
}

/// What is counted of one tile's cells over one window.
struct Taken<'a, 'b> {
    window: Range<u64>,
    width: usize,
    lanes: Range<usize>,
    zero: f64,
    index: &'a GridIndex,
    worth: Magnitude,
    tally: &'a mut Tally<'b>,
    /// Cells counted: time steps times the tile's cells
    cells: u64,
    axes: &'a mut [Along],
    /// Along each axis, the place and the row of the picture of every cell of the tile
    at: Vec<Vec<(u32, u32)>>,
}

/// Along each axis, the place and the row of the picture of every cell of the tile `cells`, in the order they are
/// stored: the last axis fastest.
fn places_of(axes: &[Along], cells: &[Range<u32>]) -> Vec<Vec<(u32, u32)>> {
    let count: usize = cells.iter().map(ExactSizeIterator::len).product();
    let mut every = count;
    let along = axes.iter().zip(cells).map(|(axis, range)| {
        every = every.checked_div(range.len()).unwrap_or(0);
        let every = every;
        let of = |cell: u32| (cell / axis.cells_per_place(), cell / axis.cells_per_row());
        let once = range.clone().flat_map(move |cell| std::iter::repeat_n(of(cell), every));
        once.cycle().take(count).collect()
    });
    along.collect()
}

impl Taken<'_, '_> {
    /// Count the cells of `c` inside the window, read as numbers by `number`.
    fn count<T: Copy>(&mut self, c: &GridCells<'_, T>, number: fn(T) -> f64) {
        let GridValues::Cells(values) = c.values else {
            return;
        };
        let steps = c.first_item.max(self.window.start)..c.first_item.saturating_add(c.count).min(self.window.end);
        let Some(step) = usize::try_from(c.count).ok().and_then(|n| values.len().checked_div(n)) else {
            return;
        };
        let scale = self.index.stretches().find(|s| c.first_item < s.first_item.saturating_add(s.count));
        let factor = scale.map_or(1.0, |s| factor(s.grid.scale, self.worth));
        for item in steps {
            let from = (item - c.first_item) as usize * step;
            if let Some(tick) = self.index.tick_of(item) {
                let firsts = values.get(from..from + step).unwrap_or(&[]).iter().skip(self.lanes.start).step_by(self.width);
                for (axis, at) in self.axes.iter_mut().zip(&self.at) {
                    let rows = axis.picture.at(tick);
                    for (x, (place, row)) in firsts.clone().zip(at) {
                        let x = (number(*x) - self.zero) * factor;
                        if !x.is_finite() {
                            continue;
                        }
                        if let (Some(place), Some(row)) = (axis.places.get_mut(*place as usize), rows.get_mut(*row as usize)) {
                            place.add(x, 1);
                            row.add(x);
                        }
                    }
                }
            }
            for cell in values.get(from..from + step).unwrap_or(&[]).chunks_exact(self.width) {
                for (x, spread) in cell.iter().skip(self.lanes.start).zip(&mut *self.tally.spreads) {
                    spread.add((number(*x) - self.zero) * factor);
                }
                self.cells += 1;
            }
        }
    }
}

impl Cells {
    pub fn new(def: &TrackDefOwned, lanes: Lanes) -> Result<Self, Error> {
        let shape = GridShape::of(def).ok_or(InputError::NotNumbers)?;
        Ok(Self {
            track: eventfull_store::describe::track_def_id(def),
            scalar: shape.shape.element.scalar(),
            zero: zero_of(&shape.shape.element),
            scale: shape.scale,
            width: shape.lanes,
            lanes: lanes_of(lanes, shape.lanes)?,
            window: 0..0,
            tile: 0,
            detail: detail::Cells {
                axes: shape.axes.iter().map(|a| Along::new(a.extent.0, ticks_of(shape.period))).collect(),
            },
        })
    }

    pub fn detail(&self) -> &detail::Cells {
        &self.detail
    }

    pub fn lanes(&self) -> Range<usize> {
        self.lanes.clone()
    }

    pub fn worth(&self) -> Magnitude {
        self.scale
    }

    /// Count the next tile of the time steps being counted; the end of those held. The steps are passed once every
    /// tile of them is counted.
    pub fn read_piece<P: PieceSources>(&mut self, reader: &ChainReader<P>, tally: &mut Tally<'_>) -> Result<u64, Error> {
        let index = reader.grid_index(self.track)?;
        // what every tile holds: a time step counts whole
        let held = index.whole_end(GridBlocks::Cells(0));
        if self.tile == 0 {
            tally.skip_dropped(index.items().start.min(held));
            self.window = *tally.at..self.window_end(&index, *tally.at, held);
        }
        if self.window.is_empty() {
            return Ok(held);
        }
        let layout = &index.shape().layout;
        let (mut rest, mut cells) = (self.tile, Vec::with_capacity(layout.tiles().len()));
        for (axis, tiles) in layout.tiles().iter().enumerate().rev() {
            let tiles = u64::from(*tiles).max(1);
            let at = u32::try_from(rest % tiles).unwrap_or(0);
            cells.push(layout.cell_range(axis, at).unwrap_or(0..0));
            rest /= tiles;
        }
        cells.reverse();
        self.read_tile(reader, &index, &cells, tally)?;
        self.tile += 1;
        if self.tile >= layout.tiles().iter().map(|t| u64::from(*t)).product() {
            self.tile = 0;
            *tally.at = self.window.end;
        }
        Ok(held)
    }

    /// The end of the time steps to count from `from` on: whole chunks, until a tile's values reach [VALUES_MAX].
    fn window_end(&self, index: &GridIndex, from: u64, held: u64) -> u64 {
        let shape = index.shape();
        let cells: u64 = shape.axes.iter().map(|a| u64::from(a.tile_extent.0.min(a.extent.0)).max(1)).product();
        let steps_max = (VALUES_MAX / cells.saturating_mul(self.width as u64).max(1)).max(1);
        let ends = index.stretches().map(|s| s.first_item.saturating_add(s.count)).filter(|end| *end > from);
        let mut window = from;
        for end in ends {
            if window > from && end - from > steps_max {
                break;
            }
            window = end;
        }
        window.min(held)
    }

    /// Count the tile of cells `cells` over the window.
    fn read_tile<P: PieceSources>(
        &mut self,
        reader: &ChainReader<P>,
        index: &GridIndex,
        cells: &[Range<u32>],
        tally: &mut Tally<'_>,
    ) -> Result<(), Error> {
        let steps = || {
            index
                .stretches()
                .filter(|s| s.first_item < self.window.end && self.window.start < s.first_item + s.count)
        };
        let first = steps().next().map(|s| s.first_item.max(self.window.start)).and_then(|i| index.tick_of(i));
        let last = steps()
            .last()
            .map(|s| (s.first_item + s.count).min(self.window.end) - 1)
            .and_then(|i| index.tick_of(i));
        let mut taken = Taken {
            at: places_of(&self.detail.axes, cells),
            axes: &mut self.detail.axes,
            window: self.window.clone(),
            width: self.width,
            lanes: self.lanes.clone(),
            zero: self.zero,
            index,
            worth: self.scale,
            tally,
            cells: 0,
        };
        if let (Some(first), Some(last)) = (first, last) {
            visit(self.scalar, reader, (first..last.saturating_add(1), cells), &mut taken)?;
        }
        let of_step: u64 = cells.iter().map(|c| u64::from(c.end - c.start)).product();
        let expected = (self.window.end - self.window.start).saturating_mul(of_step);
        let unread = expected.saturating_sub(taken.cells);
        tally.unread(unread);
        Ok(())
    }
}

/// Hand the chunks of the cells that meet the ticks `at` names to `taken`, by the type the values are stored in.
#[expect(clippy::cast_precision_loss, reason = "a 64-bit value rounded, as the crate says")]
fn visit<P: PieceSources>(
    scalar: Scalar,
    reader: &ChainReader<P>,
    at: (Range<i64>, &[Range<u32>]),
    taken: &mut Taken<'_, '_>,
) -> Result<(), Error> {
    match scalar {
        Scalar::I8 => tile::<i8, P>(reader, at, taken, f64::from),
        Scalar::I16 => tile::<i16, P>(reader, at, taken, f64::from),
        Scalar::I32 => tile::<i32, P>(reader, at, taken, f64::from),
        Scalar::I64 => tile::<i64, P>(reader, at, taken, |x| x as f64),
        Scalar::U8 => tile::<u8, P>(reader, at, taken, f64::from),
        Scalar::U16 => tile::<u16, P>(reader, at, taken, f64::from),
        Scalar::U32 => tile::<u32, P>(reader, at, taken, f64::from),
        Scalar::U64 => tile::<u64, P>(reader, at, taken, |x| x as f64),
        Scalar::F32 => tile::<f32, P>(reader, at, taken, f64::from),
        Scalar::F64 => tile::<f64, P>(reader, at, taken, |x| x),
        Scalar::Bool => tile::<bool, P>(reader, at, taken, |x| f64::from(u8::from(x))),
    }
}

/// Count a tile's chunks of values `T`.
fn tile<T: GridValue + Default, P: PieceSources>(
    reader: &ChainReader<P>,
    (ticks, cells): (Range<i64>, &[Range<u32>]),
    taken: &mut Taken<'_, '_>,
    number: fn(T) -> f64,
) -> Result<(), Error> {
    // a chunk that did not read is missing from the cells taken, and counts as unread by that
    reader.grid_cells::<T>(taken.index, ticks, cells, 0, |c| taken.count(c, number))?;
    Ok(())
}
