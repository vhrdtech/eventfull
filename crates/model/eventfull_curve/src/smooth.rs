//! Smoothing by a polynomial over a moving window (Savitzky and Golay 1964), and its derivatives.
//!
//! The polynomial is fitted to the real x of the window's points, so uneven points are smoothed right and evenly spaced
//! ones get the coefficients of the usual tables. Near the ends the window stays inside the curve and the polynomial is
//! read off its middle. A missing cell counts for nothing and stays missing. The time goes with points x window.

use alloc::vec::Vec;

use crate::curve::taken;
use crate::error::{at_least, setting};
use crate::linalg::Qr;
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError};

/// The widest window in rows.
pub const WINDOW_MAX: usize = 1001;

/// The highest degree of the polynomial.
pub const SMOOTH_DEGREE_MAX: usize = 8;

/// How a curve is smoothed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmoothSettings {
    window: usize,
    degree: usize,
    derivative: usize,
}

impl SmoothSettings {
    /// A `window` of rows, odd and at most [WINDOW_MAX], and a polynomial of `degree`, below the window and at most
    /// [SMOOTH_DEGREE_MAX].
    ///
    /// A band keeps its height where the window is no wider than the band at half its height, with degree 2 or 3.
    pub fn new(window: usize, degree: usize) -> Result<Self, CurveError> {
        let odd = !window.is_multiple_of(2) && window <= WINDOW_MAX;
        setting("the window", window as f64, odd, "an odd number of rows, at most 1001")?;
        let fits = degree < window && degree <= SMOOTH_DEGREE_MAX;
        setting("the degree", degree as f64, fits, "less than the window and at most 8")?;
        Ok(Self { window, degree, derivative: 0 })
    }

    /// Gives the derivative of this order by x instead of the value; at most the degree.
    pub fn derivative(self, order: usize) -> Result<Self, CurveError> {
        setting("the order of the derivative", order as f64, order <= self.degree, "at most the degree")?;
        Ok(Self { derivative: order, ..self })
    }

    /// The window in rows.
    pub fn window(&self) -> usize {
        self.window
    }
}

/// A curve smoothed, or its derivative.
#[derive(Debug, Clone, PartialEq)]
pub struct Smoothed {
    /// The smooth curve, or its derivative. NaN where the cell is missing, or too few of its window are there.
    pub y: Vec<f64>,
    /// What smoothing took away: the curve less the smooth curve, also where a derivative was asked for.
    pub removed: Vec<f64>,
}

/// Smooths a curve, or gives a derivative of the smooth curve.
///
/// The errors of a fit to a smoothed curve come out too small: its neighbouring points are no longer independent.
///
/// ```
/// use eventfull_curve::{Curve, SmoothSettings, smooth};
///
/// let x = [0.0, 1.0, 3.0, 4.0, 7.0, 8.0];
/// let y: Vec<f64> = x.iter().map(|x| x * x).collect();
/// let slope = smooth(&Curve::new(&x, &y)?, &SmoothSettings::new(5, 2)?.derivative(1)?)?;
/// assert!((slope.y[3] - 8.0).abs() < 1e-9);
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
pub fn smooth(curve: &Curve<'_>, settings: &SmoothSettings) -> Result<Smoothed, CurveError> {
    in_one_go(async |mut pacer| rows(curve, settings, &mut pacer).await)
}

/// [smooth] in short turns.
pub fn smooth_in_turns(curve: &Curve<'_>, settings: &SmoothSettings) -> Run<Smoothed> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), *settings);
    Run::new(|mut pacer| async move { rows(&Curve::new(&x, &y)?, &settings, &mut pacer).await })
}

/// Smooths row by row.
pub(crate) async fn rows(curve: &Curve<'_>, settings: &SmoothSettings, pacer: &mut Pacer) -> Result<Smoothed, CurveError> {
    at_least("points", curve.len(), settings.window)?;
    let (mut value, mut asked) = (Vec::with_capacity(curve.len()), Vec::with_capacity(curve.len()));
    // Each power of x less those before it.
    let work = settings.window * 4 * (settings.degree + 1) * (settings.degree + 2);
    for (row, (x, y)) in curve.x().iter().zip(curve.y()).enumerate() {
        pacer.reach(row as f64 / curve.len() as f64);
        pacer.spend(work).await;
        let read = if y.is_nan() { None } else { at_row(curve, settings, row, *x) };
        let (smooth, derivative) = read.unwrap_or((f64::NAN, f64::NAN));
        value.push(smooth);
        asked.push(derivative);
    }
    Ok(Smoothed { removed: taken(curve.y(), &value), y: asked })
}

/// The value and the derivative asked for at `row`; None where its window holds too few points.
fn at_row(curve: &Curve<'_>, settings: &SmoothSettings, row: usize, at: f64) -> Option<(f64, f64)> {
    let start = row.saturating_sub(settings.window / 2).min(curve.len() - settings.window);
    let window = start..start + settings.window;
    let (all_x, all_y) = (curve.x().get(window.clone())?, curve.y().get(window)?);
    let reach = (at - all_x.first()?).max(all_x.last()? - at);
    let reach = if reach > 0.0 { reach } else { 1.0 };
    let (x, y): (Vec<f64>, Vec<f64>) = all_x.iter().zip(all_y).filter(|(_, y)| !y.is_nan()).map(|(x, y)| ((x - at) / reach, *y)).unzip();
    if x.len() <= settings.degree {
        return None;
    }
    let mut columns = Vec::with_capacity(settings.degree + 1);
    let mut power = alloc::vec![1.0; x.len()];
    for _ in 0..=settings.degree {
        columns.push(power.clone());
        power.iter_mut().zip(&x).for_each(|(power, x)| *power *= x);
    }
    let coefficients = Qr::new(columns)?.solve(&y);
    // The derivative of order d at the middle is d! times the coefficient of t^d, over the scale of t to the d.
    let scale = (1..=settings.derivative).fold(1.0, |scale, order| scale * order as f64 / reach);
    Some((*coefficients.first()?, coefficients.get(settings.derivative)? * scale))
}
