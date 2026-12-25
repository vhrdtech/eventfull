//! Spikes: a few points far above their neighbours, found, replaced and listed.
//!
//! # What is a spike, and which bands survive
//!
//! A spike is at most [SpikeSettings::width] rows wide. A curve is opened (the greatest of the least of each window)
//! twice: with a window one row wider than a spike, which takes away all that is narrower, and with one four times
//! that. A row is a spike where the first opening takes away more than [SpikeSettings::threshold] times the local noise,
//! and at least [SpikeSettings::share] of what the second takes away. A band is not: the narrow opening takes only its
//! tip.
//!
//! **The limit.** A band with one top survives when its full width at half its height is at least `width + 1` rows, 3
//! rows with the default settings: a window that wide fits into its upper half, so the narrow opening takes at most
//! half its height. A narrower band looks the same as a spike in one curve and is taken away; only a second measurement
//! tells them apart. At an end of the curve half of that holds, as only half a band is there. Read [Despiked::spikes] before the result is trusted, or set `width` to 1 where bands are sampled
//! by few points. A weak band near the noise can lose single high points, never more than the noise adds.

use alloc::vec::Vec;
use core::ops::Range;

use crate::curve::taken;
use crate::error::{at_least, positive, setting};
use crate::noise::{deviations, scatter};
use crate::turns::{Pacer, Run, in_one_go};
use crate::{Curve, CurveError};

/// The widest spike in rows.
pub const SPIKE_WIDTH_MAX: usize = 32;

/// The most times a curve is searched again after spikes were replaced.
pub const SPIKE_PASSES_MAX: usize = 8;

/// Rows on both sides of a block whose scatter is the block's noise.
const NOISE_REACH: usize = 50;

/// The least local noise, as a share of the noise of the whole curve: a stretch of equal values is not free of noise.
const NOISE_LEAST_SHARE: f64 = 0.2;

/// A neighbour of a spike goes with it when it stands out by this many times the noise.
const WING_THRESHOLD: f64 = 3.0;

/// Which way spikes point.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Direction {
    /// Above the curve, as cosmic rays on a detector are.
    #[default]
    Up,
    /// Below the curve.
    Down,
    /// Both.
    Both,
}

/// How spikes are found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpikeSettings {
    width: usize,
    threshold: f64,
    share: f64,
    direction: Direction,
}

impl Default for SpikeSettings {
    /// Upward spikes of at most 2 rows, 8 times the noise, that hold 0.7 of the height.
    fn default() -> Self {
        Self { width: 2, threshold: 8.0, share: 0.7, direction: Direction::Up }
    }
}

impl SpikeSettings {
    /// The widest spike in rows, 1 to [SPIKE_WIDTH_MAX]. A band at least one row wider at half its height survives.
    pub fn width(self, rows: usize) -> Result<Self, CurveError> {
        setting("the width of a spike", rows as f64, (1..=SPIKE_WIDTH_MAX).contains(&rows), "1 to 32 rows")?;
        Ok(Self { width: rows, ..self })
    }

    /// The least height of a spike in times of the local noise, more than 0.
    pub fn threshold(self, noises: f64) -> Result<Self, CurveError> {
        let threshold = positive("the threshold of a spike", noises)?;
        Ok(Self { threshold, ..self })
    }

    /// How much of the height must be gone just beside the spike, 0.6 to 1. Below 0.6 a narrow band would go too.
    pub fn share(self, share: f64) -> Result<Self, CurveError> {
        setting("the share of a spike", share, (0.6..=1.0).contains(&share), "0.6 to 1")?;
        Ok(Self { share, ..self })
    }

    /// Which way spikes point.
    pub fn direction(self, direction: Direction) -> Self {
        Self { direction, ..self }
    }
}

/// A spike that was replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct Spike {
    /// Its rows; a missing cell among them stays missing.
    pub rows: Range<usize>,
    /// The x of its highest point.
    pub x: f64,
    /// How far that point stood above what replaced it, negative for a spike that points down.
    pub height: f64,
}

/// A curve without its spikes.
#[derive(Debug, Clone, PartialEq)]
pub struct Despiked {
    /// The curve, a straight line where a spike was.
    pub y: Vec<f64>,
    /// What was taken away per row, 0 outside the spikes, NaN where the cell is missing.
    pub removed: Vec<f64>,
    /// The spikes by rising x.
    pub spikes: Vec<Spike>,
    /// The noise of the whole curve that the threshold was held against; the noise near a spike may differ.
    pub noise: f64,
}

/// Finds the spikes of a curve and replaces each by the straight line between its neighbours.
///
/// The [module](self) says what a spike is and which bands survive. Widths are in rows, whatever the spacing of x.
///
/// ```
/// use eventfull_curve::{Curve, SpikeSettings, remove_spikes};
///
/// let x: Vec<f64> = (0..50).map(f64::from).collect();
/// let mut y: Vec<f64> = x.iter().map(|x| 0.1 * x).collect();
/// y[20] += 40.0;
/// let clean = remove_spikes(&Curve::new(&x, &y)?, &SpikeSettings::default())?;
/// assert_eq!(clean.spikes[0].rows, 20..21);
/// assert!((clean.y[20] - 2.0).abs() < 1e-12);
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
pub fn remove_spikes(curve: &Curve<'_>, settings: &SpikeSettings) -> Result<Despiked, CurveError> {
    in_one_go(|pacer| despike(curve, settings, pacer))
}

/// [remove_spikes] in short turns.
pub fn remove_spikes_in_turns(curve: &Curve<'_>, settings: &SpikeSettings) -> Run<Despiked> {
    let (x, y, settings) = (curve.x().to_vec(), curve.y().to_vec(), *settings);
    Run::new(|pacer| async move { despike(&Curve::new(&x, &y)?, &settings, pacer).await })
}

async fn despike(curve: &Curve<'_>, settings: &SpikeSettings, mut pacer: Pacer) -> Result<Despiked, CurveError> {
    let points = curve.points(None);
    at_least("points", points.x.len(), 2 * settings.width + 3)?;
    let noise = scatter(deviations(&points.x, &points.y));
    let mut y = points.y.clone();
    // Two windows, the wide one four times the other, each passed over twice.
    let work = points.x.len() * 10 * (settings.width + 1);
    for passes in 0..SPIKE_PASSES_MAX {
        pacer.reach(passes as f64 / SPIKE_PASSES_MAX as f64);
        let mut found = false;
        if settings.direction != Direction::Down {
            pacer.spend(work).await;
            found |= pass(&points.x, &mut y, noise, settings);
        }
        if settings.direction != Direction::Up {
            pacer.spend(work).await;
            let mut turned: Vec<f64> = y.iter().map(|y| -y).collect();
            found |= pass(&points.x, &mut turned, noise, settings);
            y = turned.iter().map(|y| -y).collect();
        }
        if !found {
            break;
        }
    }
    let mut clean = curve.y().to_vec();
    for (row, y) in points.rows.iter().zip(&y) {
        if let Some(cell) = clean.get_mut(*row) {
            *cell = *y;
        }
    }
    let removed = taken(curve.y(), &clean);
    let spikes = list(curve, &removed);
    Ok(Despiked { y: clean, removed, spikes, noise })
}

/// The runs of rows where something was taken away.
fn list(curve: &Curve<'_>, removed: &[f64]) -> Vec<Spike> {
    let mut spikes: Vec<Spike> = Vec::new();
    // The end of the last spike, moved over the missing cells after it.
    let mut open_until = 0;
    for (row, (x, height)) in curve.x().iter().zip(removed).enumerate() {
        if height.is_nan() {
            open_until += usize::from(open_until == row);
        }
        if height.is_nan() || height.abs() <= 0.0 {
            continue;
        }
        match spikes.last_mut() {
            Some(last) if open_until == row => {
                last.rows.end = row + 1;
                if height.abs() > last.height.abs() {
                    (last.x, last.height) = (*x, *height);
                }
            }
            _ => spikes.push(Spike { rows: row..row + 1, x: *x, height: *height }),
        }
        open_until = row + 1;
    }
    spikes
}

/// Replaces the upward spikes of `y` once; whether there were any.
fn pass(x: &[f64], y: &mut [f64], noise: f64, settings: &SpikeSettings) -> bool {
    let narrow = above_opening(y, settings.width + 1);
    let wide = above_opening(y, 4 * (settings.width + 1) + 1);
    let noises = local_noise(x, y, noise);
    let rows = || narrow.iter().zip(&wide).zip(&noises);
    // The arithmetic of a curve without noise leaves the last digits, which are no spikes.
    let digits = y.iter().fold(0.0_f64, |most, y| most.max(y.abs())) * 1e-12;
    let core: Vec<bool> = rows()
        .map(|((narrow, wide), noise)| *narrow > (settings.threshold * noise).max(digits) && *narrow >= settings.share * wide)
        .collect();
    let wing: Vec<bool> = rows()
        .map(|((narrow, wide), noise)| *narrow > (WING_THRESHOLD * noise).max(digits) && *narrow >= settings.share * wide)
        .collect();
    let mut found = false;
    let mut row = 0;
    while let Some(ahead) = core.get(row..).and_then(|rest| rest.iter().position(|spike| *spike)) {
        let at = row + ahead;
        let before = wing.get(row..at).map_or(0, |rows| rows.iter().rev().take_while(|wing| **wing).count());
        let after = wing.get(at..).map_or(0, |rows| rows.iter().take_while(|wing| **wing).count());
        found |= bridge(x, y, at - before..at + after.max(1));
        row = at + after.max(1);
    }
    found
}

/// Puts the straight line between the neighbours of `rows` in their place; false where there are no neighbours.
fn bridge(x: &[f64], y: &mut [f64], rows: Range<usize>) -> bool {
    let point = |row: usize| Some((*x.get(row)?, *y.get(row)?));
    let before = rows.start.checked_sub(1).and_then(point);
    let (from, to) = match (before, point(rows.end)) {
        (Some(from), Some(to)) => (from, to),
        (Some(only), None) | (None, Some(only)) => (only, only),
        (None, None) => return false,
    };
    let slope = if to.0 > from.0 { (to.1 - from.1) / (to.0 - from.0) } else { 0.0 };
    let (Some(x), Some(y)) = (x.get(rows.clone()), y.get_mut(rows)) else {
        return false;
    };
    x.iter().zip(y).for_each(|(x, y)| *y = from.1 + slope * (x - from.0));
    true
}

/// How far each value stands above the opening of `y` with a window of `width` rows.
///
/// The curve is mirrored at its ends: a slope that ends there is then half a band, not a spike.
fn above_opening(y: &[f64], width: usize) -> Vec<f64> {
    let pad = width.min(y.len().saturating_sub(1));
    let mirrored: Vec<f64> = (1..=pad)
        .rev()
        .chain(0..y.len())
        .chain((y.len() - 1 - pad..y.len() - 1).rev())
        .map(|row| y.get(row).copied().unwrap_or(f64::INFINITY))
        .collect();
    let least: Vec<f64> = mirrored.windows(width).map(|w| w.iter().copied().fold(f64::INFINITY, f64::min)).collect();
    y.iter()
        .enumerate()
        .map(|(row, y)| {
            let last = row + pad;
            let windows = (last + 1).saturating_sub(width)..(last + 1).min(least.len());
            y - least.get(windows).unwrap_or_default().iter().copied().fold(f64::NEG_INFINITY, f64::max)
        })
        .collect()
}

/// The noise about each row, from the rows around it.
fn local_noise(x: &[f64], y: &[f64], whole: f64) -> Vec<f64> {
    let deviations = deviations(x, y);
    let mut noises = Vec::with_capacity(y.len());
    while noises.len() < y.len() {
        let start = noises.len();
        let end = (start + NOISE_REACH).min(y.len());
        let near = start.saturating_sub(NOISE_REACH).min(deviations.len())..(end + NOISE_REACH).min(deviations.len());
        let noise = scatter(deviations.get(near).unwrap_or_default().to_vec()).max(NOISE_LEAST_SHARE * whole);
        noises.resize(end, noise);
    }
    noises
}

const _: () = assert!(SPIKE_WIDTH_MAX == 32, "the refusal's text names the limit");
