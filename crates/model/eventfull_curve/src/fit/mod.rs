//! A fit of bands and an optional baseline together, with errors.
//!
//! # How it is done
//!
//! Levenberg-Marquardt with exact slopes and bounds: a parameter at its bound that would go past it is held for that
//! step, all others move on. Heights, centres, widths and the baseline are fitted together, so the errors of each know
//! of the others.
//!
//! # What the errors mean
//!
//! They are standard errors from the covariance at the best point, right where the shapes are the true ones and the
//! noise is independent from point to point. Where no noise is given, it is taken from the residuals of the fit itself.
//! **Data that was smoothed or resampled gives errors that are too small**, as its points are not independent;
//! [Fit::cautions] says so where the residuals show it.

mod solve;

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::curve::Points;
use crate::error::{at_least, at_most, setting};
use crate::linalg::{Qr, dot};
use crate::noise::neighbour_correlation;
use crate::polynomial::Span;
use crate::shape::{Ready, area, full_width, slopes_of};
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Band, Curve, CurveError, Region, Role, Shape};
use solve::{Problem, Solved};

/// The most bands of one fit, and the most a search gives.
pub const BANDS_MAX: usize = 64;

/// The most points of one fit.
pub const FIT_POINTS_MAX: usize = 1 << 17;

/// The most rounds of a fit.
pub const FIT_ITERATIONS_MAX: usize = 10_000;

/// The highest degree of a baseline fitted with the bands.
pub const FIT_BASELINE_DEGREE_MAX: usize = 8;

/// Residuals whose neighbours correlate more than this are not independent.
const CORRELATED: f64 = 0.2;

/// What is fitted and for how long.
#[derive(Debug, Clone, PartialEq)]
pub struct FitSettings {
    bands: Vec<Band>,
    baseline: Option<usize>,
    region: Option<Region>,
    iterations_max: usize,
}

impl FitSettings {
    /// A fit of `bands`, 1 to [BANDS_MAX], without a baseline, to the whole curve, in at most 200 rounds.
    pub fn new(bands: Vec<Band>) -> Result<Self, CurveError> {
        at_least("bands", bands.len(), 1)?;
        at_most("bands", bands.len(), BANDS_MAX)?;
        Ok(Self { bands, baseline: None, region: None, iterations_max: 200 })
    }

    /// Fits a polynomial baseline with the bands: 0 a constant, 1 a line, at most [FIT_BASELINE_DEGREE_MAX].
    pub fn baseline(self, degree: usize) -> Result<Self, CurveError> {
        at_most("degrees of the baseline", degree, FIT_BASELINE_DEGREE_MAX)?;
        Ok(Self { baseline: Some(degree), ..self })
    }

    /// Fits only the points in `region`.
    pub fn region(self, region: Region) -> Self {
        Self { region: Some(region), ..self }
    }

    /// The most rounds, 1 to [FIT_ITERATIONS_MAX].
    pub fn iterations_max(self, rounds: usize) -> Result<Self, CurveError> {
        at_least("rounds", rounds, 1)?;
        at_most("rounds", rounds, FIT_ITERATIONS_MAX)?;
        Ok(Self { iterations_max: rounds, ..self })
    }
}

/// The standard deviation of the noise of y.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Noise<'a> {
    /// Not known: taken from the residuals, the same for every point.
    FromResiduals,
    /// The same for every point.
    Same(f64),
    /// One per row of the curve; that of a missing cell or outside the region is not read.
    PerRow(&'a [f64]),
}

/// How a fit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// No step makes the residuals smaller: the parameters are the best near their start.
    Converged,
    /// The rounds ran out while the residuals still fell. The parameters are the best so far, not the answer.
    RoundsRanOut,
    /// No step helped, yet the slope is not flat, as numbers of very different size can cause. Not the answer.
    Stalled,
}

/// A bound that a parameter stands at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// The least value allowed.
    Least,
    /// The greatest value allowed.
    Most,
}

/// A number with its standard error.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Estimate {
    /// The number.
    pub value: f64,
    /// Its standard error. None where the fit gives none: it did not converge, the points do not determine it, or it
    /// was held, stands at a bound, or changes nothing: the place and the width of a band of height 0.
    pub error: Option<f64>,
}

/// A fitted parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fitted {
    /// What it is.
    pub role: Role,
    /// Its value and error.
    pub estimate: Estimate,
    /// The bound it stands at. The best value may lie past it, and the errors of all others hold only for it staying
    /// there.
    pub bound: Option<Bound>,
    /// Whether it was held at its start.
    pub held: bool,
}

/// A fitted band.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedBand {
    /// Its shape.
    pub shape: Shape,
    /// Its parameters in the order of [Shape::roles].
    pub parameters: Vec<Fitted>,
    /// The area under the whole band, also where it reaches past the fitted points.
    pub area: Estimate,
    /// Its full width at half its height.
    pub full_width: Estimate,
}

impl FittedBand {
    /// The parameter with this role; None where the shape has none.
    pub fn get(&self, role: Role) -> Option<Estimate> {
        self.parameters.iter().find(|p| p.role == role).map(|p| p.estimate)
    }

    fn values(&self) -> Vec<f64> {
        self.parameters.iter().map(|p| p.estimate.value).collect()
    }

    /// The band at each `x`, without the baseline.
    pub fn at(&self, x: &[f64]) -> Vec<f64> {
        let ready = Ready::new(self.shape, &self.values());
        x.iter().map(|x| ready.read(*x, &mut [])).collect()
    }
}

/// Where the noise behind the errors came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoiseUsed {
    /// The caller gave it.
    Given,
    /// The scatter of the residuals, this standard deviation. It counts the misfit of the shapes as noise too.
    FromResiduals(f64),
}

/// What to know before the errors of a fit are trusted. Its text is for a person.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Caution {
    /// The noise was taken from the data.
    NoiseFromData,
    /// Neighbouring residuals move together, by this correlation: the data was smoothed or resampled, or the shapes do
    /// not fit it.
    PointsNotIndependent(f64),
    /// A parameter stands at a bound.
    AtBound,
    /// The points do not determine every parameter, so there are no errors.
    Undetermined,
    /// The fit did not converge, so there are no errors.
    NotConverged,
}

impl fmt::Display for Caution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoiseFromData => f.write_str(
                "The noise was taken from the scatter of the data about the fit. If the data was smoothed or resampled, the errors are too small.",
            ),
            Self::PointsNotIndependent(correlation) => write!(
                f,
                "Neighbouring residuals move together (correlation {correlation:.2}): the data was smoothed or resampled, or the shapes do not fit it. The errors are too small."
            ),
            Self::AtBound => f.write_str("A parameter stands at its bound. It has no error, and the other errors hold only for that value."),
            Self::Undetermined => f.write_str("The points do not determine every parameter, so there are no errors."),
            Self::NotConverged => f.write_str("The fit did not converge: its numbers are no answer, and there are no errors."),
        }
    }
}

/// A fit of bands to a curve.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    /// How it ended. Read it first.
    pub outcome: Outcome,
    /// The rounds it took.
    pub iterations: usize,
    /// The bands in the order they were given.
    pub bands: Vec<FittedBand>,
    /// The factors of the baseline, empty where none was fitted.
    pub baseline: Vec<Fitted>,
    /// The fitted curve per row of the curve: bands and baseline. NaN outside the region.
    pub fitted: Vec<f64>,
    /// The fitted baseline per row, 0 where none was fitted, NaN outside the region.
    pub baseline_curve: Vec<f64>,
    /// The curve less the fitted one, NaN where a cell is missing or outside the region.
    pub residuals: Vec<f64>,
    /// The points fitted, less the parameters that were free.
    pub freedom: usize,
    /// The sum of the squared residuals, each over its noise, per degree of freedom. About 1 for a good fit with the
    /// true noise; in the unit of y squared where no noise was given.
    pub chi_squared_reduced: f64,
    /// Where the noise behind the errors came from.
    pub noise: NoiseUsed,
    /// What to know before the errors are trusted.
    pub cautions: Vec<Caution>,
    /// The covariance of all parameters, bands first, row by row; 0 for one without an error. Empty without errors.
    covariance: Vec<f64>,
}

impl Fit {
    /// The parameters of all bands in order, then those of the baseline.
    pub fn parameters(&self) -> impl Iterator<Item = &Fitted> {
        self.bands.iter().flat_map(|band| &band.parameters).chain(&self.baseline)
    }

    /// The covariance of two parameters by their places in [Self::parameters]; None where one has no error.
    pub fn covariance(&self, a: usize, b: usize) -> Option<f64> {
        let has_error = |at: usize| self.parameters().nth(at).is_some_and(|p| p.estimate.error.is_some());
        if !has_error(a) || !has_error(b) {
            return None;
        }
        self.covariance.get(a * self.parameters().count() + b).copied()
    }

    /// The correlation of two parameters, -1 to 1, by their places in [Self::parameters]; None where one has no error.
    /// Near -1 or 1 the points hardly tell the two apart.
    pub fn correlation(&self, a: usize, b: usize) -> Option<f64> {
        let (aa, bb) = (self.covariance(a, a)?, self.covariance(b, b)?);
        Some((self.covariance(a, b)? / libm::sqrt(aa * bb)).clamp(-1.0, 1.0))
    }

    /// The height of band `a` over that of band `b`, by their places in [Self::bands].
    ///
    /// Its error knows how the two correlate. None where a band is not there or the height of `b` is 0.
    pub fn height_ratio(&self, a: usize, b: usize) -> Option<Estimate> {
        self.ratio(a, b, height)
    }

    /// The area of band `a` over that of band `b`, as [Self::height_ratio].
    pub fn area_ratio(&self, a: usize, b: usize) -> Option<Estimate> {
        self.ratio(a, b, area)
    }

    /// The correlation of the heights of the bands `a` and `b`, -1 to 1, by their places in [Self::bands].
    ///
    /// With the errors of both heights it gives their covariance, and so the error of any figure made of the two. None
    /// where a band is not there or its height has no error: held, at a bound, or of a fit without a covariance.
    pub fn height_correlation(&self, a: usize, b: usize) -> Option<f64> {
        self.figure_correlation(a, b, height)
    }

    /// The correlation of the areas of the bands `a` and `b`, as [Self::height_correlation].
    ///
    /// The error of a ratio of areas `A / B` taken from it is that of [Self::area_ratio]: the square root of
    /// `(sA / A)² + (sB / B)² - 2 r (sA / A) (sB / B)`, times `|A / B|`.
    pub fn area_correlation(&self, a: usize, b: usize) -> Option<f64> {
        self.figure_correlation(a, b, area)
    }

    fn figure_correlation(&self, a: usize, b: usize, figure: Figure) -> Option<f64> {
        let slopes = |at: usize| {
            let band = self.bands.get(at)?;
            Some(Slopes::of_band(figure, band.shape, &band.values(), self.place(at)))
        };
        let (a, b) = (slopes(a)?, slopes(b)?);
        let count = self.parameters().count();
        let errors = spread(&self.covariance, count, &a)? * spread(&self.covariance, count, &b)?;
        let correlation = joint(&self.covariance, count, &a, &b) / errors;
        correlation.is_finite().then(|| correlation.clamp(-1.0, 1.0))
    }

    fn ratio(&self, a: usize, b: usize, figure: Figure) -> Option<Estimate> {
        let (top, bottom) = (self.bands.get(a)?, self.bands.get(b)?);
        let (top_value, bottom_value) = (figure(top.shape, &top.values()), figure(bottom.shape, &bottom.values()));
        if bottom_value.abs() <= 0.0 {
            return None;
        }
        let value = top_value / bottom_value;
        let mut slopes = vec![0.0; self.parameters().count()];
        for (at, band, factor) in [(a, top, 1.0 / bottom_value), (b, bottom, -value / bottom_value)] {
            let own = Slopes::of_band(figure, band.shape, &band.values(), self.place(at));
            for (slope, own) in slopes.iter_mut().skip(own.place).zip(own.along) {
                *slope += factor * own;
            }
        }
        let (count, slopes) = (slopes.len(), Slopes { place: 0, along: slopes });
        Some(Estimate { value, error: spread(&self.covariance, count, &slopes) })
    }

    /// The place of a band's first parameter.
    fn place(&self, band: usize) -> usize {
        self.bands.iter().take(band).map(|band| band.parameters.len()).sum()
    }
}

/// A number that follows from the parameters of one band.
type Figure = fn(Shape, &[f64]) -> f64;

/// The height of a band, its first parameter in every shape.
fn height(_: Shape, parameters: &[f64]) -> f64 {
    parameters.first().copied().unwrap_or(0.0)
}

/// The slopes of a figure along the parameters from `place` on. It depends on no other.
struct Slopes {
    place: usize,
    along: Vec<f64>,
}

impl Slopes {
    /// Those of a figure of the band whose first parameter is at `place`.
    fn of_band(figure: Figure, shape: Shape, values: &[f64], place: usize) -> Self {
        Self { place, along: slopes_of(|p| figure(shape, p), values) }
    }
}

/// The covariance of two figures, from that of all `count` parameters.
fn joint(covariance: &[f64], count: usize, a: &Slopes, b: &Slopes) -> f64 {
    let rows = covariance.chunks_exact(count).skip(a.place);
    rows.zip(&a.along)
        .map(|(row, slope)| slope * dot(row.get(b.place..).unwrap_or_default(), &b.along))
        .sum()
}

/// The standard error of a figure.
///
/// None without a covariance, and where the figure depends on no parameter that has an error.
fn spread(covariance: &[f64], count: usize, slopes: &Slopes) -> Option<f64> {
    let variance = joint(covariance, count, slopes, slopes);
    (variance > 0.0).then(|| libm::sqrt(variance))
}

/// Fits bands, and a baseline where asked for, to a curve.
///
/// An answer always comes with its [Outcome]; a fit that did not converge gives its last parameters without errors.
/// Refused are settings that no fit can start from: a start outside its bounds, more parameters than points.
///
/// ```
/// use eventfull_curve::{Band, Curve, FitSettings, Noise, Outcome, Role, fit_bands};
///
/// let x: Vec<f64> = (0..100).map(f64::from).collect();
/// let y: Vec<f64> = x.iter().map(|x| 2.0 + 10.0 / (1.0 + 4.0 * ((x - 40.0) / 12.0).powi(2))).collect();
/// let settings = FitSettings::new(vec![Band::lorentz(8.0, 42.0, 9.0)])?.baseline(0)?;
/// let fit = fit_bands(&Curve::new(&x, &y)?, &settings, Noise::Same(0.1))?;
/// assert_eq!(fit.outcome, Outcome::Converged);
/// assert!((fit.bands[0].get(Role::Width).unwrap().value - 12.0).abs() < 1e-6);
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
pub fn fit_bands(curve: &Curve<'_>, settings: &FitSettings, noise: Noise<'_>) -> Result<Fit, CurveError> {
    in_one_go(|pacer| fit(curve, settings, noise, pacer))
}

/// [fit_bands] in short turns.
pub fn fit_bands_in_turns(curve: &Curve<'_>, settings: &FitSettings, noise: Noise<'_>) -> Run<Fit> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), settings.clone());
    let (per_row, of_all) = match noise {
        Noise::PerRow(noises) => (Some(noises.to_vec()), Noise::FromResiduals),
        Noise::Same(noise) => (None, Noise::Same(noise)),
        Noise::FromResiduals => (None, Noise::FromResiduals),
    };
    Run::new(|pacer| async move {
        let noise = per_row.as_deref().map_or(of_all, Noise::PerRow);
        fit(&Curve::new(&x, &y)?, &settings, noise, pacer).await
    })
}

async fn fit(curve: &Curve<'_>, settings: &FitSettings, noise: Noise<'_>, mut pacer: Pacer) -> Result<Fit, CurveError> {
    let points = curve.points(settings.region);
    at_most("points in the fit", points.x.len(), FIT_POINTS_MAX)?;
    at_least("points in the fit", points.x.len(), 2)?;
    let weights = weights(curve, &points, noise)?;
    let mut model = Model::new(settings, &points)?;
    let free = model.held.iter().filter(|held| !**held).count();
    at_least("points in the fit", points.x.len(), free + 1)?;
    model.start_baseline(&points, &weights)?;
    let problem = Problem { model: &model, x: &points.x, y: &points.y, weights: &weights };
    let solved = problem.solve(settings.iterations_max, &mut pacer).await;
    Ok(answer(curve, settings, noise, &points, &weights, &model, &solved))
}

/// One over the noise of each point.
fn weights(curve: &Curve<'_>, points: &Points, noise: Noise<'_>) -> Result<Vec<f64>, CurveError> {
    let weight = |noise: f64| setting("the noise", noise, noise.is_finite() && noise > 0.0, "more than 0").map(|noise| 1.0 / noise);
    match noise {
        Noise::FromResiduals => Ok(vec![1.0; points.x.len()]),
        Noise::Same(noise) => Ok(vec![weight(noise)?; points.x.len()]),
        Noise::PerRow(noises) if noises.len() != curve.len() => Err(CurveError::Lengths { x: curve.len(), other: noises.len() }),
        Noise::PerRow(noises) => points.rows.iter().map(|row| weight(noises.get(*row).copied().unwrap_or(0.0))).collect(),
    }
}

/// The bands and the baseline as one function of all parameters.
pub(crate) struct Model {
    shapes: Vec<Shape>,
    roles: Vec<Role>,
    span: Span,
    pub start: Vec<f64>,
    pub least: Vec<f64>,
    pub most: Vec<f64>,
    pub held: Vec<bool>,
}

/// The model at certain parameters.
pub(crate) struct ReadyModel<'a> {
    bands: Vec<Ready>,
    shapes: &'a [Shape],
    span: Span,
    baseline: &'a [f64],
}

impl ReadyModel<'_> {
    /// The model at `x`, and its slope along each parameter.
    pub fn read(&self, x: f64, slopes: &mut [f64]) -> f64 {
        let mut value = 0.0;
        let mut rest = slopes;
        for (band, shape) in self.bands.iter().zip(self.shapes) {
            let (own, others) = rest.split_at_mut(shape.roles().len().min(rest.len()));
            value += band.read(x, own);
            rest = others;
        }
        self.span.basis(x, rest);
        value + dot(rest, self.baseline)
    }
}

impl Model {
    fn new(settings: &FitSettings, points: &Points) -> Result<Self, CurveError> {
        let mut model = Self {
            shapes: settings.bands.iter().map(|band| band.shape).collect(),
            roles: Vec::new(),
            span: Span::of(&points.x),
            start: Vec::new(),
            least: Vec::new(),
            most: Vec::new(),
            held: Vec::new(),
        };
        let (first, last) = (points.x.first().copied().unwrap_or(0.0), points.x.last().copied().unwrap_or(0.0));
        let widths = [points.spacing() / 100.0, 2.0 * (last - first)];
        for band in &settings.bands {
            for (role, parameter) in band.shape.roles().iter().zip(&band.parameters) {
                let usual = match role {
                    Role::Centre => [first, last],
                    Role::Width | Role::GaussWidth => widths,
                    Role::LorentzWidth => [0.0, 2.0 * (last - first)],
                    Role::LorentzShare => [0.0, 1.0],
                    Role::Height | Role::Baseline(_) => [f64::NEG_INFINITY, f64::INFINITY],
                };
                model.add(*role, parameter.start, parameter.bounds, usual, parameter.held)?;
            }
        }
        for degree in 0..settings.baseline.map_or(0, |degree| degree + 1) {
            model.add(Role::Baseline(degree), 0.0, None, [f64::NEG_INFINITY, f64::INFINITY], false)?;
        }
        Ok(model)
    }

    fn add(&mut self, role: Role, start: f64, own: Option<[f64; 2]>, usual: [f64; 2], held: bool) -> Result<(), CurveError> {
        let (name, floor) = match role {
            Role::Height => ("a height", f64::NEG_INFINITY),
            Role::Centre => ("a centre", f64::NEG_INFINITY),
            Role::Width => ("a width", f64::MIN_POSITIVE),
            Role::LorentzShare => ("a Lorentz share", 0.0),
            Role::GaussWidth => ("a Gauss width", f64::MIN_POSITIVE),
            Role::LorentzWidth => ("a Lorentz width", 0.0),
            Role::Baseline(_) => ("a baseline factor", f64::NEG_INFINITY),
        };
        let ceiling = if role == Role::LorentzShare { 1.0 } else { f64::INFINITY };
        setting(
            name,
            start,
            start.is_finite() && start >= floor && start <= ceiling,
            "finite and possible for the shape",
        )?;
        let [least, most] = own.unwrap_or(usual);
        setting("the bounds' width", most - least, most > least, "more than 0")?;
        // A bound that the shape can't reach is the shape's own.
        let (least, most) = (least.max(floor), most.min(ceiling));
        setting(name, start, held || (least <= start && start <= most), "between its bounds")?;
        self.roles.push(role);
        self.start.push(start);
        self.least.push(least);
        self.most.push(most);
        self.held.push(held);
        Ok(())
    }

    /// Starts the baseline at the polynomial nearest to the curve less the bands' start.
    fn start_baseline(&mut self, points: &Points, weights: &[f64]) -> Result<(), CurveError> {
        let of_bands: usize = self.shapes.iter().map(|shape| shape.roles().len()).sum();
        let count = self.start.len() - of_bands;
        if count == 0 {
            return Ok(());
        }
        let ready = self.at(&self.start);
        let weighted = |column: &[f64]| -> Vec<f64> { column.iter().zip(weights).map(|(c, w)| c * w).collect() };
        let mut slopes = vec![0.0; self.start.len()];
        let above: Vec<f64> = points.x.iter().zip(&points.y).map(|(x, y)| y - ready.read(*x, &mut slopes)).collect();
        let columns = self.span.columns(&points.x, count - 1);
        let factors = Qr::new(columns.iter().map(|column| weighted(column)).collect())
            .ok_or(CurveError::Undetermined("the baseline"))?
            .solve(&weighted(&above));
        self.start.truncate(of_bands);
        self.start.extend(factors);
        Ok(())
    }

    /// The model at `parameters`.
    pub fn at<'a>(&'a self, parameters: &'a [f64]) -> ReadyModel<'a> {
        let mut rest = parameters;
        let bands = self
            .shapes
            .iter()
            .map(|shape| {
                let (own, others) = rest.split_at(shape.roles().len().min(rest.len()));
                rest = others;
                Ready::new(*shape, own)
            })
            .collect();
        ReadyModel { bands, shapes: &self.shapes, span: self.span, baseline: rest }
    }
}

/// Puts the solution into words: bands with errors, curves, and what to know of them.
fn answer(
    curve: &Curve<'_>,
    settings: &FitSettings,
    noise: Noise<'_>,
    points: &Points,
    weights: &[f64],
    model: &Model,
    solved: &Solved,
) -> Fit {
    let freedom = points.x.len() - model.held.iter().filter(|held| !**held).count();
    let chi_squared_reduced = 2.0 * solved.cost / freedom as f64;
    let from_data = noise == Noise::FromResiduals;
    let scale = if from_data { chi_squared_reduced } else { 1.0 };
    let covariance: Vec<f64> = match &solved.covariance {
        Some(covariance) if solved.outcome == Outcome::Converged => covariance.iter().map(|c| c * scale).collect(),
        _ => Vec::new(),
    };
    let fitted = fitted_parameters(model, solved, &covariance);
    let (mut bands, mut place) = (Vec::with_capacity(settings.bands.len()), 0);
    for shape in &model.shapes {
        let parameters: Vec<Fitted> = fitted.iter().skip(place).take(shape.roles().len()).copied().collect();
        bands.push(fitted_band(*shape, parameters, place, fitted.len(), &covariance));
        place += shape.roles().len();
    }
    let curves = Curves::new(curve, settings.region, model, solved);
    let weighted: Vec<f64> = points
        .rows
        .iter()
        .zip(weights)
        .map(|(row, w)| curves.residuals.get(*row).copied().unwrap_or(0.0) * w)
        .collect();
    let cautions = cautions(solved, noise, &fitted, &covariance, &weighted);
    Fit {
        outcome: solved.outcome,
        iterations: solved.iterations,
        bands,
        baseline: fitted.iter().skip(place).copied().collect(),
        fitted: curves.fitted,
        baseline_curve: curves.baseline,
        residuals: curves.residuals,
        freedom,
        chi_squared_reduced,
        noise: if from_data {
            NoiseUsed::FromResiduals(libm::sqrt(chi_squared_reduced))
        } else {
            NoiseUsed::Given
        },
        cautions,
        covariance,
    }
}

fn fitted_parameters(model: &Model, solved: &Solved, covariance: &[f64]) -> Vec<Fitted> {
    let count = solved.parameters.len();
    let mut fitted = Vec::with_capacity(count);
    for (at, ((value, role), held)) in solved.parameters.iter().zip(&model.roles).zip(&model.held).enumerate() {
        let variance = covariance.get(at * count + at).copied().filter(|variance| *variance > 0.0);
        let stands = |bound: &[f64]| bound.get(at).is_some_and(|bound| value.total_cmp(bound).is_eq());
        let bound = match () {
            () if *held => None,
            () if stands(&model.least) => Some(Bound::Least),
            () if stands(&model.most) => Some(Bound::Most),
            () => None,
        };
        fitted.push(Fitted {
            role: *role,
            estimate: Estimate { value: *value, error: variance.map(libm::sqrt) },
            bound,
            held: *held,
        });
    }
    fitted
}

fn fitted_band(shape: Shape, parameters: Vec<Fitted>, place: usize, count: usize, covariance: &[f64]) -> FittedBand {
    let values: Vec<f64> = parameters.iter().map(|p| p.estimate.value).collect();
    let estimate = |figure: Figure| Estimate {
        value: figure(shape, &values),
        error: spread(covariance, count, &Slopes::of_band(figure, shape, &values, place)),
    };
    FittedBand {
        shape,
        area: estimate(area),
        full_width: estimate(full_width),
        parameters,
    }
}

/// The curves of a fit, a number per row of the curve.
struct Curves {
    fitted: Vec<f64>,
    baseline: Vec<f64>,
    residuals: Vec<f64>,
}

impl Curves {
    fn new(curve: &Curve<'_>, region: Option<Region>, model: &Model, solved: &Solved) -> Self {
        let ready = model.at(&solved.parameters);
        let mut slopes = vec![0.0; solved.parameters.len()];
        let mut row = vec![0.0; ready.baseline.len()];
        let mut curves = Self {
            fitted: Vec::with_capacity(curve.len()),
            baseline: Vec::with_capacity(curve.len()),
            residuals: Vec::with_capacity(curve.len()),
        };
        for (x, y) in curve.x().iter().zip(curve.y()) {
            let (mut fitted, mut baseline) = (f64::NAN, f64::NAN);
            if region.is_none_or(|region| region.contains(*x)) {
                fitted = ready.read(*x, &mut slopes);
                model.span.basis(*x, &mut row);
                baseline = dot(&row, ready.baseline);
            }
            curves.fitted.push(fitted);
            curves.baseline.push(baseline);
            curves.residuals.push(y - fitted);
        }
        curves
    }
}

fn cautions(solved: &Solved, noise: Noise<'_>, fitted: &[Fitted], covariance: &[f64], weighted: &[f64]) -> Vec<Caution> {
    let mut cautions = Vec::new();
    if solved.outcome != Outcome::Converged {
        cautions.push(Caution::NotConverged);
    } else if covariance.is_empty() {
        cautions.push(Caution::Undetermined);
    }
    if fitted.iter().any(|p| p.bound.is_some()) {
        cautions.push(Caution::AtBound);
    }
    if noise == Noise::FromResiduals {
        cautions.push(Caution::NoiseFromData);
    }
    let correlation = neighbour_correlation(weighted);
    if correlation > CORRELATED.max(4.0 / libm::sqrt(weighted.len() as f64)) {
        cautions.push(Caution::PointsNotIndependent(correlation));
    }
    cautions
}
