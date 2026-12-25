//! A grid as a table, for formats that take only tables.

use core::error::Error;
use core::fmt;

use eventfull_export_api::{
    AxisOwned, CellsOwned, ColumnOwned, DataOwned, GridStepsOwned, Kind, LossOwned, Place, Role, ShapeOwned, TrackOwned,
};
use eventfull_export_module::{Cell, losses};

use crate::samples::{Column, Of, column, gcd};
use crate::{Rows, Source, SourceError};

/// A grid as a table: a row for each place of each step, with the time, the place on the axis and the value. Places and
/// scaled values stay exact where 128 bits hold them, else the losses say so.
#[derive(Debug)]
pub struct GridTable<S> {
    grid: S,
    track: TrackOwned,
    axis: AxisOwned,
    /// The denominator of the places in their lowest terms.
    den: u64,
    cell: Column,
    rows: Rows,
    /// The steps being written and the value of them next.
    block: Option<(Vec<i64>, CellsOwned, usize)>,
}

/// Why a grid cannot be shown as a table, or a fault in its blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GridError {
    /// The track is not a grid of a known type with an axis.
    NotGrid,
    /// It has more values than can be counted.
    TooLarge,
    /// The values of a block are not those of its steps.
    PartStep {
        /// Its values.
        values: usize,
        /// Its steps.
        steps: usize,
    },
}

impl fmt::Display for GridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotGrid => write!(f, "the track is no grid of numbers"),
            Self::TooLarge => write!(f, "the grid has more values than can be counted"),
            Self::PartStep { values, steps } => write!(f, "{values} values are not those of {steps} steps"),
        }
    }
}

impl Error for GridError {}

impl<S: Source> GridTable<S> {
    /// The table of `grid`.
    ///
    /// # Errors
    ///
    /// [GridError] for a track that is no grid, or one of too many values.
    pub fn new(grid: S) -> Result<Self, GridError> {
        let of = grid.track();
        let ShapeOwned::Grid { cell, stored, axis, steps } = &of.shape else {
            return Err(GridError::NotGrid);
        };
        if axis.places == 0 || axis.den == 0 {
            return Err(GridError::NotGrid);
        }
        let as_column = Column::new(cell.scale, Kind::of(*stored).ok_or(GridError::NotGrid)?);
        let common = gcd(gcd(axis.first.unsigned_abs(), axis.step.unsigned_abs()), axis.den);
        let den = axis.den / common;
        let time = ColumnOwned {
            name: "Time".to_owned(),
            unit: String::new(),
            description: "When the step starts.".to_owned(),
            role: Role::Start,
            kind: Kind::Time,
        };
        let place = ColumnOwned {
            name: axis.name.clone(),
            unit: axis.unit.clone(),
            description: axis.description.clone(),
            role: Role::Value,
            kind: if den == 1 { whole(axis, common) } else { Kind::Ratio { den } },
        };
        let columns = vec![time, place, column((cell, &as_column))];
        let rows = steps.map(|steps| steps.checked_mul(axis.places.into()).ok_or(GridError::TooLarge)).transpose()?;
        let (axis, building) = (axis.clone(), Rows::new(&columns));
        let track = TrackOwned { shape: ShapeOwned::Table { columns, rows }, ..of.clone() };
        Ok(Self {
            grid,
            track,
            axis,
            den,
            cell: as_column,
            rows: building,
            block: None,
        })
    }

    /// The place `n` of the axis.
    fn place(&self, n: usize) -> Cell<'static> {
        let num = i128::from(self.axis.first) + n as i128 * i128::from(self.axis.step);
        // the common divisor of the axis divides every place
        let num = num / i128::from(self.axis.den / self.den);
        if self.den == 1 {
            Cell::Int(num)
        } else {
            Cell::Ratio { num, den: self.den }
        }
    }

    /// The next block of the grid, its values as many as its steps have; none after the last.
    fn load(&mut self) -> Result<Option<(Vec<i64>, CellsOwned, usize)>, SourceError> {
        let Some(data) = self.grid.next()? else { return Ok(None) };
        let DataOwned::Grid(GridStepsOwned { ticks, values }) = data else {
            return Err(GridError::NotGrid.into());
        };
        if usize::try_from(self.axis.places).ok().and_then(|places| places.checked_mul(ticks.len())) != Some(values.len()) {
            return Err(GridError::PartStep { values: values.len(), steps: ticks.len() }.into());
        }
        Ok(Some((ticks, CellsOwned { states: vec![], values }, 0)))
    }
}

/// The kind of places that are whole numbers.
fn whole(axis: &AxisOwned, by: u64) -> Kind {
    let first = i128::from(axis.first) / i128::from(by);
    let last = first + i128::from(axis.places - 1) * i128::from(axis.step) / i128::from(by);
    Kind::Int { min: first.min(last), max: first.max(last) }
}

impl<S: Source> Source for GridTable<S> {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        let places = usize::try_from(self.axis.places)?;
        while !self.rows.is_full() {
            let Some((ticks, cells, at)) = self.block.take() else {
                self.block = self.load()?;
                if self.block.is_none() {
                    break;
                }
                continue;
            };
            let mut next = at;
            while let Some(tick) = ticks.get(next / places).filter(|_| !self.rows.is_full()) {
                let value = self.cell.cell(Cell::of(Kind::F64, &cells, next));
                self.rows.push(&[Cell::Time(*tick), self.place(next % places), value])?;
                next += 1;
            }
            if next < cells.values.len() {
                self.block = Some((ticks, cells, next));
            }
        }
        Ok(self.rows.take())
    }

    fn losses(&self) -> Vec<LossOwned> {
        // the value is the third column of the table and the only part of the grid
        let moved = |loss: LossOwned| match loss.place {
            Place::Part { track, part } => LossOwned {
                place: Place::Part { track, part: part.saturating_add(2) },
                ..loss
            },
            _ => loss,
        };
        let scaled = matches!(self.cell, Column::Rounded { .. });
        let scaled = scaled.then(|| losses::scaled_to_double(Place::Part { track: 0, part: 2 }));
        self.grid.losses().into_iter().map(moved).chain(scaled).collect()
    }
}
