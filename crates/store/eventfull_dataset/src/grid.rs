//! A grid to read: values over axes of its own, without a time.

use std::ops::Range;
use std::sync::Arc;

pub use crate::counts::AxisPlace;
use crate::model::check_name;
use crate::{CELLS_MAX, CellCount, Conditions, DatasetError, PlaceIndex, Unit};

/// The most axes a grid has, as many as a grid track beside its time.
pub const AXES_MAX: usize = 31;

/// Where the places of an axis are, in the axis' unit.
#[derive(Debug, Clone, PartialEq)]
pub enum Places {
    /// Place `i` is at `first + i · step`.
    Regular {
        /// Where the first place is.
        first: f64,
        /// How far each is from the one before, not 0.
        step: f64,
        /// How many there are.
        count: u32,
    },
    /// A value per place, strictly rising or strictly falling: `0.05, 0.25, 0.375`.
    Listed(Arc<[f64]>),
}

/// One axis of a grid: `load current`, 24 places from 0.05 to 3 A.
///
/// ```
/// use eventfull_dataset::{Axis, PlaceIndex};
///
/// let vin = Axis::regular("input voltage", "V", 8.0, 1.0, 13).unwrap();
/// assert_eq!(vin.at(PlaceIndex::new(4)), Some(12.0));
/// assert_eq!(vin.count(), 13);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Axis {
    name: String,
    unit: Unit,
    places: Places,
}

impl Axis {
    /// An axis of `count` places, `step` apart from `first`.
    pub fn regular(name: &str, unit: &str, first: f64, step: f64, count: u32) -> Result<Self, DatasetError> {
        Self::new(name, Unit::from(unit), Places::Regular { first, step, count })
    }

    /// An axis with a place at each of `places`, which rise or fall.
    pub fn listed(name: &str, unit: &str, places: &[f64]) -> Result<Self, DatasetError> {
        Self::new(name, Unit::from(unit), Places::Listed(places.into()))
    }

    /// An axis named `name`. Refused: a name that can't be a column's, no places, a place that is not finite, places
    /// that neither rise nor fall.
    pub fn new(name: &str, unit: Unit, places: Places) -> Result<Self, DatasetError> {
        check_name(name)?;
        let refuse = |why| Err(DatasetError::Axis { axis: name.to_owned(), why });
        match &places {
            Places::Regular { count: 0, .. } => return refuse("it has no places"),
            Places::Listed(listed) if listed.is_empty() => return refuse("it has no places"),
            Places::Listed(listed) if u32::try_from(listed.len()).is_err() => return refuse("it has too many places"),
            Places::Regular { first, step, count } => {
                if !(first + step * f64::from(*count)).is_finite() {
                    return refuse("a place is not finite");
                }
                // a step within the rounding of the largest place makes two places one
                let largest = first.abs().max((first + step * f64::from(count - 1)).abs());
                let rounding = largest.next_up() - largest;
                if *step == 0.0 || *count > 1 && step.abs() < 2.0 * rounding {
                    return refuse("its places neither rise nor fall");
                }
            }
            Places::Listed(listed) => {
                if listed.iter().any(|v| !v.is_finite()) {
                    return refuse("a place is not finite");
                }
                if !(listed.is_sorted_by(|a, b| a < b) || listed.is_sorted_by(|a, b| a > b)) {
                    return refuse("its places neither rise nor fall");
                }
            }
        }
        Ok(Self { name: name.to_owned(), unit, places })
    }

    /// Its name, unlike every other axis' of the grid.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The unit of its places.
    pub fn unit(&self) -> &Unit {
        &self.unit
    }

    /// Where its places are.
    pub fn places(&self) -> &Places {
        &self.places
    }

    /// How many places it has, 1 at least.
    pub fn count(&self) -> u32 {
        match &self.places {
            Places::Regular { count, .. } => *count,
            Places::Listed(listed) => listed.len() as u32,
        }
    }

    /// The value at `place`; None past the last.
    pub fn at(&self, place: PlaceIndex) -> Option<f64> {
        match &self.places {
            Places::Regular { first, step, count } => (place.get() < *count).then(|| first + step * f64::from(place.get())),
            Places::Listed(listed) => listed.get(place.get() as usize).copied(),
        }
    }
}

/// What a grid's cells say: `efficiency` in `%`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quantity {
    /// Its name.
    pub name: String,
    /// The unit of the numbers.
    pub unit: Unit,
}

/// The numbers in a cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Parts {
    /// One number.
    #[default]
    One,
    /// A complex number: a real and an imaginary part.
    Complex,
}

/// Which number of each cell a read gives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadPart {
    /// The number of a cell that has one, the real part of a complex one.
    #[default]
    First,
    /// The imaginary part; an error for a grid without one.
    Imaginary,
}

/// The cells a read asks for: a range of places along each axis, in the axes' order.
///
/// ```
/// use eventfull_dataset::{CellBox, PlaceIndex};
///
/// // place 4 of the first axis, places 0 to 23 of the second
/// let cut = CellBox::new(vec![4..5, 0..24]);
/// assert_eq!(cut.count().get(), 24);
/// assert_eq!(cut.at(1), Some(PlaceIndex::new(0)..PlaceIndex::new(24)));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBox(Vec<Range<u32>>);

impl CellBox {
    /// The box of `places` along each axis, by the numbers of the places.
    pub fn new(places: Vec<Range<u32>>) -> Self {
        Self(places)
    }

    /// Every cell of a grid of `axes`.
    pub fn all(axes: &[Axis]) -> Self {
        Self(axes.iter().map(|axis| 0..axis.count()).collect())
    }

    /// The places along the axis `axis`, 0 the first.
    pub fn at(&self, axis: usize) -> Option<Range<PlaceIndex>> {
        self.0.get(axis).map(|r| PlaceIndex::new(r.start)..PlaceIndex::new(r.end))
    }

    /// How many cells it holds.
    pub fn count(&self) -> CellCount {
        let sides = self.0.iter().map(|r| u64::from(r.end.saturating_sub(r.start)));
        CellCount::new(sides.fold(1, u64::saturating_mul))
    }

    /// Refuses a box that is not one of a grid of `axes`, or holds more than [CELLS_MAX]: what a source checks first.
    pub fn check(&self, axes: &[Axis]) -> Result<(), DatasetError> {
        if self.0.len() != axes.len() {
            return Err(DatasetError::Damaged(format!("a box of {} axes on a grid of {}", self.0.len(), axes.len())));
        }
        for (range, axis) in self.0.iter().zip(axes) {
            if range.start >= range.end || range.end > axis.count() {
                return Err(DatasetError::Axis { axis: axis.name.clone(), why: "it has no such places" });
            }
        }
        let asked = self.count();
        if asked > CELLS_MAX {
            Err(DatasetError::TooMany { asked, max: CELLS_MAX })
        } else {
            Ok(())
        }
    }
}

/// A grid to read: an efficiency over input voltage and load, a matrix of S-parameters, an eye. As with a
/// [TableSource](crate::TableSource), a read may wait for a disk.
///
/// ```
/// # #[cfg(feature = "fakes")] {
/// use eventfull_dataset::{CellBox, GridSource, MemoryGrid, ReadPart};
///
/// let map = MemoryGrid::efficiency();
/// // the efficiency at the fifth input voltage, along the load
/// let cells = map.cells(&CellBox::new(vec![4..5, 0..24]), ReadPart::First).unwrap();
/// assert_eq!(cells.len(), 24);
/// # }
/// ```
pub trait GridSource: Send + Sync {
    /// Its axes, 1 to [AXES_MAX], their names unlike each other.
    fn axes(&self) -> &[Axis];

    /// What its cells say.
    fn quantity(&self) -> &Quantity;

    /// The numbers in a cell.
    fn parts(&self) -> Parts;

    /// What holds for the whole grid.
    fn conditions(&self) -> &Conditions;

    /// One number of each cell of `cells`, NaN where a cell is missing. The last axis runs fastest: the cells of a box
    /// of 2 by 3 come as (0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2).
    ///
    /// An error for a box that is not of this grid ([CellBox::check]) and for a part it does not have.
    fn cells(&self, cells: &CellBox, part: ReadPart) -> Result<Vec<f64>, DatasetError>;

    /// Where the axis named `name` is among [Self::axes], 0 the first.
    fn axis(&self, name: &str) -> Result<usize, DatasetError> {
        let at = self.axes().iter().position(|axis| axis.name == name);
        at.ok_or_else(|| DatasetError::Axis { axis: name.to_owned(), why: "the grid has none of this name" })
    }
}
