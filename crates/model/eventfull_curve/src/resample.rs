//! Resampling: a curve read at other places of x.

use alloc::vec::Vec;

use crate::curve::taken;
use crate::error::{at_least, at_most, setting};
use crate::{Curve, CurveError, POINTS_MAX};

/// How a curve is read between two points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Between {
    /// On the straight line between them.
    #[default]
    Straight,
    /// On a cubic without overshoot (Fritsch and Butland 1984), which keeps the round top of a band.
    Cubic,
}

/// The places a curve is read at.
#[derive(Debug, Clone, PartialEq)]
pub struct ResampleSettings {
    places: Places,
    between: Between,
}

#[derive(Debug, Clone, PartialEq)]
enum Places {
    Every(f64),
    At(Vec<f64>),
}

impl ResampleSettings {
    /// Every `step` of x from the first point on, as far as the last one.
    pub fn every(step: f64) -> Result<Self, CurveError> {
        setting("the step", step, step.is_finite() && step > 0.0, "more than 0")?;
        Ok(Self { places: Places::Every(step), between: Between::Straight })
    }

    /// The places `x`, such as those of another curve. Refused: more than [POINTS_MAX], or places that do not rise.
    pub fn at(x: &[f64]) -> Result<Self, CurveError> {
        Curve::new(x, x)?;
        Ok(Self { places: Places::At(x.to_vec()), between: Between::Straight })
    }

    /// How to read between two points.
    pub fn between(self, between: Between) -> Self {
        Self { between, ..self }
    }
}

/// A curve read at other places.
#[derive(Debug, Clone, PartialEq)]
pub struct Resampled {
    /// The places.
    pub x: Vec<f64>,
    /// The curve there. NaN beyond its ends and beside a missing cell.
    pub y: Vec<f64>,
    /// What was lost, a number per row of the curve before: it less the new curve, read back on straight lines. NaN
    /// where the new curve does not reach.
    pub removed: Vec<f64>,
}

/// Reads a curve at other places.
///
/// It reads between two points only where both are there, never beyond the ends. Nothing is averaged: smooth first where
/// the new places are farther apart than the old. Neighbouring points of the result share the noise of the same old
/// points, so the errors of a fit to it come out too small.
pub fn resample(curve: &Curve<'_>, settings: &ResampleSettings) -> Result<Resampled, CurveError> {
    at_least("points", curve.len(), 2)?;
    let x = match &settings.places {
        Places::At(x) => x.clone(),
        Places::Every(step) => every(curve.x(), *step)?,
    };
    let y = match settings.between {
        Between::Straight => read(curve, &x, straight),
        Between::Cubic => {
            let slopes = slopes(curve);
            read(curve, &x, |pair, row, at| cubic(pair, slopes.get(row..row + 2), at))
        }
    };
    let back = read(&Curve::new(&x, &y)?, curve.x(), straight);
    Ok(Resampled { removed: taken(curve.y(), &back), x, y })
}

fn every(x: &[f64], step: f64) -> Result<Vec<f64>, CurveError> {
    let (first, last) = (x.first().copied().unwrap_or(0.0), x.last().copied().unwrap_or(0.0));
    // A hair of a step for the last digits, so that a step that divides the range reaches its end.
    let steps = libm::floor((last - first) / step + 1e-9);
    at_most("points", (steps as usize).saturating_add(1), POINTS_MAX)?;
    Ok((0..=steps as usize).map(|i| (first + i as f64 * step).min(last)).collect())
}

/// Two neighbouring points, x and y each.
type Pair = [(f64, f64); 2];

/// The curve at each of `places`; `between` reads between two points, the first of them at the row it is given.
fn read(curve: &Curve<'_>, places: &[f64], between: impl Fn(Pair, usize, f64) -> f64) -> Vec<f64> {
    let point = |row: usize| Some((*curve.x().get(row)?, *curve.y().get(row)?));
    let mut next = 0;
    places
        .iter()
        .map(|at| {
            while curve.x().get(next).is_some_and(|x| x < at) {
                next += 1;
            }
            match (next.checked_sub(1).and_then(point), point(next)) {
                (_, Some((x, y))) if x <= *at => y,
                (Some(before), Some(after)) => between([before, after], next - 1, *at),
                _ => f64::NAN,
            }
        })
        .collect()
}

fn straight([(x0, y0), (x1, y1)]: Pair, _: usize, at: f64) -> f64 {
    let share = (at - x0) / (x1 - x0);
    y0 * (1.0 - share) + y1 * share
}

fn cubic(pair: Pair, slopes: Option<&[f64]>, at: f64) -> f64 {
    let Some(&[before, after]) = slopes else { return f64::NAN };
    let [(x0, y0), (x1, y1)] = pair;
    let width = x1 - x0;
    let t = (at - x0) / width;
    let rest = 1.0 - t;
    y0 * (1.0 + 2.0 * t) * rest * rest + y1 * t * t * (3.0 - 2.0 * t) + width * t * rest * (before * rest - after * t)
}

/// The slope of the cubic at each row: 0 at a top or a bottom, so it never overshoots. NaN at a missing cell.
fn slopes(curve: &Curve<'_>) -> Vec<f64> {
    let step = |row: usize| {
        let (x0, y0) = (*curve.x().get(row)?, *curve.y().get(row)?);
        let (x1, y1) = (*curve.x().get(row + 1)?, *curve.y().get(row + 1)?);
        (!y0.is_nan() && !y1.is_nan()).then(|| (x1 - x0, (y1 - y0) / (x1 - x0)))
    };
    (0..curve.len())
        .map(|row| {
            let (before, after) = (row.checked_sub(1).and_then(step), step(row));
            match (before, after) {
                (Some(before), Some(after)) => inner_slope(before, after),
                (Some(near), None) => end_slope(near, row.checked_sub(2).and_then(step)),
                (None, Some(near)) => end_slope(near, step(row + 1)),
                (None, None) => f64::NAN,
            }
        })
        .collect()
}

/// The harmonic mean of the slopes on both sides, weighed by the widths.
fn inner_slope((h0, s0): (f64, f64), (h1, s1): (f64, f64)) -> f64 {
    if s0 * s1 <= 0.0 {
        return 0.0;
    }
    let (w0, w1) = (2.0 * h1 + h0, h1 + 2.0 * h0);
    (w0 + w1) / (w0 / s0 + w1 / s1)
}

/// The slope at an end, from the parabola through three points, held where it would overshoot.
fn end_slope((h0, s0): (f64, f64), beyond: Option<(f64, f64)>) -> f64 {
    let Some((h1, s1)) = beyond else { return s0 };
    let slope = ((2.0 * h0 + h1) * s0 - h0 * s1) / (h0 + h1);
    if slope * s0 <= 0.0 {
        0.0
    } else if s0 * s1 <= 0.0 && slope.abs() > 3.0 * s0.abs() {
        3.0 * s0
    } else {
        slope
    }
}
