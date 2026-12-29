//! How the bands of a fit go together, as the contract carries it.

use eventfull_curve::Fit;
use eventfull_step_api::BandPair;

/// The correlations of every two bands of `fit`, for `band_pairs` of the findings.
///
/// `places` says for each band of the fit, in its order, where it stands in `bands` of the findings, each place once. A
/// band past the end of `places` is left out, and so is a pair of which the fit knows nothing.
///
/// ```
/// use eventfull_curve::{Band, Curve, FitSettings, Noise, fit_bands};
/// use eventfull_step_module::band_pairs;
///
/// let x: Vec<f64> = (0..100).map(f64::from).collect();
/// let band = |x: f64, centre: f64| 10.0 / (1.0 + 4.0 * ((x - centre) / 12.0).powi(2));
/// let y: Vec<f64> = x.iter().map(|x| band(*x, 40.0) + band(*x, 52.0)).collect();
/// let start = vec![Band::lorentz(8.0, 39.0, 9.0), Band::lorentz(8.0, 53.0, 9.0)];
/// let fit = fit_bands(&Curve::new(&x, &y)?, &FitSettings::new(start)?, Noise::Same(0.1))?;
/// let pairs = band_pairs(&fit, &[0, 1]);
/// assert_eq!((pairs[0].one, pairs[0].other), (0, 1));
/// assert!(pairs[0].area_correlation.is_some_and(|correlation| correlation < 0.0));
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
pub fn band_pairs(fit: &Fit, places: &[u16]) -> Vec<BandPair> {
    let bands: Vec<(usize, u16)> = places.iter().copied().take(fit.bands.len()).enumerate().collect();
    let mut pairs = Vec::new();
    for (n, &(a, place_a)) in bands.iter().enumerate() {
        for &(b, place_b) in bands.iter().skip(n + 1) {
            let pair = BandPair {
                one: place_a.min(place_b),
                other: place_a.max(place_b),
                area_correlation: fit.area_correlation(a, b),
                height_correlation: fit.height_correlation(a, b),
            };
            if pair.area_correlation.is_some() || pair.height_correlation.is_some() {
                pairs.push(pair);
            }
        }
    }
    pairs
}
