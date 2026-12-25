//! A periodic ripple, such as interference in optics makes: found and taken away in a region.
//!
//! # How it is found, and why bands stay
//!
//! The region is described by a polynomial and one sine whose amplitude may change slowly along x. The period with the
//! least rest is taken. Points far off this description, such as bands, count less and less (Tukey's biweight), so a
//! band neither shapes the sine nor is shaped by it. Only the sine is taken away, so no value changes by more than the
//! amplitude there, and an area over whole periods hardly changes.
//!
//! A sine is taken for a ripple only where it explains far more than sines of the other periods do, where chance does
//! not explain it, and where it is seen in most periods of the region one by one: one band, or two, are not. The best period must also lie inside the
//! range searched, not at its edge: there it is the start of something slower or faster.
//!
//! **The limits.** Bands at even distances through the whole region are a ripple by every measure of this step. The wide
//! feet of strong bands can pass for a ripple about as high as the noise, so one below the noise is not taken unless
//! [RippleSettings::least] asks for it. A ripple whose period changes along x is found only where [RippleSettings::drift]
//! allows it, and then as a frequency that changes on a line.

use alloc::vec::Vec;

use crate::curve::{Points, taken};
use crate::error::{at_least, at_most, setting};
use crate::linalg::{Qr, dot};
use crate::noise::{deviations, median, neighbour_correlation, scatter};
use crate::polynomial::Span;
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError, Region};

/// The least number of periods in the region.
pub const PERIODS_MIN: usize = 4;

/// The most points of the region.
pub const RIPPLE_POINTS_MAX: usize = 1 << 16;

/// The most periods tried in one scan, each drift of a period counted.
pub const PERIODS_TRIED_MAX: usize = 8192;

/// The highest degree of the polynomial beneath the ripple.
pub const TREND_DEGREE_MAX: usize = 20;

/// The highest degree of the change of the amplitude along x.
pub const ENVELOPE_DEGREE_MAX: usize = 2;

/// The greatest change of the frequency from the middle of the region to an end, as a share.
pub const DRIFT_MAX: f64 = 0.8;

/// Steps of the scan past each end of the range of periods, to tell a best period inside it from one at its edge.
const STEPS_PAST: usize = 3;

/// Rounds of scanning and weighing.
const ROUNDS_MAX: usize = 8;

/// The first scan, the rounds and the last look at what was found, each about as long.
const STAGES: f64 = ROUNDS_MAX as f64 + 2.0;

/// The operations that taking a column from another takes for each point, roughly: twice a product and a difference.
const COLUMN_WORK: usize = 8;

/// Rounds of weighing between scans.
const WEIGH_ROUNDS: usize = 5;

/// Where Tukey's biweight gives a point no weight, in times of the scatter.
const BIWEIGHT_REACH: f64 = 4.685;

/// The chance, as a natural logarithm, below which noise does not explain the sine: one in a million.
const CHANCE_MAX: f64 = -13.8;

/// A period shows the ripple where its own points hold this share of it.
const SEEN_LEAST: f64 = 0.3;

/// The share of the periods that must show it.
const SEEN_SHARE: f64 = 0.7;

/// Where and what kind of ripple is looked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RippleSettings {
    region: Region,
    shortest: f64,
    longest: f64,
    trend: Option<usize>,
    envelope: usize,
    drift: f64,
    least: f64,
}

impl RippleSettings {
    /// A ripple in `region` with a period from `shortest` to `longest`, in the unit of x.
    ///
    /// The region must hold [PERIODS_MIN] of the longest period.
    pub fn new(region: Region, shortest: f64, longest: f64) -> Result<Self, CurveError> {
        setting("the shortest period", shortest, shortest.is_finite() && shortest > 0.0, "more than 0")?;
        let fits = longest > shortest && longest * PERIODS_MIN as f64 <= region.to() - region.from();
        setting("the longest period", longest, fits, "past the shortest and at most a quarter of the region")?;
        Ok(Self {
            region,
            shortest,
            longest,
            trend: None,
            envelope: 1,
            drift: 0.0,
            least: 1.0,
        })
    }

    /// The degree of the polynomial beneath the ripple, at most [TREND_DEGREE_MAX].
    ///
    /// Unless set, it is one per longest period in the region, 3 at least: it follows bends of two such periods.
    pub fn trend(self, degree: usize) -> Result<Self, CurveError> {
        at_most("degrees of the trend", degree, TREND_DEGREE_MAX)?;
        Ok(Self { trend: Some(degree), ..self })
    }

    /// How the amplitude changes along x: 0 not at all, 1 on a line, 2 on a parabola. 1 unless set.
    pub fn envelope(self, degree: usize) -> Result<Self, CurveError> {
        at_most("degrees of the envelope", degree, ENVELOPE_DEGREE_MAX)?;
        Ok(Self { envelope: degree, ..self })
    }

    /// The least mean amplitude in times of the noise of single points, 0 or more; 1 unless set.
    pub fn least(self, noises: f64) -> Result<Self, CurveError> {
        setting("the least amplitude", noises, noises.is_finite() && noises >= 0.0, "0 or more")?;
        Ok(Self { least: noises, ..self })
    }

    /// Lets the frequency change on a line along x, by at most this share from the middle of the region to an end: 0 to
    /// [DRIFT_MAX], 0 unless set. The period stays inside its range everywhere.
    pub fn drift(self, share: f64) -> Result<Self, CurveError> {
        setting("the drift", share, (0.0..=DRIFT_MAX).contains(&share), "0 to 0.8")?;
        Ok(Self { drift: share, ..self })
    }
}

/// A ripple that was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ripple {
    /// Its period in the unit of x, at the middle of the region where it drifts.
    // spirit-level: allow(C0033, C0018) a length along x, whose unit is the one of the caller and not known here
    pub period: f64,
    /// Its period at the start and at the end of the region, both [Self::period] where no drift was allowed.
    // spirit-level: allow(C0033) a length along x, whose unit is the one of the caller and not known here
    pub period_at_ends: [f64; 2],
    /// Its mean amplitude over the region, half of what lies between top and bottom.
    pub amplitude: f64,
    /// Its amplitude at the start and at the end of the region.
    pub amplitude_at_ends: [f64; 2],
    /// The share of the periods that show it one by one, 0.7 at least.
    pub seen: f64,
}

/// A curve without its ripple.
#[derive(Debug, Clone, PartialEq)]
pub struct Unrippled {
    /// The curve less the ripple; the curve as it was where none was found.
    pub y: Vec<f64>,
    /// What was taken away, 0 outside the region, NaN where the cell is missing. It fades in and out over half a period
    /// at an end of the region inside the curve, so that no step is left there.
    pub removed: Vec<f64>,
    /// The ripple, None where the region shows none.
    pub found: Option<Ripple>,
}

/// Finds a periodic ripple in a region of a curve and takes it away.
pub fn remove_ripple(curve: &Curve<'_>, settings: &RippleSettings) -> Result<Unrippled, CurveError> {
    in_one_go(|pacer| ripple(curve, settings, pacer))
}

/// [remove_ripple] in short turns.
pub fn remove_ripple_in_turns(curve: &Curve<'_>, settings: &RippleSettings) -> Run<Unrippled> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), *settings);
    Run::new(|pacer| async move { ripple(&Curve::new(&x, &y)?, &settings, pacer).await })
}

async fn ripple(curve: &Curve<'_>, settings: &RippleSettings, mut pacer: Pacer) -> Result<Unrippled, CurveError> {
    let points = curve.points(Some(settings.region));
    at_most("points in the region", points.x.len(), RIPPLE_POINTS_MAX)?;
    let width = match (points.x.first(), points.x.last()) {
        (Some(first), Some(last)) => last - first,
        _ => 0.0,
    };
    at_least(
        "of the longest periods in the region's points",
        libm::floor(width / settings.longest + 0.01) as usize,
        PERIODS_MIN,
    )?;
    let spacing = points.spacing();
    setting(
        "the shortest period",
        settings.shortest,
        settings.shortest >= 4.0 * spacing,
        "at least 4 points long",
    )?;
    let trend = settings
        .trend
        .unwrap_or_else(|| (libm::round(width / settings.longest) as usize).clamp(3, TREND_DEGREE_MAX));
    let unknowns = trend + 1 + 2 * (settings.envelope + 1);
    at_least("points in the region", points.x.len(), 2 * unknowns)?;

    let search = Search::new(&points, settings, trend, width)?;
    let least = settings.least * scatter(deviations(&points.x, &points.y));
    let Some((sine, found)) = search.run(&mut pacer).await?.filter(|(_, found)| found.amplitude >= least) else {
        return Ok(Unrippled {
            y: curve.y().to_vec(),
            removed: taken(curve.y(), curve.y()),
            found: None,
        });
    };
    let y: Vec<f64> = curve
        .x()
        .iter()
        .zip(curve.y())
        .map(|(x, y)| {
            if settings.region.contains(*x) {
                y - sine.at(*x) * fade(curve, settings.region, found.period_at_ends, *x)
            } else {
                *y
            }
        })
        .collect();
    Ok(Unrippled { removed: taken(curve.y(), &y), y, found: Some(found) })
}

/// 1 inside the region, falling to 0 over half a period at each end that is not the curve's own.
fn fade(curve: &Curve<'_>, region: Region, periods: [f64; 2], x: f64) -> f64 {
    let ramp = |inside: f64, period: f64, free: bool| {
        if free || inside >= period / 2.0 {
            1.0
        } else {
            (1.0 - libm::cos(core::f64::consts::TAU * inside / period)) / 2.0
        }
    };
    let starts = curve.x().first().is_some_and(|first| *first >= region.from());
    let ends = curve.x().last().is_some_and(|last| *last <= region.to());
    let [first, last] = periods;
    ramp(x - region.from(), first, starts) * ramp(region.to() - x, last, ends)
}

/// How often a sine turns along x.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// The frequency at the middle.
    // spirit-level: allow(C0033) turns per unit of x, whose unit is the one of the caller and not known here
    frequency: f64,
    /// The change of the frequency from the middle to the end, as a share.
    drift: f64,
    middle: f64,
    half: f64,
}

impl Pace {
    /// The turns from the middle to `x`.
    fn turns(&self, x: f64) -> f64 {
        let off = x - self.middle;
        self.frequency * off * (1.0 + self.drift * off / (2.0 * self.half))
    }

    /// The frequency at the start and at the end.
    fn at_ends(&self) -> [f64; 2] {
        [self.frequency * (1.0 - self.drift), self.frequency * (1.0 + self.drift)]
    }
}

/// A sine with an amplitude that changes along x.
struct Sine {
    pace: Pace,
    span: Span,
    /// The factors of the cosine's envelope, then those of the sine's.
    factors: Vec<f64>,
}

impl Sine {
    fn parts(&self, x: f64) -> [f64; 2] {
        let (cosine, sine) = self.factors.split_at(self.factors.len() / 2);
        let mut row = [0.0; ENVELOPE_DEGREE_MAX + 1];
        self.span.basis(x, &mut row);
        [dot(&row, cosine), dot(&row, sine)]
    }

    fn at(&self, x: f64) -> f64 {
        let [cosine, sine] = self.parts(x);
        let (s, c) = libm::sincos(core::f64::consts::TAU * self.pace.turns(x));
        cosine * c + sine * s
    }

    fn amplitude(&self, x: f64) -> f64 {
        let [cosine, sine] = self.parts(x);
        libm::hypot(cosine, sine)
    }
}

/// The description at one period.
struct Described {
    sine: Sine,
    /// The points less the polynomial.
    above: Vec<f64>,
    /// The points less polynomial and sine.
    rest: Vec<f64>,
}

/// The best of all paces tried.
struct Scanned {
    pace: Pace,
    /// What its sine explains.
    most: f64,
    /// What a usual pace's sine explains.
    usual: f64,
}

struct Search<'a> {
    points: &'a Points,
    span: Span,
    trend: Vec<Vec<f64>>,
    envelope: usize,
    /// The least and the greatest frequency asked for.
    range: [f64; 2],
    /// The steps of the scan in frequency and in drift, 0 for no drift.
    steps: [f64; 2],
    tried: Vec<Pace>,
}

impl<'a> Search<'a> {
    fn new(points: &'a Points, settings: &RippleSettings, trend: usize, width: f64) -> Result<Self, CurveError> {
        // Six steps per resolved frequency: the best period is never missed between two.
        let step = 1.0 / (6.0 * width);
        let [lowest, highest] = [1.0 / settings.longest, 1.0 / settings.shortest];
        let span = Span::of(&points.x);
        let half = width / 2.0;
        let middle = points.x.first().copied().unwrap_or(0.0) + half;
        // One step of the drift moves the sine at the ends by a quarter of a turn at the shortest period.
        let drift_step = 1.0 / (width * highest);
        let frequencies = libm::ceil((highest - lowest) / step) as usize + 1 + 2 * STEPS_PAST;
        let drifts = libm::floor(settings.drift / drift_step) as usize;
        at_most("periods to try", frequencies.saturating_mul(2 * drifts + 1), PERIODS_TRIED_MAX)?;
        let past = STEPS_PAST as f64 * step;
        let mut tried = Vec::new();
        for i in 0..frequencies {
            let frequency = lowest - past + i as f64 * step;
            for j in 0..=2 * drifts {
                let drift = (j as f64 - drifts as f64) * drift_step;
                let pace = Pace { frequency, drift, middle, half };
                if pace.at_ends().iter().all(|end| *end >= lowest - past && *end <= highest + past) {
                    tried.push(pace);
                }
            }
        }
        Ok(Self {
            points,
            span,
            trend: span.columns(&points.x, trend),
            envelope: settings.envelope,
            range: [lowest, highest],
            steps: [step, if drifts > 0 { drift_step } else { 0.0 }],
            tried,
        })
    }

    /// Whether the pace stays in the range asked for, to within half a step of the scan.
    fn is_inside(&self, pace: Pace) -> bool {
        let ([step, _], [lowest, highest]) = (self.steps, self.range);
        pace.at_ends().iter().all(|end| *end >= lowest - step / 2.0 && *end <= highest + step / 2.0)
    }

    /// The best pace and the weights of the points, scanned and weighed until the pace stays; None where a fit fails.
    async fn settle(&self, pacer: &mut Pacer) -> Option<(Scanned, Vec<f64>)> {
        let mut weights = alloc::vec![1.0; self.points.x.len()];
        pacer.enter(0.0, 1.0 / STAGES);
        for _ in 0..WEIGH_ROUNDS {
            pacer.spend(self.describing()).await;
            weights = biweights(&self.less_trend(&weights)?);
        }
        let mut best = self.scan(&self.points.y, &weights, pacer).await?;
        for round in 1..=ROUNDS_MAX {
            pacer.enter(round as f64 / STAGES, (round + 1) as f64 / STAGES);
            let pace = self.refine(best.pace, &weights, pacer).await;
            for _ in 0..WEIGH_ROUNDS {
                pacer.spend(self.describing()).await;
                let rest = self.describe(pace, &weights)?.rest;
                let slow = biweights(&self.averaged(&rest, 0.25 / pace.frequency));
                weights = biweights(&rest).iter().zip(&slow).map(|(quick, slow)| quick * slow).collect();
            }
            let before = best.pace;
            best = self.scan(&self.points.y, &weights, pacer).await?;
            let [step, drift_step] = self.steps;
            let stays = (best.pace.frequency - before.frequency).abs() < step / 2.0;
            if stays && (best.pace.drift - before.drift).abs() <= drift_step / 2.0 {
                break;
            }
        }
        Some((best, weights))
    }

    /// The sine and its figures; None where there is no ripple.
    async fn run(&self, pacer: &mut Pacer) -> Result<Option<(Sine, Ripple)>, CurveError> {
        let undetermined = CurveError::Undetermined("the ripple");
        let (best, weights) = self.settle(pacer).await.ok_or(undetermined)?;
        pacer.enter((STAGES - 1.0) / STAGES, 1.0);
        let pace = self.refine(best.pace, &weights, pacer).await;
        if !self.is_inside(pace) {
            return Ok(None);
        }
        let described = self.describe(pace, &weights).ok_or(undetermined)?;
        let seen = self.seen(&described, &weights);
        // The chance that one of the periods explains this much where all explain as those of the rest do, which holds the
        // noise and the feet of bands.
        let usual = self.scan(&described.rest, &weights, pacer).await.ok_or(undetermined)?.usual;
        let among_periods = libm::log(self.tried.len() as f64) - if usual > 0.0 { best.most / usual } else { f64::INFINITY };
        let among_points = self.chance(&described, &weights).ok_or(undetermined)?;
        if among_periods.max(among_points) > CHANCE_MAX || seen < SEEN_SHARE {
            return Ok(None);
        }
        let sine = described.sine;
        let amplitudes: Vec<f64> = self.points.x.iter().map(|x| sine.amplitude(*x)).collect();
        let found = Ripple {
            period: 1.0 / pace.frequency,
            period_at_ends: pace.at_ends().map(|frequency| 1.0 / frequency),
            amplitude: amplitudes.iter().sum::<f64>() / amplitudes.len() as f64,
            amplitude_at_ends: [
                amplitudes.first().copied().unwrap_or(0.0),
                amplitudes.last().copied().unwrap_or(0.0),
            ],
            seen,
        };
        Ok(Some((sine, found)))
    }

    /// The mean of `rest` over the points within `reach` of each: what is left of the wide foot of a band shows there
    /// long before it stands out of the noise of single points.
    fn averaged(&self, rest: &[f64], reach: f64) -> Vec<f64> {
        let x = &self.points.x;
        let mut sums = Vec::with_capacity(rest.len() + 1);
        sums.push(0.0);
        sums.extend(rest.iter().scan(0.0, |sum, rest| {
            *sum += rest;
            Some(*sum)
        }));
        let sum = |row: usize| sums.get(row).copied().unwrap_or(0.0);
        let (mut from, mut to) = (0, 0);
        x.iter()
            .map(|at| {
                while x.get(from).is_some_and(|x| *x < at - reach) {
                    from += 1;
                }
                while x.get(to).is_some_and(|x| *x <= at + reach) {
                    to += 1;
                }
                (sum(to) - sum(from)) / (to - from).max(1) as f64
            })
            .collect()
    }

    fn weighted_trend(&self, weights: &[f64]) -> Vec<Vec<f64>> {
        self.trend.iter().map(|column| weighted(column, weights)).collect()
    }

    /// The points less the weighted polynomial.
    fn less_trend(&self, weights: &[f64]) -> Option<Vec<f64>> {
        let factors = Qr::new(self.weighted_trend(weights))?.solve(&weighted(&self.points.y, weights));
        Some(less(&self.points.y, &self.trend, &factors))
    }

    /// The columns of the sine at `pace`, its amplitude of `degree`.
    fn sine_columns(&self, pace: Pace, degree: usize) -> Vec<Vec<f64>> {
        let envelope = self.span.columns(&self.points.x, degree);
        let turns = self.points.x.iter().map(|x| libm::sincos(core::f64::consts::TAU * pace.turns(*x)));
        let (sines, cosines): (Vec<f64>, Vec<f64>) = turns.unzip();
        let times = |wave: &[f64]| -> Vec<Vec<f64>> {
            envelope.iter().map(|column| column.iter().zip(wave).map(|(a, b)| a * b).collect()).collect()
        };
        let mut columns = times(&cosines);
        columns.extend(times(&sines));
        columns
    }

    /// The pace whose sine of one amplitude explains most of what the polynomial leaves of `y`.
    async fn scan(&self, y: &[f64], weights: &[f64], pacer: &mut Pacer) -> Option<Scanned> {
        let trend = Qr::new(self.weighted_trend(weights))?;
        let mut rest = weighted(y, weights);
        trend.project_out(&mut rest);
        let explained = |pace: &Pace| {
            let columns = self.sine_columns(*pace, 0).into_iter().map(|column| {
                let mut column = weighted(&column, weights);
                trend.project_out(&mut column);
                column
            });
            Qr::new(columns.collect()).map_or(0.0, |sine| {
                let parts = sine.project_out(&mut rest.clone());
                dot(&parts, &parts)
            })
        };
        // Two columns, each less the polynomial's.
        let work = self.points.x.len() * COLUMN_WORK * 2 * (self.trend.len() + 2);
        let mut all = Vec::with_capacity(self.tried.len());
        for pace in &self.tried {
            pacer.reach(all.len() as f64 / self.tried.len() as f64);
            pacer.spend(work).await;
            all.push(explained(pace));
        }
        let (best, most) = all.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))?;
        // The power of noise falls off exponentially, so its mean is its median over ln 2.
        let usual = median(&mut all)? / core::f64::consts::LN_2;
        Some(Scanned { pace: *self.tried.get(best)?, most, usual })
    }

    /// The operations of one description, roughly: each column less those before it.
    fn describing(&self) -> usize {
        let columns = self.trend.len() + 2 * (self.envelope + 1);
        self.points.x.len() * COLUMN_WORK * columns * columns / 2
    }

    /// The best pace within a step of `near`, in frequency and drift by turns.
    async fn refine(&self, near: Pace, weights: &[f64], pacer: &mut Pacer) -> Pace {
        let mut pace = near;
        let [step, drift_step] = self.steps;
        for _ in 0..if drift_step > 0.0 { 3 } else { 1 } {
            let to_frequency = |frequency| Pace { frequency, ..pace };
            pace.frequency = self.least(pace.frequency, step, to_frequency, weights, pacer).await;
            if drift_step > 0.0 {
                let to_drift = |drift| Pace { drift, ..pace };
                pace.drift = self.least(pace.drift, drift_step, to_drift, weights, pacer).await;
            }
        }
        pace
    }

    /// Where the pace that `to_pace` makes of a number leaves least, within `reach` of `near`, by golden sections.
    async fn least(&self, near: f64, reach: f64, to_pace: impl Fn(f64) -> Pace, weights: &[f64], pacer: &mut Pacer) -> f64 {
        const GOLDEN: f64 = 0.618_033_988_749_894_8;
        let cost = |at: f64| {
            let rest = self.describe(to_pace(at), weights).map(|described| weighted(&described.rest, weights));
            rest.map_or(f64::INFINITY, |rest| dot(&rest, &rest))
        };
        let (mut low, mut high) = (near - reach, near + reach);
        let (mut a, mut b) = (high - GOLDEN * (high - low), low + GOLDEN * (high - low));
        pacer.spend(2 * self.describing()).await;
        let (mut cost_a, mut cost_b) = (cost(a), cost(b));
        for _ in 0..16 {
            pacer.spend(self.describing()).await;
            if cost_a < cost_b {
                (high, b, cost_b) = (b, a, cost_a);
                a = high - GOLDEN * (high - low);
                cost_a = cost(a);
            } else {
                (low, a, cost_a) = (a, b, cost_b);
                b = low + GOLDEN * (high - low);
                cost_b = cost(b);
            }
        }
        f64::midpoint(low, high)
    }

    /// Polynomial and sine fitted together; None where the points do not determine them.
    fn describe(&self, pace: Pace, weights: &[f64]) -> Option<Described> {
        let sine = self.sine_columns(pace, self.envelope);
        let mut columns = self.weighted_trend(weights);
        columns.extend(sine.iter().map(|column| weighted(column, weights)));
        let mut factors = Qr::new(columns)?.solve(&weighted(&self.points.y, weights));
        let of_sine = factors.split_off(self.trend.len());
        let above = less(&self.points.y, &self.trend, &factors);
        Some(Described {
            rest: less(&above, &sine, &of_sine),
            above,
            sine: Sine { pace, span: self.span, factors: of_sine },
        })
    }

    /// The logarithm of the chance that noise explains as much as the sine does, at any of the periods tried.
    fn chance(&self, described: &Described, weights: &[f64]) -> Option<f64> {
        let without = weighted(&self.less_trend(weights)?, weights);
        let with = weighted(&described.rest, weights);
        let (without, power) = (dot(&without, &without), dot(&with, &with));
        if power <= 0.0 {
            return Some(if without > 0.0 { f64::NEG_INFINITY } else { 0.0 });
        }
        // Points that move together count as fewer independent ones.
        let together = neighbour_correlation(&with).clamp(0.0, 0.99);
        let independent = weights.iter().sum::<f64>() * (1.0 - together) / (1.0 + together);
        let left = (independent - (self.trend.len() + 2 * (self.envelope + 1)) as f64).max(0.0);
        Some(libm::log(self.tried.len() as f64) - left / 2.0 * libm::log(without / power))
    }

    /// The share of the periods whose own points show the sine; periods mostly under bands are left out.
    fn seen(&self, described: &Described, weights: &[f64]) -> f64 {
        let (mut shown, mut periods) = (0, 0);
        let mut rows = self.points.x.iter().zip(&described.above).zip(weights).peekable();
        let turns = |x: f64| described.sine.pace.turns(x);
        let start = self.points.x.first().map_or(0.0, |x| turns(*x));
        let mut period = 0.0;
        while rows.peek().is_some() {
            let (mut both, mut power, mut weight, mut count) = (0.0, 0.0, 0.0, 0);
            while let Some(((x, above), w)) = rows.next_if(|((x, _), _)| turns(**x) - start < period + 1.0) {
                let sine = described.sine.at(*x);
                both += w * sine * above;
                power += w * sine * sine;
                weight += w;
                count += 1;
            }
            period += 1.0;
            if count >= 3 && weight >= 0.5 * f64::from(count) && power > 0.0 {
                periods += 1;
                shown += usize::from(both / power > SEEN_LEAST);
            }
        }
        if periods < PERIODS_MIN - 1 {
            0.0
        } else {
            shown as f64 / periods as f64
        }
    }
}

/// `column` times the square roots of `weights`.
fn weighted(column: &[f64], weights: &[f64]) -> Vec<f64> {
    column.iter().zip(weights).map(|(cell, w)| cell * libm::sqrt(*w)).collect()
}

/// `y` less the sum of the columns times their factors.
fn less(y: &[f64], columns: &[Vec<f64>], factors: &[f64]) -> Vec<f64> {
    let mut rest = y.to_vec();
    for (column, factor) in columns.iter().zip(factors) {
        rest.iter_mut().zip(column).for_each(|(rest, cell)| *rest -= factor * cell);
    }
    rest
}

/// Tukey's biweight of each rest: 1 at 0, none far off.
fn biweights(rest: &[f64]) -> Vec<f64> {
    let reach = BIWEIGHT_REACH * scatter(rest.to_vec());
    rest.iter()
        .map(|rest| {
            let share = if reach > 0.0 { (rest / reach).abs() } else { 0.0 };
            if share < 1.0 {
                (1.0 - share * share) * (1.0 - share * share)
            } else {
                0.0
            }
        })
        .collect()
}
