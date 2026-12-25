//! A curve to work on, and a region of its x.

use alloc::vec::Vec;
use core::ops::Range;

use crate::CurveError;
use crate::error::{at_most, setting};

/// The most points of one curve, 1 048 576.
pub const POINTS_MAX: usize = 1 << 20;

/// A curve: y over a rising x, its points evenly spaced or not. A missing cell of y is NaN.
///
/// ```
/// use eventfull_curve::{Curve, CurveError};
///
/// let curve = Curve::new(&[0.0, 1.0, 2.5], &[4.0, f64::NAN, 6.0])?;
/// assert_eq!(curve.present().count(), 2);
/// assert_eq!(Curve::new(&[0.0, 0.0], &[1.0, 1.0]), Err(CurveError::NotRising { row: 1 }));
/// # Ok::<(), CurveError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve<'a> {
    x: &'a [f64],
    y: &'a [f64],
}

impl<'a> Curve<'a> {
    /// The curve of `y` over `x`. Refused: columns of different lengths, more than [POINTS_MAX] points, an x that is
    /// not finite or does not rise, an infinite y.
    pub fn new(x: &'a [f64], y: &'a [f64]) -> Result<Self, CurveError> {
        if x.len() != y.len() {
            return Err(CurveError::Lengths { x: x.len(), other: y.len() });
        }
        at_most("points", x.len(), POINTS_MAX)?;
        if let Some(row) = x.iter().zip(y).position(|(x, y)| !x.is_finite() || y.is_infinite()) {
            return Err(CurveError::NotFinite { row });
        }
        if let Some(before) = x.windows(2).position(|pair| matches!(pair, [a, b] if a >= b)) {
            return Err(CurveError::NotRising { row: before + 1 });
        }
        Ok(Self { x, y })
    }

    /// The x of every row.
    pub fn x(&self) -> &'a [f64] {
        self.x
    }

    /// The y of every row, NaN where it is missing.
    pub fn y(&self) -> &'a [f64] {
        self.y
    }

    /// The number of rows, missing cells included.
    pub fn len(&self) -> usize {
        self.x.len()
    }

    /// Whether it has no rows.
    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    /// The rows whose x lies in `region`, its ends included.
    pub fn rows_in(&self, region: Region) -> Range<usize> {
        let first = self.x.partition_point(|x| *x < region.from);
        first..self.x.partition_point(|x| *x <= region.to).max(first)
    }

    /// Row, x and y of each cell that is not missing.
    pub fn present(&self) -> impl Iterator<Item = (usize, f64, f64)> + 'a {
        let (x, y) = (self.x, self.y);
        x.iter().zip(y).enumerate().filter(|(_, (_, y))| !y.is_nan()).map(|(row, (x, y))| (row, *x, *y))
    }

    /// The cells of `region` that are not missing, as rows, x and y.
    pub(crate) fn points(&self, region: Option<Region>) -> Points {
        let rows = region.map_or(0..self.len(), |region| self.rows_in(region));
        let mut points = Points::default();
        for (row, x, y) in self.present().filter(|(row, ..)| rows.contains(row)) {
            points.rows.push(row);
            points.x.push(x);
            points.y.push(y);
        }
        points
    }
}

/// Cells that are not missing, without the gaps between them.
#[derive(Debug, Default)]
pub(crate) struct Points {
    pub rows: Vec<usize>,
    pub x: Vec<f64>,
    pub y: Vec<f64>,
}

impl Points {
    /// The mean distance between neighbours; 1 for fewer than two points.
    pub fn spacing(&self) -> f64 {
        match (self.x.first(), self.x.last()) {
            (Some(first), Some(last)) if last > first => (last - first) / (self.x.len() - 1) as f64,
            _ => 1.0,
        }
    }
}

/// A region of x, both ends included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    from: f64,
    to: f64,
}

impl Region {
    /// The region between `from` and `to`. Refused: an end that is not finite, ends that do not rise.
    pub fn new(from: f64, to: f64) -> Result<Self, CurveError> {
        setting("the start of a region", from, from.is_finite(), "finite")?;
        setting("the end of a region", to, to.is_finite() && to > from, "finite and past its start")?;
        Ok(Self { from, to })
    }

    /// Where it starts.
    pub fn from(&self) -> f64 {
        self.from
    }

    /// Where it ends.
    pub fn to(&self) -> f64 {
        self.to
    }

    /// Whether `x` lies in it.
    pub fn contains(&self, x: f64) -> bool {
        self.from <= x && x <= self.to
    }
}

/// What a step took from each row: `before - after`, NaN where the cell is missing.
pub(crate) fn taken(before: &[f64], after: &[f64]) -> Vec<f64> {
    before.iter().zip(after).map(|(before, after)| before - after).collect()
}
