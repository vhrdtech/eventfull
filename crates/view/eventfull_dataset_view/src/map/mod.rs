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

use eventfull_dataset::{
    Axis, CellBox, Column, Columns, Condition, GridSource, HeldTable, Parts, PlaceIndex, ReadPart, Role, Unit, Values,
};

use crate::place::ticks_of;
use crate::{Place, Scale, Size, Tick, ValueAxis, ValueRange, ViewError};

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
    /// The numbers at the ends of the colours; None fits the cells.
    pub range: Option<ValueRange>,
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

/// One axis of a map.
#[derive(Debug, Clone, PartialEq)]
pub struct MapAxis {
    /// Its name with the unit: `load current (A)`.
    pub title: String,
    /// The unit of its places.
    pub unit: Unit,
    /// Its scale and range, from the outer edge of its lowest place to that of its highest.
    pub values: ValueAxis,
    /// Its ticks.
    pub ticks: Vec<Tick>,
    /// The edges of its cells in points from its low end, rising, one more than there are cells: an uneven axis has
    /// cells of uneven width.
    pub edges: Vec<f64>,
    /// The place of each cell, from the low end: against the grid's order where the axis falls.
    pub places: Vec<PlaceIndex>,
    /// The value at each of [Self::places], in the axis' unit. Between uneven places it is not the middle of the cell.
    pub at: Vec<f64>,
}

/// The cell under a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapCell {
    /// Its place along the axis across, and the value there.
    pub across: (PlaceIndex, f64),
    /// Its place along the axis upwards, and the value there.
    pub up: (PlaceIndex, f64),
    /// Its number; None where it is missing.
    pub value: Option<f64>,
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
    /// The number of each cell, NaN where it is missing: a row of cells along [Self::across] after the other, the
    /// lowest first.
    pub numbers: Vec<f64>,
    /// The name of the numbers, with the unit: `efficiency (%)`.
    pub title: String,
    /// The unit of the numbers.
    pub unit: Unit,
    /// The numbers at the ends of the colours; None where every cell is missing.
    pub range: Option<ValueRange>,
}

impl Map {
    /// Reads and places the cells `spec` shows of `grid` in a picture of `size`. It may wait for a disk.
    ///
    /// An error for an axis the grid does not have or that is named twice, a place past an axis' end, a number the cells
    /// do not have, places at or below 0 on a log axis, and no room.
    pub fn layout(grid: &dyn GridSource, spec: &MapSpec, size: Size) -> Result<Self, ViewError> {
        let axes = grid.axes();
        let (across, up) = (grid.axis(&spec.across)?, grid.axis(&spec.up)?);
        if across == up {
            return Err(ViewError::Value("a map needs two axes of the grid"));
        }
        let read = read_shown(grid, &box_of(grid, &[across, up], &spec.at)?, spec.shown)?;
        let axis = |at: usize, scale, len_px, stands| match axes.get(at) {
            Some(axis) => map_axis(axis, scale, len_px, stands),
            None => Err(ViewError::Nothing),
        };
        let (columns, rows) = (axis(across, spec.across_scale, size.width, false)?, axis(up, spec.up_scale, size.height, true)?);
        // the cells come with the grid's later axis fastest
        let side = if across > up { columns.places.len() } else { rows.places.len() };
        let mut numbers = Vec::with_capacity(read.len());
        for row in &rows.places {
            for column in &columns.places {
                let (slow, fast) = if across > up { (row, column) } else { (column, row) };
                numbers.push(read.get(slow.get() as usize * side + fast.get() as usize).copied().unwrap_or(f64::NAN));
            }
        }
        let range = spec.range.or_else(|| range_of(&numbers));
        let (title, unit) = named(grid, spec.shown);
        Ok(Self { size, across: columns, up: rows, numbers, title, unit, range })
    }

    /// The cell under `place`; None outside the picture.
    pub fn at(&self, place: Place) -> Option<MapCell> {
        let (column, row) = (cell_at(&self.across, place.x)?, cell_at(&self.up, self.size.height - place.y)?);
        let value = |axis: &MapAxis, cell: usize| Some((*axis.places.get(cell)?, *axis.at.get(cell)?));
        let number = self.numbers.get(row * self.across.places.len() + column)?;
        let value_of = Some(*number).filter(|v| !v.is_nan());
        Some(MapCell {
            across: value(&self.across, column)?,
            up: value(&self.up, row)?,
            value: value_of,
        })
    }

    /// The cells of `grid` along the axis named `along`, at the places `at` of the others, as a table of two columns:
    /// the axis, set, and the number, measured. An axis not named is at its first place. It may wait for a disk.
    ///
    /// Its conditions are the grid's and one for each axis it is held at, so cuts at several places are a
    /// [Family](crate::Family).
    pub fn cut(grid: &dyn GridSource, along: &str, at: &[HeldPlace], shown: Shown) -> Result<HeldTable, ViewError> {
        let axis = grid.axis(along)?;
        let numbers = read_shown(grid, &box_of(grid, &[axis], at)?, shown)?;
        let mut conditions = grid.conditions().clone();
        for (other, held) in grid.axes().iter().enumerate().filter(|(other, _)| *other != axis) {
            let place = place_of(held, at)?;
            let value = held.at(place).ok_or(ViewError::Value("a place lies past the end of its axis"))?;
            debug_assert!(other != axis, "the axis cut along holds no place");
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

/// All places along the axes `whole`, one along each other.
fn box_of(grid: &dyn GridSource, whole: &[usize], at: &[HeldPlace]) -> Result<CellBox, ViewError> {
    if let Some(unknown) = at.iter().find(|held| grid.axis(&held.axis).is_err()) {
        grid.axis(&unknown.axis)?;
    }
    let ranges = grid.axes().iter().enumerate().map(|(i, axis)| {
        if whole.contains(&i) {
            return Ok(0..axis.count());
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

/// An axis with the edges of its cells: half way between two places on the scale, and as far beyond the outer ones.
fn map_axis(axis: &Axis, scale: Scale, len_px: f64, stands: bool) -> Result<MapAxis, ViewError> {
    let mut places: Vec<_> = (0..axis.count()).map(PlaceIndex::new).filter_map(|p| Some((p, axis.at(p)?))).collect();
    places.sort_by(|a, b| a.1.total_cmp(&b.1));
    let along = |v: f64| if scale == Scale::Log { v.ln() } else { v };
    let back = |v: f64| if scale == Scale::Log { v.exp() } else { v };
    if scale == Scale::Log && places.iter().any(|(_, v)| *v <= 0.0) {
        return Err(ViewError::Value("a log axis has no place for 0 and below"));
    }
    let at: Vec<f64> = places.iter().map(|(_, v)| along(*v)).collect();
    let mut edges: Vec<f64> = at.windows(2).filter_map(|two| Some(two.first()?.midpoint(*two.last()?))).collect();
    let (Some(first), Some(last)) = (at.first(), at.last()) else {
        return Err(ViewError::Nothing);
    };
    // one place alone is a cell of width 1, or of a tenth of a large value
    let alone = first.abs().max(5.0) * 0.1;
    let (low, high) = (edges.first().map_or(alone, |e| e - first), edges.last().map_or(alone, |e| last - e));
    edges.insert(0, first - low);
    edges.push(last + high);
    let (lo, hi) = (edges.first().copied().unwrap_or(0.0), edges.last().copied().unwrap_or(1.0));
    let range = ValueRange { lo: back(lo), hi: back(hi) };
    let values = ValueAxis::new(scale, range, len_px).ok_or(ViewError::NoRoom)?;
    Ok(MapAxis {
        title: if axis.unit().is_none() {
            axis.name().to_owned()
        } else {
            format!("{} ({})", axis.name(), axis.unit())
        },
        unit: axis.unit().clone(),
        ticks: ticks_of(&values, stands),
        edges: edges.iter().map(|e| (e - lo) / (hi - lo) * len_px).collect(),
        values,
        at: places.iter().map(|(_, v)| *v).collect(),
        places: places.into_iter().map(|(place, _)| place).collect(),
    })
}

/// The cell of `axis` at `at` points from its low end.
fn cell_at(axis: &MapAxis, at: f64) -> Option<usize> {
    let after = axis.edges.partition_point(|edge| *edge <= at);
    after.checked_sub(1).filter(|cell| *cell < axis.places.len())
}

/// From the least to the greatest number there is.
fn range_of(numbers: &[f64]) -> Option<ValueRange> {
    let finite = || numbers.iter().copied().filter(|v| v.is_finite());
    ValueRange::new(finite().reduce(f64::min)?, finite().reduce(f64::max)?)
}
