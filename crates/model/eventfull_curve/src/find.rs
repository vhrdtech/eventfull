//! Finding bands: tops that stand out of the noise, and shoulders on the side of another band.

use alloc::vec::Vec;

use crate::error::{at_most, positive, setting};
use crate::noise::{median, noise_of};
use crate::smooth::rows;
use crate::turns::{Pacer, Run, in_one_go};
use crate::{BANDS_MAX, Band, Curve, CurveError, Shape, SmoothSettings};

/// How bands are found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FindSettings {
    window: SmoothSettings,
    threshold: f64,
    prominence: f64,
    widths: [f64; 2],
    shoulders: bool,
    bands_max: usize,
}

impl FindSettings {
    /// Bands of a curve smoothed over `window` rows, an odd number of at least 5, about as wide as the narrowest band
    /// at half its height.
    pub fn new(window: usize) -> Result<Self, CurveError> {
        setting("the window", window as f64, window >= 5, "at least 5 rows")?;
        Ok(Self {
            window: SmoothSettings::new(window, 2)?,
            threshold: 5.0,
            prominence: 0.0,
            widths: [0.0, f64::INFINITY],
            shoulders: false,
            bands_max: BANDS_MAX,
        })
    }

    /// The least prominence in times of the noise left after smoothing, more than 0; 5 unless set.
    pub fn threshold(self, noises: f64) -> Result<Self, CurveError> {
        let threshold = positive("the threshold of a band", noises)?;
        Ok(Self { threshold, ..self })
    }

    /// The least prominence in the unit of y, 0 or more; 0 unless set.
    pub fn prominence(self, least: f64) -> Result<Self, CurveError> {
        setting("the least prominence", least, least.is_finite() && least >= 0.0, "0 or more")?;
        Ok(Self { prominence: least, ..self })
    }

    /// The least and the greatest width of a band in the unit of x.
    pub fn widths(self, least: f64, most: f64) -> Result<Self, CurveError> {
        setting("the least width", least, least >= 0.0, "0 or more")?;
        setting("the greatest width", most, most > least, "more than the least")?;
        Ok(Self { widths: [least, most], ..self })
    }

    /// Also finds bands without a top of their own, by the bend they leave on the side of another.
    pub fn shoulders(self, shoulders: bool) -> Self {
        Self { shoulders, ..self }
    }

    /// The most bands to give, the most prominent first; at most [BANDS_MAX].
    pub fn bands_max(self, bands: usize) -> Result<Self, CurveError> {
        at_most("bands", bands, BANDS_MAX)?;
        Ok(Self { bands_max: bands, ..self })
    }
}

/// A band that was found, good as the start of a fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundBand {
    /// The x of its top, or of the strongest bend of a shoulder.
    pub centre: f64,
    /// The smooth curve at its top above the higher of the two dips beside it. For a shoulder, an estimate from its
    /// bend.
    pub height: f64,
    /// Its full width at half that height, for a shoulder an estimate from its bend.
    pub width: f64,
    /// Whether it is a shoulder.
    pub shoulder: bool,
}

impl FoundBand {
    /// The band as the start of a fit.
    pub fn start(&self, shape: Shape) -> Band {
        Band::of(shape, self.height, self.centre, self.width)
    }
}

/// The bands of a curve.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The bands by rising x.
    pub bands: Vec<FoundBand>,
    /// Bands that passed every setting but were over the number to give, the least prominent.
    pub left_out: usize,
    /// The noise of the curve before it was smoothed ([noise_of]). Data smoothed before reads too low, and noise then
    /// passes for bands: set a [prominence](FindSettings::prominence) for it.
    pub noise: f64,
}

/// Finds the bands of a curve that stand out of its noise.
///
/// ```
/// use eventfull_curve::{Curve, FindSettings, find_bands};
///
/// let x: Vec<f64> = (0..200).map(f64::from).collect();
/// let y: Vec<f64> = x.iter().map(|x| 10.0 / (1.0 + ((x - 80.0) / 8.0).powi(2))).collect();
/// let found = find_bands(&Curve::new(&x, &y)?, &FindSettings::new(5)?)?;
/// assert_eq!(found.bands.len(), 1);
/// assert_eq!(found.bands[0].centre, 80.0);
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
pub fn find_bands(curve: &Curve<'_>, settings: &FindSettings) -> Result<Found, CurveError> {
    in_one_go(|pacer| find(curve, settings, pacer))
}

/// [find_bands] in short turns.
pub fn find_bands_in_turns(curve: &Curve<'_>, settings: &FindSettings) -> Run<Found> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), *settings);
    Run::new(|pacer| async move { find(&Curve::new(&x, &y)?, &settings, pacer).await })
}

async fn find(curve: &Curve<'_>, settings: &FindSettings, mut pacer: Pacer) -> Result<Found, CurveError> {
    let noise = noise_of(curve).ok_or(CurveError::TooFew { what: "points", has: curve.present().count(), needs: 3 })?;
    pacer.enter(0.0, if settings.shoulders { 0.5 } else { 1.0 });
    let smoothed = rows(curve, &settings.window, &mut pacer).await?;
    let n = settings.window.window() as f64;
    // What smoothing with a parabola over n even points leaves of independent noise, in the value and in the bend.
    let left = libm::sqrt(3.0 * (3.0 * n * n - 7.0) / (4.0 * n * (n * n - 4.0)));
    let least = (settings.threshold * noise * left).max(settings.prominence);
    let line = Line::new(curve.x(), &smoothed.y);
    let in_widths = |band: &FoundBand| settings.widths.first() <= Some(&band.width) && Some(&band.width) <= settings.widths.last();
    let mut bands: Vec<FoundBand> = line.tops().iter().filter(|top| top.prominence > least).map(|top| line.band(top)).collect();
    if settings.shoulders {
        pacer.enter(0.5, 1.0);
        let bend = rows(curve, &settings.window.derivative(2)?, &mut pacer).await?;
        let mut steps: Vec<f64> = curve.x().windows(2).map(|x| x.iter().rev().copied().reduce(|b, a| b - a).unwrap_or(1.0)).collect();
        let step = median(&mut steps).unwrap_or(1.0);
        let left = libm::sqrt(720.0 / (n * (n * n - 1.0) * (n * n - 4.0))) / (step * step);
        shoulders(curve, &bend.y, settings.threshold * noise * left, settings.prominence, &mut bands);
    }
    bands.retain(in_widths);
    bands.sort_by(|a, b| b.height.total_cmp(&a.height));
    let left_out = bands.len().saturating_sub(settings.bands_max);
    bands.truncate(settings.bands_max);
    bands.sort_by(|a, b| a.centre.total_cmp(&b.centre));
    Ok(Found { bands, left_out, noise })
}

/// Adds the bands that show in the second derivative and not as a top.
fn shoulders(curve: &Curve<'_>, bend: &[f64], least_bend: f64, least_height: f64, bands: &mut Vec<FoundBand>) {
    let inward: Vec<f64> = bend.iter().map(|bend| -bend).collect();
    let line = Line::new(curve.x(), &inward);
    let mut found: Vec<FoundBand> = Vec::new();
    for top in line.tops().iter().filter(|top| top.value > least_bend && top.prominence > least_bend) {
        let [from, to] = line.crossings(top.at, 0.0);
        // Between a Lorentz band (√3) and a Gauss one (1.18): from the points of inflection to the full width.
        let width = 1.4 * (to - from);
        let centre = line.x.get(top.at).copied().unwrap_or(0.0);
        let height = top.value * width * width / 8.0;
        let known = bands.iter().any(|band| (band.centre - centre).abs() < band.width.min(width) / 2.0);
        if !known && height > least_height {
            found.push(FoundBand { centre, height, width, shoulder: true });
        }
    }
    bands.extend(found);
}

/// Points without gaps, to find tops in.
struct Line {
    x: Vec<f64>,
    y: Vec<f64>,
}

struct Top {
    at: usize,
    value: f64,
    prominence: f64,
}

impl Line {
    fn new(x: &[f64], y: &[f64]) -> Self {
        let (x, y) = x.iter().zip(y).filter(|(_, y)| !y.is_nan()).map(|(x, y)| (*x, *y)).unzip();
        Self { x, y }
    }

    /// Every inner local top, the middle of a flat one, with its prominence: how far it stands above the higher of
    /// the lowest points between it and a higher point on each side.
    fn tops(&self) -> Vec<Top> {
        let left = dips(self.y.iter().copied());
        let mut right = dips(self.y.iter().rev().copied());
        right.reverse();
        let mut tops = Vec::new();
        let mut rising_since = None;
        for (at, pair) in self.y.windows(2).enumerate() {
            let &[before, after] = pair else { continue };
            if after > before {
                rising_since = Some(at + 1);
            } else if after < before
                && let Some(start) = rising_since.take()
            {
                let middle = usize::midpoint(start, at);
                let dip = left.get(middle).copied().unwrap_or(before).max(right.get(middle).copied().unwrap_or(before));
                tops.push(Top { at: middle, value: before, prominence: before - dip });
            }
        }
        tops
    }

    fn band(&self, top: &Top) -> FoundBand {
        let [from, to] = self.crossings(top.at, top.value - top.prominence / 2.0);
        FoundBand {
            centre: self.x.get(top.at).copied().unwrap_or(0.0),
            height: top.prominence,
            width: to - from,
            shoulder: false,
        }
    }

    /// Where the curve falls to `level` on both sides of the row `at`, or its ends.
    fn crossings(&self, at: usize, level: f64) -> [f64; 2] {
        let point = |row: usize| Some((*self.x.get(row)?, *self.y.get(row)?));
        let cross = |out: usize, inner: usize| match (point(out), point(inner)) {
            (Some((x0, y0)), Some((x1, y1))) if y1 > y0 => x0 + (level - y0) / (y1 - y0) * (x1 - x0),
            (Some((x, _)), _) => x,
            _ => 0.0,
        };
        let below = |y: &f64| *y <= level;
        let before = self.y.get(..at).and_then(|y| y.iter().rposition(below));
        let after = self.y.get(at + 1..).and_then(|y| y.iter().position(below)).map(|ahead| at + 1 + ahead);
        [
            before.map_or(self.x.first().copied().unwrap_or(0.0), |out| cross(out, out + 1)),
            after.map_or(self.x.last().copied().unwrap_or(0.0), |out| cross(out, out - 1)),
        ]
    }
}

/// For each value, the least one since a greater value came, or since the start.
fn dips(values: impl Iterator<Item = f64>) -> Vec<f64> {
    // Values not yet passed by a greater one, each with the least since the one before it.
    let mut open: Vec<(f64, f64)> = Vec::new();
    values
        .map(|value| {
            let mut least = value;
            while let Some((_, dip)) = open.pop_if(|(before, _)| *before <= value) {
                least = least.min(dip);
            }
            open.push((value, least));
            least
        })
        .collect()
}
