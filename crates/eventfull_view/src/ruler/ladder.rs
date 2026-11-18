//! The tick ladder and tick life of frame 12, after the dB ruler of the exact_units book.
//!
//! Steps run 1, 5, 10 per decade from the clock's finest step (at most 1 as) to 10 s, then 30 s, 1, 5, 10, 30 min,
//! 1, 6, 12 and 24 h. Above a day, a clock on the Unix epoch counts the calendar: 1 and 3 months, then 1, 5, 10, 50
//! ... years; other clocks count days: 5, 10, 50, 100 ... days. Offsets always count days. The calendar is UTC with
//! days of 86 400 s and no leap seconds; a time zone is a later setting.

use super::exact::{Grid, Instant, civil_from_days, days_from_civil, pow10};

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

/// Seconds in a day.
pub const DAY_S: i128 = 86_400;
/// The whole-second steps up to a day.
const SECS: [i128; 12] = [1, 5, 10, 30, 60, 300, 600, 1_800, 3_600, 21_600, 43_200, DAY_S];
/// A month and a year in seconds, for spacing only: the Gregorian means.
const MONTH_MEAN_S: f64 = 30.436_875 * 86_400.0;
const YEAR_MEAN_S: f64 = 365.242_5 * 86_400.0;

/// One step of the ladder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rung {
    /// `n · 10^-k` seconds, `n` 1 or 5, `k` at least 1.
    Sub {
        /// 1 or 5.
        n: i128,
        /// The decade.
        k: u32,
    },
    /// `n` seconds: 1 s to a day, and multiples of days on clocks without a calendar.
    Secs(i128),
    /// `n` calendar months, UTC.
    Months(i128),
    /// `n` calendar years, UTC.
    Years(i128),
}

impl Rung {
    /// The step in seconds; months and years at their mean length.
    pub fn nominal_s(self) -> f64 {
        match self {
            Rung::Sub { n, k } => n as f64 * 10f64.powi(-(k as i32)),
            Rung::Secs(n) => n as f64,
            Rung::Months(n) => n as f64 * MONTH_MEAN_S,
            Rung::Years(n) => n as f64 * YEAR_MEAN_S,
        }
    }

    /// Fraction digits a label of this step shows, a multiple of three.
    pub fn digits(self) -> u32 {
        match self {
            Rung::Sub { k, .. } => super::exact::group3(k),
            _ => 0,
        }
    }

    /// The step in units of `g`, for fixed steps; `None` for months and years.
    pub(crate) fn step_units(self, g: &Grid) -> Option<i128> {
        match self {
            Rung::Sub { n, k } => Some(n * (g.per_s() / pow10(k))),
            Rung::Secs(n) => n.checked_mul(g.per_s()),
            Rung::Months(_) | Rung::Years(_) => None,
        }
    }

    /// The last step at or before `t`, counted from `origin` (fixed steps) or the calendar (months, years).
    pub fn floor(self, t: Instant, origin: Instant, g: &Grid) -> Instant {
        match self {
            Rung::Sub { .. } => {
                let step = self.step_units(g).unwrap_or(1);
                let d = g.sub(t, origin);
                g.add(origin, Instant { sec: d.sec, sub: d.sub - d.sub.rem_euclid(step) })
            }
            Rung::Secs(n) => {
                let d = g.sub(t, origin);
                g.add(origin, Instant { sec: d.sec - d.sec.rem_euclid(n), sub: 0 })
            }
            Rung::Months(n) => {
                let (y, m, _) = civil_from_days(t.sec.div_euclid(DAY_S));
                let i = y * 12 + (m - 1);
                month_start(i - i.rem_euclid(n))
            }
            Rung::Years(n) => {
                let (y, _, _) = civil_from_days(t.sec.div_euclid(DAY_S));
                month_start((y - y.rem_euclid(n)) * 12)
            }
        }
    }

    /// The step after `t`, which is on this rung.
    pub fn next(self, t: Instant, g: &Grid) -> Instant {
        match self {
            Rung::Sub { .. } => g.add(t, g.from_units(self.step_units(g).unwrap_or(1))),
            Rung::Secs(n) => Instant { sec: t.sec + n, sub: t.sub },
            Rung::Months(n) => {
                let (y, m, _) = civil_from_days(t.sec.div_euclid(DAY_S));
                month_start(y * 12 + (m - 1) + n)
            }
            Rung::Years(n) => {
                let (y, _, _) = civil_from_days(t.sec.div_euclid(DAY_S));
                month_start((y + n) * 12)
            }
        }
    }

    /// Whether `t` is on this rung.
    pub fn holds(self, t: Instant, origin: Instant, g: &Grid) -> bool {
        self.floor(t, origin, g) == t
    }
}

/// The start of month `i` (months since year 0, January 0), as an instant.
fn month_start(i: i128) -> Instant {
    let (y, m) = (i.div_euclid(12), i.rem_euclid(12) + 1);
    Instant { sec: days_from_civil(y, m, 1) * DAY_S, sub: 0 }
}

/// The ladder of `g`, fine to coarse; `calendar` puts months and years above a day, otherwise days.
pub fn ladder(g: &Grid, calendar: bool) -> Vec<Rung> {
    let (fine_n, fine_k) = g.finest();
    let mut out = Vec::new();
    for k in (1..=fine_k).rev() {
        for n in [1, 5] {
            if k < fine_k || n >= fine_n {
                out.push(Rung::Sub { n, k });
            }
        }
    }
    out.extend(SECS.iter().filter(|&&s| fine_k > 0 || s >= fine_n).map(|&s| Rung::Secs(s)));
    if calendar {
        out.extend([Rung::Months(1), Rung::Months(3)]);
        for e in 0..18 {
            out.extend([Rung::Years(pow10(e)), Rung::Years(5 * pow10(e))]);
        }
    } else {
        for e in 0..18 {
            if e > 0 {
                out.push(Rung::Secs(DAY_S * pow10(e)));
            }
            out.push(Rung::Secs(DAY_S * 5 * pow10(e)));
        }
    }
    out
}

/// One ladder level drawn at a zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    /// Its index in the ladder.
    pub index: usize,
    /// The step.
    pub rung: Rung,
    /// The points between its ticks.
    pub spacing_px: f64,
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

/// The levels of `ladder` drawn at `s_per_px` seconds per point, fine to coarse.
pub fn levels(ladder: &[Rung], s_per_px: f64) -> Vec<Level> {
    ladder
        .iter()
        .enumerate()
        .map(|(index, &rung)| Level { index, rung, spacing_px: rung.nominal_s() / s_per_px })
        .filter(|l| l.spacing_px >= APPEAR_PX && l.spacing_px < SPACING_MAX_PX)
        .collect()
}
