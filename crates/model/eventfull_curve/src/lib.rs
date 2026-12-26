//! Steps on curves: y over a rising x, such as a spectrum. Each step takes a [Curve] and checked settings, and gives the
//! new curve with what was taken away.
//!
//! | Step | What it gives beside the curve |
//! |---|---|
//! | [remove_spikes] | the spikes with place and height |
//! | [remove_baseline] | the baseline: asls, arpls or a polynomial |
//! | [smooth] | the smooth curve or a derivative, and the rest |
//! | [remove_ripple] | the ripple with period and amplitude |
//! | [normalise], [cut], [resample] | the divisor, the rows kept, what was lost |
//! | [find_bands], [fit_bands] | bands, their errors, correlations and ratios, the residuals |
//! | [known_band] | the height of a band at a known place, or the greatest that can hide there |
//! | [combine_scans] | one curve out of repeated scans, the error of each point, the values left out |
//!
//! x may be uneven; a missing cell of y is NaN and stays missing. Widths of windows and spikes are in rows, all else is
//! in the unit of x and y. Limits are named constants, and what is past one is refused with a [CurveError], never cut
//! short. A curve whose x falls is reversed by the caller.
//!
//! A step that can take long also runs in short turns ([Run]), so that a caller can show how far it is and stop it:
//! [fit_bands_in_turns], [remove_ripple_in_turns], [remove_baseline_in_turns], [smooth_in_turns],
//! [find_bands_in_turns], [remove_spikes_in_turns], [known_band_in_turns], [combine_scans_in_turns].
//!
//! Results have the same bits on every platform: transcendental functions come from libm, sums run in one fixed order,
//! nothing is random. no_std with alloc; no I/O, no threads.
//!
//! The banded solver, the fit and the Faddeeva function are the crate's own. No crate in pure Rust was found that fits
//! with bounds, has a licence that suits and leaves the platform's `exp` and `sin` alone.

#![no_std]

extern crate alloc;

pub mod baseline;
pub mod combine;
mod curve;
mod error;
mod faddeeva;
mod find;
pub mod fit;
pub mod known;
mod linalg;
mod noise;
mod polynomial;
mod resample;
pub mod ripple;
mod scale;
mod shape;
mod smooth;
pub mod spikes;
mod student;
mod turns;

pub use baseline::{
    BASELINE_DEGREE_MAX, BASELINE_ITERATIONS_MAX, BaselineMethod, BaselineSettings, MASKS_MAX, STIFFNESS_MAX, Unbased, remove_baseline,
    remove_baseline_in_turns,
};
pub use combine::{
    CombineSettings, Combined, Dropped, NOISE_WINDOW_MAX, SCANS_MAX, SCANS_MIN, ScanUsed, combine_scans, combine_scans_in_turns,
};
pub use curve::{Curve, POINTS_MAX, Region};
pub use error::CurveError;
pub use find::{FindSettings, Found, FoundBand, find_bands, find_bands_in_turns};
pub use fit::{
    BANDS_MAX, Bound, Caution, Estimate, FIT_BASELINE_DEGREE_MAX, FIT_ITERATIONS_MAX, FIT_POINTS_MAX, Fit, FitSettings, Fitted, FittedBand,
    Noise, NoiseUsed, Outcome, fit_bands, fit_bands_in_turns,
};
pub use known::{Answer, Judged, KnownBand, KnownBandSettings, SURROUNDINGS_MAX, SURROUNDINGS_MIN, known_band, known_band_in_turns};
pub use noise::noise_of;
pub use resample::{Between, ResampleSettings, Resampled, resample};
pub use ripple::{
    DRIFT_MAX, ENVELOPE_DEGREE_MAX, PERIODS_MIN, PERIODS_TRIED_MAX, RIPPLE_POINTS_MAX, Ripple, RippleSettings, TREND_DEGREE_MAX, Unrippled,
    remove_ripple, remove_ripple_in_turns,
};
pub use scale::{Cut, NormaliseTo, Normalised, area, cut, normalise};
pub use shape::{Band, Parameter, Role, Shape};
pub use smooth::{SMOOTH_DEGREE_MAX, SmoothSettings, Smoothed, WINDOW_MAX, smooth, smooth_in_turns};
pub use spikes::{Despiked, Direction, SPIKE_PASSES_MAX, SPIKE_WIDTH_MAX, Spike, SpikeSettings, remove_spikes, remove_spikes_in_turns};
pub use turns::{Run, Turn};
