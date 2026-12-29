//! What a step holds beside the limits every table has.

/// The settings of a step that a person can draw.
pub const DRAWN_SETTINGS_MAX: usize = 32;
/// The name of a field in a settings group.
pub const FIELD_MAX: usize = 128;
/// The bands a step gives.
pub const BANDS_MAX: usize = 1024;
/// The pairs of bands of which a step gives correlations.
///
/// One fit of `eventfull_curve` has at most 64 bands, so 2016 pairs. [BANDS_MAX] bands in fits of that size have 32,256.
/// All pairs of that many bands would be more than 500,000, too much for one message.
pub const BAND_PAIRS_MAX: usize = 1 << 15;
/// The figures a step gives.
pub const FIGURES_MAX: usize = 4096;
/// The limits of numbers that a step gives.
pub const LIMITS_MAX: usize = 1024;
/// The marks a step gives.
pub const MARKS_MAX: usize = 4096;
