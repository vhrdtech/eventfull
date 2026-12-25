//! Normalising a curve, the area under it, and cutting a region out of it.

use alloc::vec::Vec;
use core::ops::Range;

use crate::error::at_least;
use crate::{Curve, CurveError, Region};

/// What a curve is divided by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NormaliseTo {
    /// The greatest value of the whole curve.
    Largest,
    /// The greatest value of a region, such as one band.
    Height(Region),
    /// The area of a region ([area]).
    Area(Region),
}

/// A curve divided by its height or an area.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalised {
    /// The curve over [Self::divisor].
    pub y: Vec<f64>,
    /// What every value was divided by, in the unit of y, or of x times y for an area.
    pub divisor: f64,
}

/// Divides a curve so that a height or an area becomes 1.
///
/// Take the baseline away first: height and area count from 0. Refused where that number is 0 or negative.
pub fn normalise(curve: &Curve<'_>, to: NormaliseTo) -> Result<Normalised, CurveError> {
    let divisor = match to {
        NormaliseTo::Largest => largest(curve, None)?,
        NormaliseTo::Height(region) => largest(curve, Some(region))?,
        NormaliseTo::Area(region) => area(curve, region)?,
    };
    if !divisor.is_normal() || divisor < 0.0 {
        return Err(CurveError::Divisor(divisor));
    }
    Ok(Normalised { y: curve.y().iter().map(|y| y / divisor).collect(), divisor })
}

fn largest(curve: &Curve<'_>, region: Option<Region>) -> Result<f64, CurveError> {
    let points = curve.points(region);
    at_least("points in the region", points.y.len(), 1)?;
    Ok(points.y.iter().copied().fold(f64::NEG_INFINITY, f64::max))
}

/// The area between a curve and 0 over the points of `region`, by straight lines between neighbours.
///
/// It reaches from the first point in the region to the last. A line also crosses a missing cell.
pub fn area(curve: &Curve<'_>, region: Region) -> Result<f64, CurveError> {
    let points = curve.points(Some(region));
    at_least("points in the region", points.x.len(), 2)?;
    let strips = points.x.windows(2).zip(points.y.windows(2)).map(|(x, y)| match (x, y) {
        ([x0, x1], [y0, y1]) => (x1 - x0) * f64::midpoint(*y0, *y1),
        _ => 0.0,
    });
    Ok(strips.sum())
}

/// The part of a curve in a region.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    /// Its x.
    pub x: Vec<f64>,
    /// Its y.
    pub y: Vec<f64>,
    /// The rows it had in the whole curve; those before and after were taken away.
    pub rows: Range<usize>,
}

/// Keeps the rows of a curve in `region`. Refused where there are none.
pub fn cut(curve: &Curve<'_>, region: Region) -> Result<Cut, CurveError> {
    let rows = curve.rows_in(region);
    at_least("points in the region", rows.len(), 1)?;
    let keep = |column: &[f64]| column.get(rows.clone()).unwrap_or_default().to_vec();
    Ok(Cut { x: keep(curve.x()), y: keep(curve.y()), rows })
}
