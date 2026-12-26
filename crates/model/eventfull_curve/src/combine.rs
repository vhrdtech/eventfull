//! Repeated scans of one thing made into one curve, with an error at each point.
//!
//! # How it is done
//!
//! 1. Each scan is brought to the level of the others: a polynomial is taken off, and where asked for it is divided by its
//!    strength. The mean level and the mean strength stay as they are.
//! 2. The noise is read from the differences between the scans. It may change along the curve, and from scan to scan.
//! 3. A value far off the others in one scan alone, such as a cosmic ray, is left out.
//! 4. The rest is averaged, a scan with more noise counting for less.
//!
//! # What the error means
//!
//! It is the scatter between the scans. It falls with the root of their number. What is the same in each scan does not scatter:
//! a ripple of the optics or a background stays in the curve, and the error knows nothing of it.

use alloc::vec;
use alloc::vec::Vec;

use crate::error::{at_least, at_most, setting};
use crate::linalg::Qr;
use crate::noise::{deviations, median, scatter};
use crate::polynomial::Span;
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError, FIT_BASELINE_DEGREE_MAX};

/// The fewest scans: of two that differ, neither is known to be the wrong one.
pub const SCANS_MIN: usize = 3;
/// The most scans.
pub const SCANS_MAX: usize = 64;
/// The most rows the noise is read over.
pub const NOISE_WINDOW_MAX: usize = 1001;

/// How often the scans are levelled against their middle; the middle settles in a few.
const PASSES: usize = 6;
/// The least noise of a scan, as a share of the mean variance: none counts without limit.
const VARIANCE_SHARE_MIN: f64 = 0.01;
/// The noise that rounding makes, as a share of the greatest value.
const ROUNDING: f64 = 1e-12;
/// How far places may differ and still be the same, in mean distances of two rows.
const PLACE_SHARE: f64 = 1e-3;
/// The variance of a median over that of a mean, for normal noise.
const MEDIAN_VARIANCE: f64 = core::f64::consts::FRAC_PI_2;

/// How scans are combined.
///
/// ```
/// use eventfull_curve::CombineSettings;
///
/// let settings = CombineSettings::default().level(Some(2))?.threshold(6.0)?;
/// assert!(CombineSettings::default().window(4).is_err());
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CombineSettings {
    level: Option<usize>,
    has_strength: bool,
    threshold: f64,
    window: usize,
}

impl Default for CombineSettings {
    /// A level and a slope for each scan, no strength, 5 times the noise, and a window of 31 rows.
    fn default() -> Self {
        Self { level: Some(1), has_strength: false, threshold: 5.0, window: 31 }
    }
}

impl CombineSettings {
    /// The highest power of the polynomial that each scan has of its own, at most [FIT_BASELINE_DEGREE_MAX]: 0 a level, 1 a
    /// slope too. None: the scans are taken as they are.
    pub fn level(self, degree: Option<usize>) -> Result<Self, CurveError> {
        at_most("degrees of the level", degree.unwrap_or(0), FIT_BASELINE_DEGREE_MAX)?;
        Ok(Self { level: degree, ..self })
    }

    /// Whether each scan has a strength of its own, as with a lamp that fades. It needs a curve that stands far out of the
    /// noise: a weak one does not say how strong it is.
    #[must_use]
    pub fn strength(self, is_own: bool) -> Self {
        Self { has_strength: is_own, ..self }
    }

    /// From how many times its noise off the other scans a value is left out, 3 to 100.
    pub fn threshold(self, noises: f64) -> Result<Self, CurveError> {
        let threshold = setting("the threshold", noises, (3.0..=100.0).contains(&noises), "between 3 and 100")?;
        Ok(Self { threshold, ..self })
    }

    /// Over how many rows the noise is read, an odd number from 5 to [NOISE_WINDOW_MAX].
    pub fn window(self, rows: usize) -> Result<Self, CurveError> {
        let ok = (5..=NOISE_WINDOW_MAX).contains(&rows) && !rows.is_multiple_of(2);
        setting("the window", rows as f64, ok, "an odd number from 5 to 1001")?;
        Ok(Self { window: rows, ..self })
    }
}

/// What one scan was among the others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScanUsed {
    /// How strong it is, over the mean of all; 1 where no strength was asked for.
    pub strength: f64,
    /// How far its level lies above the mean of all, on average over the rows.
    pub level: f64,
    /// Its noise in the middle of the rows, once it was levelled.
    pub noise: f64,
    /// Its share of the curve, 0 to 1.
    pub weight: f64,
}

/// A value left out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dropped {
    /// The scan, 0 the first.
    pub scan: usize,
    /// The row.
    pub row: usize,
    /// Its place.
    pub x: f64,
    /// How far it lies above the curve; below 0 for one beneath it.
    pub off: f64,
}

/// One curve out of several scans.
#[derive(Debug, Clone, PartialEq)]
pub struct Combined {
    /// The curve; NaN where fewer than two scans have a value.
    pub y: Vec<f64>,
    /// The standard error of each point, likewise.
    pub error: Vec<f64>,
    /// The scans, in their order.
    pub scans: Vec<ScanUsed>,
    /// Each scan at the level and the strength of the curve, with nothing left out.
    pub levelled: Vec<Vec<f64>>,
    /// The values left out, by row.
    pub dropped: Vec<Dropped>,
    /// Rows where the scans disagree and none could be told to be the wrong one. The error there is that of their scatter.
    pub unsure: Vec<usize>,
}

/// Makes one curve out of repeated scans over the same places.
///
/// ```
/// use eventfull_curve::{CombineSettings, Curve, combine_scans};
///
/// let x: Vec<f64> = (0..50).map(f64::from).collect();
/// let mut scans = vec![vec![10.0; 50], vec![12.0; 50], vec![11.0; 50]];
/// scans[1][20] = 500.0; // a cosmic ray
/// let curves = scans.iter().map(|y| Curve::new(&x, y)).collect::<Result<Vec<_>, _>>()?;
/// let one = combine_scans(&curves, &CombineSettings::default())?;
/// assert!((one.y[20] - 11.0).abs() < 1e-9);
/// assert_eq!((one.dropped[0].scan, one.dropped[0].row), (1, 20));
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
///
/// # Errors
///
/// Fewer than [SCANS_MIN] scans or more than [SCANS_MAX], scans over other places than the first, too few rows, or a curve
/// that does not determine the strengths.
pub fn combine_scans(scans: &[Curve<'_>], settings: &CombineSettings) -> Result<Combined, CurveError> {
    in_one_go(|pacer| combine(scans, settings, pacer))
}

/// [combine_scans] in short turns.
pub fn combine_scans_in_turns(scans: &[Curve<'_>], settings: &CombineSettings) -> Run<Combined> {
    let own = settings.clone();
    let columns: Vec<_> = scans.iter().map(|scan| (scan.x().to_vec(), scan.y().to_vec())).collect();
    Run::new(move |pacer| async move {
        let scans = columns.iter().map(|(x, y)| Curve::new(x, y)).collect::<Result<Vec<_>, _>>()?;
        combine(&scans, &own, pacer).await
    })
}

async fn combine(scans: &[Curve<'_>], own: &CombineSettings, mut pacer: Pacer) -> Result<Combined, CurveError> {
    at_least("scans", scans.len(), SCANS_MIN)?;
    at_most("scans", scans.len(), SCANS_MAX)?;
    let x = same_places(scans)?;
    let mut levelling = Levelling::new(x, scans, own)?;
    let mut noise = Noises::default();
    let mut kept = Kept::default();
    for pass in 0..PASSES {
        pacer.reach(pass as f64 / PASSES as f64);
        levelling.level(own, &kept, &mut pacer).await?;
        noise = Noises::read(x, &levelling.levelled, own.window, &mut pacer).await;
        kept = Kept::of(&levelling.levelled, &noise, own.threshold);
        pacer.spend(x.len() * scans.len() * 8).await;
    }
    Ok(levelling.combined(x, &noise, kept))
}

/// The places of the scans, where all have the same.
fn same_places<'a>(scans: &[Curve<'a>]) -> Result<&'a [f64], CurveError> {
    let x = scans.first().map(Curve::x).unwrap_or_default();
    let spacing = match (x.first(), x.last()) {
        (Some(first), Some(last)) if x.len() > 1 => (last - first) / (x.len() - 1) as f64,
        _ => 0.0,
    };
    for (scan, other) in scans.iter().enumerate() {
        let off = x.iter().zip(other.x()).position(|(a, b)| (a - b).abs() > spacing * PLACE_SHARE);
        // a shorter one differs where it ends
        let ends = (x.len() != other.len()).then(|| x.len().min(other.len()));
        if let Some(row) = off.or(ends) {
            return Err(CurveError::OtherPlaces { scan, row });
        }
    }
    Ok(x)
}

/// The scans on their way to one level.
struct Levelling {
    raw: Vec<Vec<f64>>,
    levelled: Vec<Vec<f64>>,
    /// The powers of the levels at each row; none where the scans have no level of their own.
    powers: Vec<Vec<f64>>,
    strengths: Vec<f64>,
    /// The mean of each scan's own level over the rows.
    levels: Vec<f64>,
}

impl Levelling {
    fn new(x: &[f64], scans: &[Curve<'_>], own: &CombineSettings) -> Result<Self, CurveError> {
        let unknowns = own.level.map_or(0, |degree| degree + 1) + usize::from(own.has_strength);
        for scan in scans {
            at_least("points in a scan", scan.present().count(), (unknowns + 3).max(own.window))?;
        }
        let raw: Vec<Vec<f64>> = scans.iter().map(|scan| scan.y().to_vec()).collect();
        let span = Span::of(x);
        Ok(Self {
            levelled: raw.clone(),
            powers: own.level.map_or_else(Vec::new, |degree| span.columns(x, degree)),
            strengths: vec![1.0; raw.len()],
            levels: vec![0.0; raw.len()],
            raw,
        })
    }

    /// Brings each scan to the middle of all as they are now.
    async fn level(&mut self, own: &CombineSettings, kept: &Kept, pacer: &mut Pacer) -> Result<(), CurveError> {
        if self.powers.is_empty() && !own.has_strength {
            return Ok(());
        }
        let middle: Vec<f64> = (0..self.levelled.first().map_or(0, Vec::len)).map(|row| self.middle(row)).collect();
        let mut fitted = Vec::with_capacity(self.raw.len());
        for (scan, raw) in self.raw.iter().enumerate() {
            fitted.push(self.against(&middle, scan, raw, own, kept)?);
            pacer.spend(raw.len() * (self.powers.len() + 2) * 8).await;
        }
        // the mean strength is 1 and the levels have the mean 0: the curve stays where the scans are
        let mean = fitted.iter().map(|(strength, _)| strength).sum::<f64>() / fitted.len() as f64;
        for (strength, _) in &mut fitted {
            *strength /= mean;
        }
        let count = fitted.len() as f64;
        let shared: Vec<f64> = (0..self.powers.len())
            .map(|power| fitted.iter().filter_map(|(_, level)| level.get(power)).sum::<f64>() / count)
            .collect();
        for (scan, (strength, level)) in fitted.into_iter().enumerate() {
            let own_level: Vec<f64> = level.iter().zip(&shared).map(|(level, shared)| level - strength * shared).collect();
            let beneath = |row: usize| -> f64 {
                own_level
                    .iter()
                    .zip(&self.powers)
                    .filter_map(|(factor, power)| Some(factor * power.get(row)?))
                    .sum()
            };
            let (Some(raw), Some(levelled)) = (self.raw.get(scan), self.levelled.get_mut(scan)) else {
                continue;
            };
            let mut sum = 0.0;
            for (row, (raw, levelled)) in raw.iter().zip(levelled.iter_mut()).enumerate() {
                let beneath = beneath(row);
                sum += beneath;
                *levelled = (raw - beneath) / strength;
            }
            if let (Some(of_scan), Some(level)) = (self.strengths.get_mut(scan), self.levels.get_mut(scan)) {
                *of_scan = strength;
                *level = sum / raw.len().max(1) as f64;
            }
        }
        Ok(())
    }

    /// The strength and the level that turn the `middle` into the scan `raw`.
    fn against(&self, middle: &[f64], scan: usize, raw: &[f64], own: &CombineSettings, kept: &Kept) -> Result<(f64, Vec<f64>), CurveError> {
        let rows: Vec<usize> = (0..raw.len())
            .filter(|row| raw.get(*row).is_some_and(|y| !y.is_nan()) && middle.get(*row).is_some_and(|y| !y.is_nan()))
            .filter(|row| !kept.is_dropped(scan, *row))
            .collect();
        let part = |values: &[f64]| -> Vec<f64> { rows.iter().filter_map(|row| values.get(*row).copied()).collect() };
        let mut columns: Vec<Vec<f64>> = self.powers.iter().map(|power| part(power)).collect();
        let mut y = part(raw);
        if own.has_strength {
            columns.push(part(middle));
        } else {
            y.iter_mut().zip(part(middle)).for_each(|(y, middle)| *y -= middle);
        }
        let mut factors = Qr::new(columns).ok_or(CurveError::Undetermined("the strength of a scan"))?.solve(&y);
        let strength = if own.has_strength { factors.pop().unwrap_or(f64::NAN) } else { 1.0 };
        if !strength.is_finite() || strength <= 0.0 {
            return Err(CurveError::Undetermined("the strength of a scan"));
        }
        Ok((strength, factors))
    }

    fn middle(&self, row: usize) -> f64 {
        median(&mut present(&self.levelled, row).map(|(_, y)| y).collect::<Vec<_>>()).unwrap_or(f64::NAN)
    }

    fn combined(self, x: &[f64], noise: &Noises, kept: Kept) -> Combined {
        let mut y = Vec::with_capacity(x.len());
        let mut error = Vec::with_capacity(x.len());
        let mut dropped = Vec::new();
        for (row, place) in x.iter().enumerate() {
            let values: Vec<(usize, f64)> = present(&self.levelled, row).filter(|(scan, _)| !kept.is_dropped(*scan, row)).collect();
            let weights: f64 = values.iter().map(|(scan, _)| noise.weight(*scan)).sum();
            let mean = values.iter().map(|(scan, y)| noise.weight(*scan) * y).sum::<f64>() / weights;
            if values.len() < 2 {
                y.push(f64::NAN);
                error.push(f64::NAN);
                continue;
            }
            let own = if kept.unsure.binary_search(&row).is_ok() {
                // the scatter of this row alone
                let squares: f64 = values.iter().map(|(scan, y)| noise.weight(*scan) * (y - mean) * (y - mean)).sum();
                libm::sqrt(squares / (values.len() - 1) as f64)
            } else {
                noise.at(row)
            };
            y.push(mean);
            error.push(own / libm::sqrt(weights));
            for (scan, value) in present(&self.levelled, row).filter(|(scan, _)| kept.is_dropped(*scan, row)) {
                dropped.push(Dropped { scan, row, x: *place, off: value - mean });
            }
        }
        let total: f64 = (0..self.raw.len()).map(|scan| noise.weight(scan)).sum();
        let usual = median(&mut noise.rows.clone()).unwrap_or(0.0);
        let scans = self.strengths.iter().zip(&self.levels).enumerate();
        let scans = scans.map(|(scan, (strength, level))| ScanUsed {
            strength: *strength,
            level: *level,
            noise: usual / libm::sqrt(noise.weight(scan)),
            weight: noise.weight(scan) / total,
        });
        Combined {
            y,
            error,
            scans: scans.collect(),
            levelled: self.levelled,
            dropped,
            unsure: kept.unsure,
        }
    }
}

/// The values of a row that are not missing, each with its scan.
fn present(scans: &[Vec<f64>], row: usize) -> impl Iterator<Item = (usize, f64)> + '_ {
    scans
        .iter()
        .enumerate()
        .filter_map(move |(scan, y)| y.get(row).filter(|y| !y.is_nan()).map(|y| (scan, *y)))
}

/// The noise of a value: that of its scan times that of its row.
#[derive(Debug, Default)]
struct Noises {
    /// The variance of each scan, over their mean.
    variances: Vec<f64>,
    /// The noise at each row, of a scan with the variance 1.
    rows: Vec<f64>,
}

impl Noises {
    /// From the differences of the scans, two by two: what they share, a band or a background, is in none of them.
    async fn read(x: &[f64], scans: &[Vec<f64>], window: usize, pacer: &mut Pacer) -> Self {
        let variances = variances(x, scans);
        pacer.spend(x.len() * scans.len() * 8).await;
        let length = scans.first().map_or(0, Vec::len);
        let largest = scans.iter().flatten().filter(|y| !y.is_nan()).fold(0.0_f64, |most, y| most.max(y.abs()));
        // each scan with the next, the last with the first
        let apart: Vec<Vec<f64>> = (0..scans.len())
            .filter_map(|scan| {
                let next = (scan + 1) % scans.len();
                let scale = libm::sqrt(variances.get(scan)? + variances.get(next)?);
                Some(scans.get(scan)?.iter().zip(scans.get(next)?).map(|(a, b)| (a - b) / scale).collect())
            })
            .collect();
        let mut rows = Vec::with_capacity(length);
        for row in 0..length {
            // a whole window at the ends too: fewer rows would read the noise worse
            let first = row.saturating_sub(window / 2).min(length.saturating_sub(window));
            let near = apart.iter().filter_map(|apart| apart.get(first..(first + window).min(length))).flatten();
            let near: Vec<f64> = near.copied().filter(|apart| !apart.is_nan()).collect();
            pacer.spend(near.len() * 8).await;
            rows.push(scatter(near).max(largest * ROUNDING));
        }
        Self { variances, rows }
    }

    fn weight(&self, scan: usize) -> f64 {
        self.variances.get(scan).map_or(0.0, |variance| 1.0 / variance)
    }

    fn at(&self, row: usize) -> f64 {
        self.rows.get(row).copied().unwrap_or(f64::NAN)
    }
}

/// The variance of each scan over their mean, from the scatter of its neighbouring points.
///
/// Not from how far the scans lie apart: a level that was not taken off would make the scan in the middle seem to have no
/// noise. The differences still count for the noise of the rows, and so for the error.
fn variances(x: &[f64], scans: &[Vec<f64>]) -> Vec<f64> {
    let variance = |scan: &Vec<f64>| {
        let (x, y): (Vec<f64>, Vec<f64>) = x.iter().zip(scan).filter(|(_, y)| !y.is_nan()).unzip();
        let noise = scatter(deviations(&x, &y));
        noise * noise
    };
    let own: Vec<f64> = scans.iter().map(variance).collect();
    let mean = own.iter().sum::<f64>() / own.len() as f64;
    if mean <= 0.0 {
        return vec![1.0; own.len()];
    }
    own.into_iter().map(|own| (own / mean).max(VARIANCE_SHARE_MIN)).collect()
}

/// Which values count.
#[derive(Debug, Default)]
struct Kept {
    /// Row and scan of each value left out, rising.
    dropped: Vec<(usize, usize)>,
    /// The rows where scans disagree and none is known to be wrong, rising.
    unsure: Vec<usize>,
}

impl Kept {
    fn of(scans: &[Vec<f64>], noise: &Noises, threshold: f64) -> Self {
        let mut kept = Self::default();
        for row in 0..scans.first().map_or(0, Vec::len) {
            let mut values: Vec<(usize, f64)> = present(scans, row).collect();
            let all = values.len();
            let before = kept.dropped.len();
            while let Some(at) = farthest(&values, noise, row, threshold) {
                // most of them have to agree on what the others are off from
                if (values.len() - 1) * 2 <= all || values.len() < SCANS_MIN {
                    kept.unsure.push(row);
                    kept.dropped.truncate(before);
                    break;
                }
                kept.dropped.push((row, values.swap_remove(at).0));
            }
        }
        kept.dropped.sort_unstable();
        kept
    }

    fn is_dropped(&self, scan: usize, row: usize) -> bool {
        self.dropped.binary_search(&(row, scan)).is_ok()
    }
}

/// The value farthest off the middle of all, where it is off by more than `threshold` times its noise.
fn farthest(values: &[(usize, f64)], noise: &Noises, row: usize, threshold: f64) -> Option<usize> {
    let middle = median(&mut values.iter().map(|(_, y)| *y).collect::<Vec<_>>())?;
    let of_middle = 1.0 + MEDIAN_VARIANCE / values.len() as f64;
    let off = |(scan, y): &(usize, f64)| (y - middle).abs() * libm::sqrt(noise.weight(*scan) / of_middle);
    let (at, off) = values.iter().map(off).enumerate().max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    (off > threshold * noise.at(row)).then_some(at)
}
