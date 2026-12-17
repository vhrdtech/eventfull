//! Bursts of a series: a crack, a click or a hit a burst detector found, the item of a bursts track (AX-21).

use exact_units::Fixed;
use exact_units::prefix::One;
use exact_units::units::{Hertz, Ratio, Second, Times};
use shrink_wrap::prelude::*;

/// A burst of a series, the item of a bursts track: its start is the first sample the detector's onset holds at, its
/// end one past the last sample before the signal stayed quiet for the detector's minimum gap.
///
/// Its duration is its span. The values are of the one channel the detector read, at full scale 1: an integer sample
/// over its type's largest magnitude, a float as is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Burst {
    /// The largest magnitude of a sample in the burst, at full scale 1.
    pub peak: Fixed<Ratio, One, f32>,
    /// From the burst's start to its peak sample.
    pub rise: Fixed<Second, One, f32>,
    /// The squared signal integrated over the burst, its square at full scale 1: its mean square times its duration.
    pub energy: Fixed<Times<Ratio, Second>, One, f32>,
    /// The power-weighted mean frequency of the burst's spectrum: over 0 Hz to half the rate for a real signal, signed
    /// from minus to plus half the rate for a complex one.
    pub centroid: Fixed<Hertz, One, f32>,
    /// The largest ratio of the short-term to the long-term mean square in the burst; 0 where the detector does not
    /// use the ratio or its long-term mean was not ready yet.
    pub ratio: Fixed<Ratio, One, f32>,
    /// Whether the burst was cut: at the detector's longest burst, or where the input's samples end or break off.
    pub cut: bool,
}

/// The path [type_ref](crate::type_ref) names [Burst] by: a bursts track's item type.
pub const BURST_PATH: &str = "Burst";
