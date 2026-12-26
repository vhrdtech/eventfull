//! A band asked for at a known place: its height, or the greatest height that can hide there.
//!
//! # How it is done
//!
//! Place, shape and width are given, so the height and a polynomial beneath it are linear and have one exact answer.
//! No start is needed, and nothing can fail to converge.
//!
//! # What the error means
//!
//! The error is judged in two ways, and the more cautious one counts:
//!
//! - By the noise: from the scatter of the points about the fit, or from the noise given.
//! - By the surroundings: the same band is asked for at places beside it, where none is expected. A ripple, a rough
//!   background and noise that is not independent from point to point give heights there too, as large as they would
//!   give at the place itself. A real band there does the same, so it is left out by
//!   [KnownBandSettings::without].
//!
//! Both count how few values they rest on (Student's distribution).

use alloc::vec::Vec;

use crate::curve::Points;
use crate::error::{at_least, at_most, positive, setting};
use crate::linalg::dot;
use crate::polynomial::Span;
use crate::shape::{Ready, area};
use crate::student::{above, errors_at};
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError, Estimate, FIT_BASELINE_DEGREE_MAX, FIT_POINTS_MAX, MASKS_MAX, Noise, Region, Shape};

/// The most places asked on each side of the band.
pub const SURROUNDINGS_MAX: usize = 32;

/// The fewest places beside the band that an error can rest on.
pub const SURROUNDINGS_MIN: usize = 4;

/// From one place asked to the next, in widths of the band: near ones would answer the same.
const PLACES_APART: f64 = 1.5;

/// The least share of the band that a polynomial may leave of it.
const LEFT_SHARE_MIN: f64 = 0.02;

/// Which band is asked for, and over which part of the curve.
///
/// ```
/// use eventfull_curve::{KnownBandSettings, Shape};
///
/// let settings = KnownBandSettings::new(Shape::Lorentz, 1590.0, 40.0)?.confidence(0.99)?;
/// assert!(KnownBandSettings::new(Shape::Gauss, 1590.0, 0.0).is_err());
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct KnownBandSettings {
    shape: Shape,
    centre: f64,
    width: f64,
    reach: f64,
    degree: usize,
    surroundings: usize,
    confidence: f64,
    certainty: f64,
    masks: Vec<Region>,
}

impl KnownBandSettings {
    /// A band at `centre` of this full `width` at half its height. A pseudo-Voigt or Voigt band is taken with equal parts.
    ///
    /// Unless set, four widths of the curve count on each side, with a parabola beneath the band and eight places
    /// asked beside it on each side.
    pub fn new(shape: Shape, centre: f64, width: f64) -> Result<Self, CurveError> {
        Ok(Self {
            shape,
            centre: setting("the place of the band", centre, centre.is_finite(), "a number")?,
            width: positive("the width of the band", width)?,
            reach: 4.0,
            degree: 2,
            surroundings: 8,
            confidence: 0.95,
            certainty: 0.998_650_101_968_369_9,
            masks: Vec::new(),
        })
    }

    /// How much of the curve counts on each side of the centre, in widths of the band, 1.5 to 100.
    pub fn reach(self, widths: f64) -> Result<Self, CurveError> {
        let reach = setting("the reach", widths, (1.5..=100.0).contains(&widths), "between 1.5 and 100 widths")?;
        Ok(Self { reach, ..self })
    }

    /// The highest power of the polynomial beneath the band, at most [FIT_BASELINE_DEGREE_MAX].
    pub fn baseline(self, degree: usize) -> Result<Self, CurveError> {
        at_most("degrees of the baseline", degree, FIT_BASELINE_DEGREE_MAX)?;
        Ok(Self { degree, ..self })
    }

    /// The most places asked on each side of the band, at most [SURROUNDINGS_MAX]; 0 for the noise alone.
    pub fn surroundings(self, places: usize) -> Result<Self, CurveError> {
        at_most("places beside the band", places, SURROUNDINGS_MAX)?;
        Ok(Self { surroundings: places, ..self })
    }

    /// The chance with which a true height lies below the limit, 0.5 to 0.9999; 0.95 unless set.
    pub fn confidence(self, chance: f64) -> Result<Self, CurveError> {
        let confidence = setting("the confidence", chance, (0.5..=0.9999).contains(&chance), "between 0.5 and 0.9999")?;
        Ok(Self { confidence, ..self })
    }

    /// The chance with which a curve without the band must lie below its height before the band is said to stand, 0.9 to
    /// 0.9999999; that of three errors unless set, 0.99865.
    pub fn certainty(self, chance: f64) -> Result<Self, CurveError> {
        let ok = (0.9..=0.999_999_9).contains(&chance);
        let certainty = setting("the certainty", chance, ok, "between 0.9 and 0.9999999")?;
        Ok(Self { certainty, ..self })
    }

    /// Leaves `region` out, such as one with another band: its points do not count, and no place in it is asked. At most
    /// [MASKS_MAX] regions.
    pub fn without(mut self, region: Region) -> Result<Self, CurveError> {
        at_most("masked regions", self.masks.len() + 1, MASKS_MAX)?;
        self.masks.push(region);
        Ok(self)
    }

    /// The band of height 1 at `centre`.
    fn band(&self, centre: f64) -> Ready {
        Ready::new(self.shape, &self.parameters(centre))
    }

    fn parameters(&self, centre: f64) -> [f64; 4] {
        match self.shape {
            // equal parts of this width make up a band of the width asked for
            Shape::Voigt => {
                let part = self.width / crate::shape::full_width(Shape::Voigt, &[1.0, 0.0, 1.0, 1.0]);
                [1.0, centre, part, part]
            }
            _ => [1.0, centre, self.width, 0.5],
        }
    }

    fn is_masked(&self, x: f64) -> bool {
        self.masks.iter().any(|mask| mask.contains(x))
    }
}

/// What the curve says of the band.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    /// It stands: its height, with the error that counts.
    Stands(Estimate),
    /// It does not stand out. If it is there, its height is at most this, with the confidence asked for.
    AtMost(f64),
}

/// How many errors a height is, and what they rest on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Judged {
    /// The standard error of the height.
    pub error: f64,
    /// The independent values the error was taken from; infinite where the noise was given.
    pub freedom: f64,
    /// The chance of such a height, or a greater one, where there is no band.
    pub chance: f64,
}

/// A band asked for at a known place.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownBand {
    /// What the curve says of it.
    pub answer: Answer,
    /// The height nearest to the points, below 0 where the curve has a dip there.
    pub height: f64,
    /// The greatest height it can have, with the confidence asked for. It holds whether the band stands or not.
    pub at_most: f64,
    /// The area of a band of height 1, to turn a height into an area.
    pub area_per_height: f64,
    /// The height held against the noise.
    pub by_noise: Judged,
    /// The height held against those at places beside it; None where fewer than [SURROUNDINGS_MIN] could be asked.
    pub by_surroundings: Option<Judged>,
    /// The places asked beside the band, with the height found at each.
    pub beside: Vec<[f64; 2]>,
    /// The band on its polynomial, at every row of the curve; NaN outside the part that counted.
    pub fitted: Vec<f64>,
    /// The polynomial alone, likewise.
    pub baseline: Vec<f64>,
}

impl KnownBand {
    /// The judgement that counts: the more cautious one.
    pub fn judged(&self) -> Judged {
        let Some(beside) = self.by_surroundings else { return self.by_noise };
        // a dip is no band by either, and the greater error is the more cautious one there
        let is_more_cautious = if self.height > 0.0 {
            beside.chance > self.by_noise.chance
        } else {
            beside.error > self.by_noise.error
        };
        if is_more_cautious { beside } else { self.by_noise }
    }
}

/// Asks a curve for a band at a known place.
///
/// ```
/// use eventfull_curve::{Answer, Curve, KnownBandSettings, Noise, Shape, known_band};
///
/// let x: Vec<f64> = (0..400).map(f64::from).collect();
/// let flat = vec![7.0; 400];
/// let settings = KnownBandSettings::new(Shape::Lorentz, 200.0, 10.0)?;
/// let found = known_band(&Curve::new(&x, &flat)?, &settings, Noise::Same(1.0))?;
/// assert!(matches!(found.answer, Answer::AtMost(most) if most > 0.5 && most < 1.5));
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
///
/// # Errors
///
/// A place outside the curve or in a region left out, too few points about it, a noise that is no number above 0, or a
/// polynomial that follows the band.
pub fn known_band(curve: &Curve<'_>, settings: &KnownBandSettings, noise: Noise<'_>) -> Result<KnownBand, CurveError> {
    in_one_go(|pacer| ask(curve, settings, noise, pacer))
}

/// [known_band] in short turns.
pub fn known_band_in_turns(curve: &Curve<'_>, settings: &KnownBandSettings, noise: Noise<'_>) -> Run<KnownBand> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), settings.clone());
    let same = match noise {
        Noise::Same(noise) => Some(noise),
        _ => None,
    };
    let rows = match noise {
        Noise::PerRow(rows) => Some(rows.to_vec()),
        _ => None,
    };
    Run::new(move |pacer| async move {
        let noise = match (&rows, same) {
            (Some(rows), _) => Noise::PerRow(rows),
            (None, Some(noise)) => Noise::Same(noise),
            (None, None) => Noise::FromResiduals,
        };
        ask(&Curve::new(&x, &y)?, &settings, noise, pacer).await
    })
}

async fn ask(curve: &Curve<'_>, own: &KnownBandSettings, noise: Noise<'_>, mut pacer: Pacer) -> Result<KnownBand, CurveError> {
    let mut points = weighed(curve, own, noise)?;
    let place = own.centre;
    let inside = points.all.x.first().is_some_and(|first| *first <= place) && points.all.x.last().is_some_and(|last| place <= *last);
    setting("the place of the band", place, inside && !own.is_masked(place), "among the rows that count")?;
    let here = points.height(own, place)?;
    let by_noise = {
        let (scatter, freedom) = match noise {
            Noise::FromResiduals => (here.scatter, here.freedom),
            _ => (1.0, f64::INFINITY),
        };
        judged(here.height, scatter * here.error, freedom)
    };

    // the band itself reaches into the parts of the curve beside it: without it they are as if it were not there
    points.take(&own.band(place), here.height);
    let places = own.surroundings * 2;
    let mut beside = Vec::with_capacity(places);
    for (done, step) in (1..=own.surroundings).flat_map(|step| [-(step as f64), step as f64]).enumerate() {
        pacer.reach(done as f64 / places as f64);
        let place = place + step * PLACES_APART * own.width;
        let Some(there) = points.beside(own, place)? else { continue };
        beside.push([place, there.height]);
        pacer.spend(there.points * (own.degree + 2) * 8).await;
    }
    let by_surroundings = (beside.len() >= SURROUNDINGS_MIN).then(|| {
        let squares: f64 = beside.iter().map(|[_, height]| height * height).sum();
        // about 0, not about their mean: a height that all of them have is none of the band
        judged(here.height, libm::sqrt(squares / beside.len() as f64), beside.len() as f64)
    });

    let limit = |judged: Judged| at_most_of(here.height, judged, own.confidence);
    let at_most = by_surroundings.map_or(limit(by_noise), |beside| limit(beside).max(limit(by_noise)));
    let mut known = KnownBand {
        answer: Answer::AtMost(at_most),
        height: here.height,
        at_most,
        area_per_height: area(own.shape, &own.parameters(place)),
        by_noise,
        by_surroundings,
        beside,
        fitted: here.over(curve, own, true),
        baseline: here.over(curve, own, false),
    };
    let counts = known.judged();
    if here.height > 0.0 && counts.chance < 1.0 - own.certainty {
        known.answer = Answer::Stands(Estimate { value: here.height, error: Some(counts.error) });
    }
    Ok(known)
}

fn judged(height: f64, error: f64, freedom: f64) -> Judged {
    let chance = if error > 0.0 {
        above(height / error, freedom)
    } else if height > 0.0 {
        0.0
    } else {
        1.0
    };
    Judged { error, freedom, chance }
}

/// The height that the true one, which is not below 0, lies under with this confidence.
///
/// A height found below 0 does not make the limit vanish: the chance is that among the heights that can be.
fn at_most_of(height: f64, judged: Judged, confidence: f64) -> f64 {
    if judged.error <= 0.0 {
        return height.max(0.0);
    }
    let possible = above(-height / judged.error, judged.freedom);
    let chance = ((1.0 - confidence) * possible).max(f64::MIN_POSITIVE);
    (height + judged.error * errors_at(chance, judged.freedom)).max(0.0)
}

/// The points that count, each with one over its noise.
struct Weighed {
    all: Points,
    weights: Vec<f64>,
}

fn weighed(curve: &Curve<'_>, own: &KnownBandSettings, noise: Noise<'_>) -> Result<Weighed, CurveError> {
    if let Noise::PerRow(rows) = noise
        && rows.len() != curve.len()
    {
        return Err(CurveError::Lengths { x: curve.len(), other: rows.len() });
    }
    let mut weighed = Weighed { all: Points::default(), weights: Vec::new() };
    for (row, x, y) in curve.present().filter(|(_, x, _)| !own.is_masked(*x)) {
        let noise = match noise {
            Noise::FromResiduals => 1.0,
            Noise::Same(noise) => noise,
            Noise::PerRow(rows) => rows.get(row).copied().unwrap_or(f64::NAN),
        };
        // the noise of a row far from the band is not read, yet a wrong one there is wrong as well
        weighed.weights.push(1.0 / positive("the noise", noise)?);
        weighed.all.rows.push(row);
        weighed.all.x.push(x);
        weighed.all.y.push(y);
    }
    Ok(weighed)
}

/// A band of the given width laid over one place.
struct Height {
    centre: f64,
    /// The part of the curve that counted.
    reach: Region,
    span: Span,
    height: f64,
    baseline: Vec<f64>,
    /// The error of the height for a noise of 1, in the weights' unit.
    error: f64,
    /// The scatter about the fit, in the same.
    scatter: f64,
    freedom: f64,
    points: usize,
}

impl Weighed {
    /// The height at a place beside the band; None where the curve does not reach a width around it, or it is left out.
    fn beside(&self, own: &KnownBandSettings, centre: f64) -> Result<Option<Height>, CurveError> {
        let (from, to) = (centre - own.width, centre + own.width);
        let is_there = self.all.x.first().is_some_and(|first| *first <= from) && self.all.x.last().is_some_and(|last| to <= *last);
        let touches = own.masks.iter().any(|mask| mask.from() <= to && from <= mask.to());
        if !is_there || touches {
            return Ok(None);
        }
        match self.height(own, centre) {
            Ok(height) => Ok(Some(height)),
            // a gap in the rows there is no fault of the band asked for
            Err(CurveError::TooFew { .. } | CurveError::Undetermined(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn height(&self, own: &KnownBandSettings, centre: f64) -> Result<Height, CurveError> {
        let reach = Region::new(centre - own.reach * own.width, centre + own.reach * own.width)?;
        let first = self.all.x.partition_point(|x| *x < reach.from());
        let past = self.all.x.partition_point(|x| *x <= reach.to());
        let part = |values: &[f64]| values.get(first..past).unwrap_or_default().to_vec();
        let (x, weights) = (part(&self.all.x), part(&self.weights));
        let unknowns = own.degree + 2;
        // some points more than unknowns, so that a scatter about the fit is known
        at_least("points about the band", x.len(), unknowns + 3)?;
        at_most("points about the band", x.len(), FIT_POINTS_MAX)?;

        let weigh = |mut values: Vec<f64>| {
            values.iter_mut().zip(&weights).for_each(|(value, weight)| *value *= weight);
            values
        };
        let span = Span::of(&x);
        let columns = span.columns(&x, own.degree).into_iter().map(weigh).collect();
        let basis = crate::linalg::Qr::new(columns).ok_or(CurveError::Undetermined("the polynomial"))?;
        let ready = own.band(centre);
        let shape = weigh(x.iter().map(|x| ready.read(*x, &mut [])).collect());
        let whole = dot(&shape, &shape);
        let mut alone = shape.clone();
        basis.project_out(&mut alone);
        let left = dot(&alone, &alone);
        if left.is_nan() || left <= whole * LEFT_SHARE_MIN * LEFT_SHARE_MIN {
            return Err(CurveError::Undetermined("the height: the polynomial follows the band"));
        }
        let y = weigh(part(&self.all.y));
        let height = dot(&alone, &y) / left;
        let beneath: Vec<f64> = y.iter().zip(&shape).map(|(y, shape)| y - height * shape).collect();
        let mut rest = beneath.clone();
        basis.project_out(&mut rest);
        let freedom = (x.len() - unknowns) as f64;
        Ok(Height {
            centre,
            reach,
            span,
            height,
            baseline: basis.solve(&beneath),
            error: 1.0 / libm::sqrt(left),
            scatter: libm::sqrt(dot(&rest, &rest) / freedom),
            freedom,
            points: x.len(),
        })
    }

    /// Takes a band of this height off the points.
    fn take(&mut self, band: &Ready, height: f64) {
        for (x, y) in self.all.x.iter().zip(&mut self.all.y) {
            *y -= height * band.read(*x, &mut []);
        }
    }
}

impl Height {
    /// The polynomial at every row of `curve` in reach, with the band on it or without.
    fn over(&self, curve: &Curve<'_>, own: &KnownBandSettings, with_band: bool) -> Vec<f64> {
        let ready = own.band(self.centre);
        let mut values = self.span.at(curve.x(), &self.baseline);
        for (x, value) in curve.x().iter().zip(&mut values) {
            if !self.reach.contains(*x) {
                *value = f64::NAN;
            } else if with_band {
                *value += self.height * ready.read(*x, &mut []);
            }
        }
        values
    }
}
