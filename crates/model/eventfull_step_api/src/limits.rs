//! What a step holds beside the limits every table has.

/// The tables a step says it takes, by kind: its own input, a reference.
pub const INPUTS_MAX: usize = 16;
/// The kinds of columns one input needs.
pub const NEEDS_MAX: usize = 64;
/// The settings of a step that a person can draw.
pub const DRAWN_SETTINGS_MAX: usize = 32;
/// The name of a field in a settings group.
pub const FIELD_MAX: usize = 128;
/// The bands a step gives.
pub const BANDS_MAX: usize = 1024;
/// The figures a step gives.
pub const FIGURES_MAX: usize = 4096;
/// The marks a step gives.
pub const MARKS_MAX: usize = 4096;
