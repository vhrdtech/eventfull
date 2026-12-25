//! The baseline of a curve: the smooth course its bands stand on, found and taken away.
//!
//! # Methods
//!
//! - Asymmetric least squares (`asls`, Eilers and Boelens 2005) and its reweighted form (`arpls`, Baek and others 2015):
//!   the smoothest curve near the data, points above it counting little. The stiffness says how smooth: a curve
//!   with twice the points over the same bend needs 16 times as much. arpls takes its weights from the scatter below the baseline and
//!   needs no asymmetry.
//! - A polynomial, through all points or below the bands (Lieber and Mahadevan-Jansen 2003): what lies above the
//!   polynomial is cut to it and the fit repeated.
//!
//! Points that are uneven in x are held by divided differences, so a straight line is free of cost on them too. The
//! solver takes time in proportion to the points.

use alloc::vec::Vec;

use crate::curve::Points;
use crate::error::{at_least, at_most, setting};
use crate::linalg::Curvature;
use crate::polynomial::Span;
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError, Region};

/// The most regions left out of one baseline.
pub const MASKS_MAX: usize = 256;

/// The most rounds of a baseline.
pub const BASELINE_ITERATIONS_MAX: usize = 1000;

/// The highest degree of a polynomial baseline.
pub const BASELINE_DEGREE_MAX: usize = 12;

/// The greatest stiffness. It goes with the fourth power of the points per bend, so long curves need great ones.
pub const STIFFNESS_MAX: f64 = 1e18;

/// The way a baseline is found.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum BaselineMethod {
    /// Asymmetric least squares.
    Asls {
        /// How much a bend costs.
        stiffness: f64,
        /// The weight of a point above the baseline; one below has 1 less this.
        asymmetry: f64,
    },
    /// Asymmetrically reweighted penalised least squares.
    Arpls {
        /// How much a bend costs.
        stiffness: f64,
    },
    /// A polynomial through all points that are not masked.
    Polynomial {
        /// Its degree.
        degree: usize,
    },
    /// A polynomial below the bands.
    PolynomialUnder {
        /// Its degree.
        degree: usize,
    },
}

/// How a baseline is found.
///
/// ```
/// use eventfull_curve::{BaselineSettings, Region};
///
/// let settings = BaselineSettings::arpls(1e6)?.without(Region::new(1200.0, 1700.0)?)?;
/// assert!(BaselineSettings::asls(-1.0, 0.01).is_err());
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BaselineSettings {
    method: BaselineMethod,
    iterations_max: usize,
    tolerance: f64,
    masks: Vec<Region>,
}

impl BaselineSettings {
    /// Asymmetric least squares: `stiffness` above 0, often 1e4 to 1e8; `asymmetry` between 0 and 0.5, often 0.001 to
    /// 0.05.
    pub fn asls(stiffness: f64, asymmetry: f64) -> Result<Self, CurveError> {
        setting("asymmetry", asymmetry, asymmetry > 0.0 && asymmetry < 0.5, "between 0 and 0.5")?;
        Ok(Self::new(BaselineMethod::Asls { stiffness: stiff(stiffness)?, asymmetry }, 50))
    }

    /// Asymmetrically reweighted penalised least squares: `stiffness` above 0, often 1e4 to 1e8.
    pub fn arpls(stiffness: f64) -> Result<Self, CurveError> {
        Ok(Self::new(BaselineMethod::Arpls { stiffness: stiff(stiffness)? }, 50))
    }

    /// A polynomial through all points that are not masked, its degree at most [BASELINE_DEGREE_MAX].
    pub fn polynomial(degree: usize) -> Result<Self, CurveError> {
        at_most("degrees", degree, BASELINE_DEGREE_MAX)?;
        Ok(Self::new(BaselineMethod::Polynomial { degree }, 1))
    }

    /// A polynomial below the bands, its degree at most [BASELINE_DEGREE_MAX].
    pub fn polynomial_under(degree: usize) -> Result<Self, CurveError> {
        at_most("degrees", degree, BASELINE_DEGREE_MAX)?;
        Ok(Self::new(BaselineMethod::PolynomialUnder { degree }, 250))
    }

    fn new(method: BaselineMethod, iterations_max: usize) -> Self {
        Self { method, iterations_max, tolerance: 1e-3, masks: Vec::new() }
    }

    /// Leaves `region` out, such as one with bands: the baseline runs on beneath it without its points. At most
    /// [MASKS_MAX] regions.
    pub fn without(mut self, region: Region) -> Result<Self, CurveError> {
        at_most("masked regions", self.masks.len() + 1, MASKS_MAX)?;
        self.masks.push(region);
        Ok(self)
    }

    /// The most rounds, 1 to [BASELINE_ITERATIONS_MAX].
    pub fn iterations_max(self, rounds: usize) -> Result<Self, CurveError> {
        at_least("rounds", rounds, 1)?;
        at_most("rounds", rounds, BASELINE_ITERATIONS_MAX)?;
        Ok(Self { iterations_max: rounds, ..self })
    }

    /// The change from round to round, as a share, that ends the search: 0 to 1, 0.001 unless set.
    pub fn tolerance(self, share: f64) -> Result<Self, CurveError> {
        setting("tolerance", share, share > 0.0 && share < 1.0, "between 0 and 1")?;
        Ok(Self { tolerance: share, ..self })
    }

    /// The method and its settings.
    pub fn method(&self) -> BaselineMethod {
        self.method
    }

    /// The regions left out.
    pub fn masks(&self) -> &[Region] {
        &self.masks
    }
}

fn stiff(stiffness: f64) -> Result<f64, CurveError> {
    setting(
        "stiffness",
        stiffness,
        stiffness > 0.0 && stiffness <= STIFFNESS_MAX,
        "more than 0 and at most 1e18",
    )
}

/// A curve without its baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct Unbased {
    /// The curve less its baseline.
    pub y: Vec<f64>,
    /// The baseline that was taken away, at every row, also where y is missing or masked.
    pub removed: Vec<f64>,
    /// The rounds it took.
    pub iterations: usize,
    /// Whether the last round changed less than the tolerance. False: read the baseline with care, or allow more rounds.
    pub converged: bool,
}

/// Finds the baseline of a curve and takes it away.
pub fn remove_baseline(curve: &Curve<'_>, settings: &BaselineSettings) -> Result<Unbased, CurveError> {
    in_one_go(|pacer| baseline(curve, settings, pacer))
}

/// [remove_baseline] in short turns.
pub fn remove_baseline_in_turns(curve: &Curve<'_>, settings: &BaselineSettings) -> Run<Unbased> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), settings.clone());
    Run::new(|pacer| async move { baseline(&Curve::new(&x, &y)?, &settings, pacer).await })
}

async fn baseline(curve: &Curve<'_>, settings: &BaselineSettings, mut pacer: Pacer) -> Result<Unbased, CurveError> {
    let pacer = &mut pacer;
    let masked = |x: f64| settings.masks.iter().any(|mask| mask.contains(x));
    let found = match settings.method {
        BaselineMethod::Asls { stiffness, asymmetry } => {
            let weigh = |rest: &[Option<f64>]| Some(rest.iter().map(|rest| asls_weight(*rest, asymmetry)).collect());
            penalised(curve, stiffness, settings, masked, weigh, pacer).await?
        }
        BaselineMethod::Arpls { stiffness } => penalised(curve, stiffness, settings, masked, arpls_weights, pacer).await?,
        BaselineMethod::Polynomial { degree } => polynomial(curve, degree, false, settings, masked, pacer).await?,
        BaselineMethod::PolynomialUnder { degree } => polynomial(curve, degree, true, settings, masked, pacer).await?,
    };
    Ok(Unbased {
        y: curve.y().iter().zip(&found.baseline).map(|(y, baseline)| y - baseline).collect(),
        removed: found.baseline,
        iterations: found.iterations,
        converged: found.converged,
    })
}

/// The operations of a penalised round for each point, roughly.
const SMOOTH_WORK: usize = 128;

struct Found {
    baseline: Vec<f64>,
    iterations: usize,
    converged: bool,
}

/// The penalised baseline, its weights made new from what is left above and below it. A cell that does not count has
/// no weight; `weigh` gives None where it can't go on.
async fn penalised(
    curve: &Curve<'_>,
    stiffness: f64,
    settings: &BaselineSettings,
    masked: impl Fn(f64) -> bool,
    weigh: impl Fn(&[Option<f64>]) -> Option<Vec<f64>>,
    pacer: &mut Pacer,
) -> Result<Found, CurveError> {
    let counts: Vec<bool> = curve.x().iter().zip(curve.y()).map(|(x, y)| !y.is_nan() && !masked(*x)).collect();
    at_least("points outside the masked regions", counts.iter().filter(|c| **c).count(), 3)?;
    let curvature = Curvature::new(curve.x(), stiffness);
    let mut weights: Vec<f64> = counts.iter().map(|c| f64::from(u8::from(*c))).collect();
    let mut iterations = 0;
    loop {
        pacer.reach(iterations as f64 / settings.iterations_max as f64);
        pacer.spend(curve.len() * SMOOTH_WORK).await;
        let baseline = curvature.smooth(curve.y(), &weights).ok_or(CurveError::Undetermined("the baseline"))?;
        iterations += 1;
        let rest: Vec<Option<f64>> = curve
            .y()
            .iter()
            .zip(&baseline)
            .zip(&counts)
            .map(|((y, baseline), counts)| counts.then_some(y - baseline))
            .collect();
        let Some(next) = weigh(&rest) else {
            return Ok(Found { baseline, iterations, converged: false });
        };
        let converged = change(&weights, &next) < settings.tolerance;
        if converged || iterations >= settings.iterations_max {
            return Ok(Found { baseline, iterations, converged });
        }
        weights = next;
    }
}

fn asls_weight(rest: Option<f64>, asymmetry: f64) -> f64 {
    match rest {
        None => 0.0,
        Some(rest) if rest > 0.0 => asymmetry,
        Some(_) => 1.0 - asymmetry,
    }
}

/// The weights of arpls: a logistic step a little above the scatter of the points below the baseline.
fn arpls_weights(rest: &[Option<f64>]) -> Option<Vec<f64>> {
    let below: Vec<f64> = rest.iter().flatten().copied().filter(|rest| *rest < 0.0).collect();
    if below.len() < 2 {
        return None;
    }
    let mean = below.iter().sum::<f64>() / below.len() as f64;
    let spread = libm::sqrt(below.iter().map(|b| (b - mean) * (b - mean)).sum::<f64>() / (below.len() - 1) as f64);
    if spread <= 0.0 {
        return None;
    }
    let weight = |rest: f64| 1.0 / (1.0 + libm::exp(2.0 / spread * (rest - (2.0 * spread - mean))));
    Some(rest.iter().map(|rest| rest.map_or(0.0, weight)).collect())
}

/// How much `next` differs from `last`, as a share of `last`.
fn change(last: &[f64], next: &[f64]) -> f64 {
    let size: f64 = last.iter().map(|a| a * a).sum();
    let off: f64 = last.iter().zip(next).map(|(a, b)| (a - b) * (a - b)).sum();
    libm::sqrt(off) / libm::sqrt(size).max(f64::MIN_POSITIVE)
}

async fn polynomial(
    curve: &Curve<'_>,
    degree: usize,
    under: bool,
    settings: &BaselineSettings,
    masked: impl Fn(f64) -> bool,
    pacer: &mut Pacer,
) -> Result<Found, CurveError> {
    let mut points = Points::default();
    for (row, x, y) in curve.present().filter(|(_, x, _)| !masked(*x)) {
        points.rows.push(row);
        points.x.push(x);
        points.y.push(y);
    }
    at_least("points outside the masked regions", points.x.len(), degree + 1)?;
    let span = Span::of(curve.x());
    let factors = span.factor(&points.x, degree).ok_or(CurveError::Undetermined("the polynomial"))?;
    let mut coefficients = factors.solve(&points.y);
    let (mut iterations, mut converged) = (1, !under);
    while !converged && iterations < settings.iterations_max {
        pacer.reach(iterations as f64 / settings.iterations_max as f64);
        pacer.spend(points.x.len() * 16 * (degree + 1)).await;
        let before = span.at(&points.x, &coefficients);
        points.y.iter_mut().zip(&before).for_each(|(y, before)| *y = y.min(*before));
        coefficients = factors.solve(&points.y);
        converged = change(&before, &span.at(&points.x, &coefficients)) < settings.tolerance;
        iterations += 1;
    }
    Ok(Found {
        baseline: span.at(curve.x(), &coefficients),
        iterations,
        converged,
    })
}
