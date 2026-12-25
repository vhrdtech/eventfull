//! The noise of a curve, from the scatter of its neighbouring points.

use alloc::vec::Vec;

use crate::Curve;

/// From the median of absolute deviations to the standard deviation of normal noise.
const MEDIAN_TO_DEVIATION: f64 = 1.482_602_218_505_602;

/// The standard deviation of the noise of a curve, None for fewer than three points.
///
/// Each point is held against the straight line between its neighbours, and the median of these deviations is taken, so
/// bands and spikes hardly count. It holds for noise that is independent from point to point: **data that was smoothed
/// or resampled reads too low**, as its neighbours move together.
pub fn noise_of(curve: &Curve<'_>) -> Option<f64> {
    let points = curve.points(None);
    let deviations = deviations(&points.x, &points.y);
    (!deviations.is_empty()).then(|| scatter(deviations))
}

/// How far each inner point lies off the line between its neighbours, scaled to the deviation of one point.
pub(crate) fn deviations(x: &[f64], y: &[f64]) -> Vec<f64> {
    x.windows(3)
        .zip(y.windows(3))
        .filter_map(|(x, y)| match (x, y) {
            ([x0, x1, x2], [y0, y1, y2]) => {
                let after = (x1 - x0) / (x2 - x0);
                let before = 1.0 - after;
                let off = y1 - before * y0 - after * y2;
                Some(off / libm::sqrt(1.0 + before * before + after * after))
            }
            _ => None,
        })
        .collect()
}

/// The standard deviation of normal noise with the same median of absolute values, 0 for no values.
pub(crate) fn scatter(mut values: Vec<f64>) -> f64 {
    for v in &mut values {
        *v = v.abs();
    }
    median(&mut values).unwrap_or(0.0) * MEDIAN_TO_DEVIATION
}

/// The median, None for no values. It reorders them.
pub(crate) fn median(values: &mut [f64]) -> Option<f64> {
    let half = values.len() / 2;
    if values.is_empty() {
        return None;
    }
    let even = values.len().is_multiple_of(2);
    let (below, middle, _) = values.select_nth_unstable_by(half, f64::total_cmp);
    let middle = *middle;
    Some(match below.iter().copied().max_by(f64::total_cmp) {
        Some(before) if even => f64::midpoint(before, middle),
        _ => middle,
    })
}

/// How much neighbours move together, -1 to 1: near 0 for independent values. 0 where all are 0.
pub(crate) fn neighbour_correlation(values: &[f64]) -> f64 {
    let power: f64 = values.iter().map(|v| v * v).sum();
    let shared: f64 = values.windows(2).map(|pair| pair.iter().product::<f64>()).sum();
    if power > 0.0 { shared / power } else { 0.0 }
}
