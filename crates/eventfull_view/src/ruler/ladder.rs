//! The tick ladder and tick life of frame 12, after the dB ruler of the exact_units book.

/// Tick steps in nanoseconds, fine to coarse: 1, 5, 10 per decade up to 10 s, then 30 s, 1, 5, 10, 30 min, 1, 6, 12
/// and 24 h.
pub const LADDER_NS: [i64; 30] = [
    1,
    5,
    10,
    50,
    100,
    500,
    1_000,
    5_000,
    10_000,
    50_000,
    100_000,
    500_000,
    1_000_000,
    5_000_000,
    10_000_000,
    50_000_000,
    100_000_000,
    500_000_000,
    1_000_000_000,
    5_000_000_000,
    10_000_000_000,
    30_000_000_000,
    60_000_000_000,
    300_000_000_000,
    600_000_000_000,
    1_800_000_000_000,
    3_600_000_000_000,
    21_600_000_000_000,
    43_200_000_000_000,
    86_400_000_000_000,
];

/// Spacing in points under which a level is not drawn.
pub const APPEAR_PX: f64 = 3.0;
/// Spacing at which a level's ticks are 4 points long; below it they are 2 to 4 points and faint.
pub const FAINT_PX: f64 = 4.4;
/// The longest tick, reached at 44 points of spacing.
pub const TICK_LEN_MAX: f64 = 12.0;
/// Ticks this long and longer are drawn in `ink3`, shorter ones in `ink4`.
pub const MAJOR_LEN: f64 = 9.0;
/// Levels spaced wider than this are not drawn: they would hold no tick of the window.
pub const SPACING_MAX_PX: f64 = 1e7;

/// One ladder level drawn at a zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Its index in [LADDER_NS].
    pub index: usize,
    /// The step in nanoseconds.
    pub step_ns: i64,
    /// The points between its ticks.
    pub spacing_px: f64,
}

impl Level {
    /// The level two steps coarser, whose labels are bold when this one is labelled.
    pub fn bold_step_ns(&self) -> Option<i64> {
        LADDER_NS.get(self.index + 2).copied()
    }
}

/// The length of a tick whose coarsest level is `spacing_px` apart: none under 3 points, 2 to 4 points up to 4.4,
/// then `4 + 8·log10(p / 4.4)` up to 12 points at 44 and more.
pub fn tick_len(spacing_px: f64) -> f64 {
    if spacing_px < APPEAR_PX {
        0.0
    } else if spacing_px < FAINT_PX {
        2.0 + 2.0 * (spacing_px - APPEAR_PX) / (FAINT_PX - APPEAR_PX)
    } else {
        (4.0 + 8.0 * (spacing_px / FAINT_PX).log10()).min(TICK_LEN_MAX)
    }
}

/// The levels drawn at `s_per_px` seconds per point, fine to coarse.
pub fn levels(s_per_px: f64) -> Vec<Level> {
    LADDER_NS
        .iter()
        .enumerate()
        .map(|(index, &step_ns)| Level { index, step_ns, spacing_px: step_ns as f64 * 1e-9 / s_per_px })
        .filter(|l| l.spacing_px >= APPEAR_PX && l.spacing_px < SPACING_MAX_PX)
        .collect()
}
