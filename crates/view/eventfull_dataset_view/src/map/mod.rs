//! Two axes of a grid as a picture of coloured cells, and a cut through a grid as a table (DATA-4).
//!
//! ```
//! # fn main() -> Result<(), eventfull_dataset_view::ViewError> {
//! use eventfull_dataset::{GridSource, MemoryGrid, PlaceIndex, TableSource};
//! use eventfull_dataset_view::{HeldPlace, Map, MapSpec, Shown, Size};
//!
//! let grid = MemoryGrid::efficiency();
//! let spec = MapSpec::first(&grid)?;
//! let map = Map::layout(&grid, &spec, Size { width: 480.0, height: 260.0 })?;
//! assert_eq!((map.across.title.as_str(), map.up.title.as_str()), ("load current (A)", "input voltage (V)"));
//!
//! // the efficiency along the load at 12 V: a table with "input voltage = 12 V" among its conditions
//! let at = HeldPlace { axis: "input voltage".into(), place: PlaceIndex::new(4) };
//! let cut = Map::cut(&grid, "load current", &[at], Shown::Value)?;
//! assert_eq!(cut.row_count().get(), 24);
//! assert_eq!(cut.conditions().get("input voltage").unwrap().to_string(), "12 V");
//! # Ok(())
//! # }
//! ```
//!
//! # Large grids
//!
//! [MapData::read] reads on a job's thread, [Map::placed] lays out what was read in every frame. A grid of more cells
//! than points is put together to about the points there are, each block with its greatest and its least number. A range
//! of an axis reads the cells there alone.
//!
//! # Colours
//!
//! The ends of the colours are the least and the greatest number read, or two quantiles of them, which leaves a few
//! outliers out ([ColourFit]). A missing or an infinite cell is no number of either, and [Map] counts both.

mod axis;
mod data;

use std::ops::Range;
use std::sync::Arc;

use eventfull_dataset::{
    Axis, CellBox, CellCount, Column, Columns, Condition, GridSource, HeldTable, Parts, PlaceIndex, ReadPart, Role, Unit, Values,
};
use eventfull_view::histogram::Fraction;

pub use self::axis::{CellPlaces, MapAxis};
pub use self::data::MapData;
use crate::{Place, Scale, Size, ValueRange, ViewError};

/// The number of a cell that is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Shown {
    /// The number itself; of a complex one its real part.
    #[default]
    Value,
    /// The imaginary part of a complex number.
    Imaginary,
    /// The size of a complex number, in the grid's unit.
    Magnitude,
    /// The angle of a complex number in degrees, above -180 to 180.
    Phase,
}

/// A place along an axis that is not drawn: the picture and the cut are at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldPlace {
    /// The axis' name.
    pub axis: String,
    /// The place along it.
    pub place: PlaceIndex,
}

/// What a map shows, as plain values: part of a saved layout and of a command.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MapSpec {
    /// The name of the axis that lies across.
    pub across: String,
    /// The name of the axis that stands.
    pub up: String,
    /// Where the picture is along the other axes; one not named is at its first place.
    pub at: Vec<HeldPlace>,
    /// Which number of the cells is shown.
    pub shown: Shown,
    /// How the values across are placed.
    pub across_scale: Scale,
    /// How the values upwards are placed.
    pub up_scale: Scale,
    /// The values at the ends of the axis across, in its unit: a zoom. None shows all of it.
    pub across_range: Option<ValueRange>,
    /// The values at the ends of the axis upwards.
    pub up_range: Option<ValueRange>,
    /// Which number colours a block of cells too narrow to tell apart.
    pub block: BlockShown,
    /// The numbers at the ends of the colours; None fits the cells as [Self::fit] says. Zoomed in, fewer cells are
    /// read, so colours that shall stay as they are take the range of the map before.
    pub range: Option<ValueRange>,
    /// How the colours fit the cells where no range is set.
    pub fit: ColourFit,
}

/// How the ends of the colours are found among the finite numbers of the cells read.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ColourFit {
    /// The least and the greatest number.
    #[default]
    All,
    /// Two quantiles, so that a few outliers do not take the colours from the rest: `low` 0.02 and `high` 0.98 leave
    /// out 2 % at each end.
    ///
    /// The quantile `q` of `n` numbers in rising order, the first numbered 0, is the one at `q · (n - 1)`; between two
    /// it is on the straight line from one to the other. It is exact: every cell read counts once, also those of a
    /// block. 0 and 1 are the least and the greatest.
    Quantiles {
        /// The share of the numbers below the low end.
        low: Fraction,
        /// The share of the numbers below the high end, above `low`.
        high: Fraction,
    },
}

/// Which number of a block of cells colours it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BlockShown {
    /// The greatest, so a peak of one cell is seen.
    #[default]
    Greatest,
    /// The least, so a dip is.
    Least,
}

impl MapSpec {
    /// The first map of a grid nobody described: its last axis across, the one before it upwards, the others at their
    /// first place. An error for a grid of one axis: its cut is a table to plot.
    pub fn first(grid: &dyn GridSource) -> Result<Self, ViewError> {
        let [.., up, across] = grid.axes() else {
            return Err(ViewError::Value("a map takes a grid of two axes at least"));
        };
        Ok(Self {
            across: across.name().to_owned(),
            up: up.name().to_owned(),
            ..Self::default()
        })
    }
}

/// The cell under a place, or the block of cells.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapCell {
    /// Its places along the axis across.
    pub across: CellPlaces,
    /// Its places along the axis upwards.
    pub up: CellPlaces,
    /// The number that colours it; None where it is missing, in a block where every cell is.
    pub value: Option<f64>,
    /// The least and the greatest finite number of its cells; None where there is none.
    pub ends: Option<(f64, f64)>,
}

impl MapCell {
    /// How many cells of the grid it covers.
    pub fn count(&self) -> CellCount {
        CellCount::new(u64::from(self.across.count()) * u64::from(self.up.count()))
    }
}

/// A map laid out: the edges of its cells in points, the number of each, and the range of the colours.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    /// The room it was laid out in.
    pub size: Size,
    /// The axis across.
    pub across: MapAxis,
    /// The axis upwards.
    pub up: MapAxis,
    /// The least number of each cell, NaN where it is missing: a row of cells along [Self::across] after the other, the
    /// lowest first. A block has that of its finite numbers.
    pub least: Arc<[f64]>,
    /// The greatest number of each cell in the same order; the same as [Self::least] where a cell covers one place.
    pub greatest: Arc<[f64]>,
    /// Which of the two colours a cell ([Self::numbers]).
    pub block: BlockShown,
    /// The name of the numbers, with the unit: `efficiency (%)`.
    pub title: String,
    /// The unit of the numbers.
    pub unit: Unit,
    /// The numbers at the ends of the colours; None where no cell read has a finite number.
    pub range: Option<ValueRange>,
    /// The cells of the grid that were read and are missing.
    pub missing: CellCount,
    /// Those that are infinite, which no end of the colours counts either.
    pub infinite: CellCount,
}

impl Map {
    /// Reads and places the cells `spec` shows of `grid` in a picture of `size`: [MapData::read] and [Self::placed] in
    /// one. It may wait for a disk, so it is for a job, not for a frame.
    pub fn layout(grid: &dyn GridSource, spec: &MapSpec, size: Size) -> Result<Self, ViewError> {
        Self::placed(&MapData::read(grid, spec, size)?, spec, size)
    }

    /// Places `data`, read for `spec`, in a picture of `size`: quick enough for every frame.
    ///
    /// With another size, another range of an axis or of the colours, or the other number of a block, `data` stays good:
    /// a zoom shows what was read until the finer read is there. Anything else needs another read.
    ///
    /// An error for no room, a range an axis can't have, and a `spec` that `data` was not read for.
    pub fn placed(data: &MapData, spec: &MapSpec, size: Size) -> Result<Self, ViewError> {
        data.place(spec, size)
    }

    /// The number that colours each cell, NaN where it is missing, in the order of [Self::least].
    pub fn numbers(&self) -> &[f64] {
        match self.block {
            BlockShown::Greatest => &self.greatest,
            BlockShown::Least => &self.least,
        }
    }

    /// The cell under `place`; None outside the picture and where nothing was read.
    pub fn at(&self, place: Place) -> Option<MapCell> {
        let (column, row) = (self.across.cell_at(place.x)?, self.up.cell_at(self.size.height - place.y)?);
        let at = row * self.across.cells.len() + column;
        let ends = (*self.least.get(at)?, *self.greatest.get(at)?);
        Some(MapCell {
            across: *self.across.cells.get(column)?,
            up: *self.up.cells.get(row)?,
            value: self.numbers().get(at).copied().filter(|v| !v.is_nan()),
            ends: Some(ends).filter(|(least, greatest)| least.is_finite() && greatest.is_finite()),
        })
    }

    /// The cells of `grid` along the axis named `along`, at the places `at` of the others, as a table of two columns:
    /// the axis, set, and the number, measured. An axis not named is at its first place. It may wait for a disk.
    ///
    /// Its conditions are the grid's and one for each axis it is held at, so cuts at several places are a
    /// [Family](crate::Family).
    pub fn cut(grid: &dyn GridSource, along: &str, at: &[HeldPlace], shown: Shown) -> Result<HeldTable, ViewError> {
        let axis = grid.axis(along)?;
        let numbers = read_shown(grid, &box_of(grid, &[(axis, 0..grid_places(grid, axis)?)], at)?, shown)?;
        let mut conditions = grid.conditions().clone();
        for (_, held) in grid.axes().iter().enumerate().filter(|(other, _)| *other != axis) {
            let place = place_of(held, at)?;
            let value = held.at(place).ok_or(ViewError::Value("a place lies past the end of its axis"))?;
            conditions = conditions.with(Condition::number(held.name(), value, held.unit().symbol()))?;
        }
        let along = grid.axes().get(axis).ok_or(ViewError::Nothing)?;
        let places = (0..along.count()).filter_map(|place| along.at(PlaceIndex::new(place))).collect();
        let quantity = Column {
            unit: named(grid, shown).1,
            ..Column::number(&shown_name(grid, shown), "")
        };
        let columns = vec![
            Column::number(along.name(), along.unit().symbol()).role(Role::Independent),
            quantity,
        ];
        Ok(HeldTable::new(
            Columns::new(columns)?,
            conditions,
            vec![Values::Numbers(places), Values::Numbers(numbers)],
        )?)
    }
}

/// Where a cut or a picture is along `axis`: as `at` says, else at its first place.
fn place_of(axis: &Axis, at: &[HeldPlace]) -> Result<PlaceIndex, ViewError> {
    let place = at.iter().find(|held| held.axis == axis.name()).map_or(PlaceIndex::new(0), |held| held.place);
    if place.get() < axis.count() {
        Ok(place)
    } else {
        Err(ViewError::Value("a place lies past the end of its axis"))
    }
}

/// How many places the axis at `axis` has.
fn grid_places(grid: &dyn GridSource, axis: usize) -> Result<u32, ViewError> {
    Ok(grid.axes().get(axis).ok_or(ViewError::Nothing)?.count())
}

/// The places `along` some axes, and one place along each other.
fn box_of(grid: &dyn GridSource, along: &[(usize, Range<u32>)], at: &[HeldPlace]) -> Result<CellBox, ViewError> {
    if let Some(unknown) = at.iter().find(|held| grid.axis(&held.axis).is_err()) {
        grid.axis(&unknown.axis)?;
    }
    let ranges = grid.axes().iter().enumerate().map(|(i, axis)| {
        if let Some((_, places)) = along.iter().find(|(at, _)| *at == i) {
            return Ok(places.clone());
        }
        let place = place_of(axis, at)?.get();
        Ok(place..place + 1)
    });
    Ok(CellBox::new(ranges.collect::<Result<_, ViewError>>()?))
}

/// The number `shown` of each cell of `cells`, NaN where it is missing.
fn read_shown(grid: &dyn GridSource, cells: &CellBox, shown: Shown) -> Result<Vec<f64>, ViewError> {
    if shown != Shown::Value && grid.parts() == Parts::One {
        return Err(ViewError::Value("the cells are no complex numbers"));
    }
    let of_both = |of: fn(f64, f64) -> f64| -> Result<Vec<f64>, ViewError> {
        let (real, imaginary) = (grid.cells(cells, ReadPart::First)?, grid.cells(cells, ReadPart::Imaginary)?);
        Ok(real.iter().zip(&imaginary).map(|(re, im)| of(*re, *im)).collect())
    };
    match shown {
        Shown::Value => Ok(grid.cells(cells, ReadPart::First)?),
        Shown::Imaginary => Ok(grid.cells(cells, ReadPart::Imaginary)?),
        Shown::Magnitude => of_both(libm::hypot),
        Shown::Phase => of_both(|re, im| libm::atan2(im, re).to_degrees()),
    }
}

/// The name of what is shown: `S21`, `S21, phase`.
fn shown_name(grid: &dyn GridSource, shown: Shown) -> String {
    let name = &grid.quantity().name;
    match shown {
        Shown::Value => name.clone(),
        Shown::Imaginary => format!("{name}, imaginary"),
        Shown::Magnitude => format!("{name}, magnitude"),
        Shown::Phase => format!("{name}, phase"),
    }
}

/// The name of what is shown with its unit, and the unit.
fn named(grid: &dyn GridSource, shown: Shown) -> (String, Unit) {
    let unit = if shown == Shown::Phase {
        Unit::from("°")
    } else {
        grid.quantity().unit.clone()
    };
    let name = shown_name(grid, shown);
    (if unit.is_none() { name } else { format!("{name} ({unit})") }, unit)
}
