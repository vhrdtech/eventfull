//! Exact time for the ruler and the axis.
//!
//! An [Instant] is whole seconds from the clock's origin and a fraction in units of `1 / U` of a second. The [Grid]
//! of a clock picks `U = lcm(n, 10^K)`, with the clock's rate `n / d` ticks per second and `K` the fraction digits
//! of the ruler's finest step: every tick of the clock and every step of the ladder down to that clock's tick is
//! then a whole number of units, so ticks, labels and offsets are exact. `K` is at most [DIGITS_MAX]; a clock whose
//! `U` would pass `i128` gets no grid.

use eventfull_time::{Clock, FloatSecs, Moment, Tick};
pub use eventfull_time::{civil_from_days, days_from_civil};

/// The most fraction digits the ruler shows: attoseconds.
pub const DIGITS_MAX: u32 = 18;

/// The fraction digits of the finest step drawn below a clock's tick: femtoseconds.
pub(crate) const FINE_DIGITS: u32 = 15;
/// A clock's tick spaced this many points or wider has the ruler's steps go below it, to femtoseconds.
pub const SUB_TICK_PX: f64 = 500.0;

/// Nanoseconds in a second.
const NS_PER_S: i128 = 1_000_000_000;

/// A time on a clock: `sec + sub / U` seconds from its origin, `0 <= sub < U`. As a difference of two instants it is
/// a signed duration in the same form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant {
    /// Whole seconds, rounded down.
    // spirit-level: allow(C0033) exact time past i64 nanoseconds: exact_units stores no i128
    pub sec: i128,
    /// The rest, in units of the grid, `0 <= sub < U`.
    pub sub: i128,
}

/// The exact unit of one clock and the finest step its ruler draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// Units per second, `U`.
    per_s: i128,
    /// Fraction digits `K`, a multiple of three: the digits that tell one tick from the next.
    digits: u32,
    /// The digits that write a tick of the clock: [Self::digits], unless steps go below the tick.
    tick_digits: u32,
    /// The finest step as `n · 10^-k` seconds (`k` 0 for whole seconds of `n`).
    finest: (i128, u32),
    /// Ticks per second of the clock, `num / den`.
    num: i128,
    den: i128,
}

/// `10^e`.
pub fn pow10(e: u32) -> i128 {
    10i128.pow(e)
}

/// The greatest common divisor, never negative.
pub(crate) fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

/// `a / b` rounded half up and whether it was exact, for `a >= 0`, `b > 0`.
pub fn div_round(a: i128, b: i128) -> (i128, bool) {
    let (q, r) = (a / b, a % b);
    (if 2 * r >= b { q + 1 } else { q }, r == 0)
}

/// The number of digits `k` needs past the point, rounded up to a multiple of three.
pub fn group3(k: u32) -> u32 {
    k.div_ceil(3) * 3
}

/// A [Moment] on a grid of attoseconds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placed {
    /// The grid `at` counts on.
    pub(crate) grid: Grid,
    /// The instant at or below the moment.
    pub(crate) at: Instant,
    /// `rest / den` of a unit of `grid` lies past `at`.
    pub(crate) rest: i128,
    pub(crate) den: i128,
    /// The fraction lost its last bits.
    pub(crate) cut: bool,
}

impl Placed {
    /// The fraction digits that write it; none where no count of them does.
    pub(crate) fn exact_digits(&self) -> Option<u32> {
        let finite = |d: &u32| self.rest == 0 && self.at.sub % (self.grid.per_s / pow10(*d)) == 0;
        (0..=DIGITS_MAX).step_by(3).find(finite)
    }

    /// The fraction digits a text of it has where a point of the screen tells `wanted` apart, at least `least`: as many
    /// as that, no more than write it exactly; without a `wanted`, all that write it, or three past the tick's.
    pub(crate) fn digits(&self, wanted: Option<u32>, least: u32) -> u32 {
        between_digits((self.exact_digits(), self.grid.tick_digits()), wanted, least)
    }
}

/// [Placed::digits] of a number whose exact digits are `exact`, on a clock whose tick takes `tick`.
pub(crate) fn between_digits((exact, tick): (Option<u32>, u32), wanted: Option<u32>, least: u32) -> u32 {
    let most = exact.unwrap_or((tick + 3).min(DIGITS_MAX));
    wanted.unwrap_or(most).min(exact.unwrap_or(DIGITS_MAX).max(tick)).max(least)
}

/// The fraction digits that tell two points `point` seconds apart, by threes; none without a positive `point`.
pub(crate) fn point_digits(point: Option<f64>) -> Option<u32> {
    let p = point.filter(|p| p.is_finite() && *p > 0.0)?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=18 first")]
    let places = (-p.log10()).ceil().clamp(0.0, f64::from(DIGITS_MAX)) as u32;
    Some(group3(places))
}

impl Grid {
    /// The grid of `clock`; `None` where its unit passes `i128`, and for a clock that counts places.
    pub fn of(clock: &Clock) -> Option<Self> {
        let (num, den) = clock.ticks_per_second()?.parts();
        Self::of_rate(i128::from(num), i128::from(den))
    }

    /// The grid of a clock of `num / den` ticks per second.
    pub fn of_rate(num: i128, den: i128) -> Option<Self> {
        // the finest step: the largest n·10^-k (n 1 or 5) not longer than one tick, at least 1 as
        let mut finest = (1, DIGITS_MAX);
        'k: for k in 0..=DIGITS_MAX {
            for n in [5, 1] {
                if n * num <= den.checked_mul(pow10(k))? {
                    finest = (n, k);
                    break 'k;
                }
            }
        }
        if finest.1 == 0 {
            // a tick of a second or more: whole-second steps
            finest = (1, 0);
        }
        let digits = group3(finest.1).min(DIGITS_MAX);
        let ten = pow10(digits);
        let per_s = (num / gcd(num, ten)).checked_mul(ten)?;
        Some(Self { per_s, digits, tick_digits: digits, finest, num, den })
    }

    /// This grid with units and steps down to `10^-digits` seconds; `None` past `i128`. A tick is still written with
    /// [Self::tick_digits].
    pub(crate) fn refined(&self, digits: u32) -> Option<Self> {
        let digits = group3(digits).min(DIGITS_MAX).max(self.digits);
        let ten = pow10(digits);
        let per_s = (self.per_s / gcd(self.per_s, ten)).checked_mul(ten)?;
        let finest = if self.finest.1 < digits { (1, digits) } else { self.finest };
        Some(Self { per_s, digits, finest, ..*self })
    }

    /// The grid a ruler of `s_per_px` seconds a point steps on: down to femtoseconds once one tick of a clock of
    /// nanoseconds or finer takes [SUB_TICK_PX] or more. A coarser clock's grid stays: a window inside its tick names
    /// the tick.
    pub(crate) fn for_zoom(self, s_per_px: f64) -> Self {
        #[expect(clippy::cast_precision_loss, reason = "a zoom threshold, not a time")]
        let tick_px = self.den as f64 / self.num as f64 / s_per_px;
        if tick_px >= SUB_TICK_PX && self.num >= self.den.saturating_mul(NS_PER_S) {
            self.refined(FINE_DIGITS).unwrap_or(self)
        } else {
            self
        }
    }

    /// `m` on this grid refined to attoseconds; `None` past `i128`.
    pub(crate) fn moment(&self, m: Moment) -> Option<Placed> {
        let grid = self.refined(DIGITS_MAX)?;
        let (num, den) = m.fraction();
        let per_tick = grid.den * (grid.per_s / grid.num);
        // a fraction too fine for its product with a tick's units loses its last bits, far below an attosecond
        let mut shift = 0;
        while (num >> shift).checked_mul(per_tick.unsigned_abs()).is_none() {
            shift += 1;
        }
        let (num, den) = (num >> shift, (den >> shift).max(1));
        let product = num * per_tick.unsigned_abs();
        let (whole, rest) = (i128::try_from(product / den).ok()?, i128::try_from(product % den).ok()?);
        let at = grid.add(grid.tick(m.floor()), grid.from_units(whole));
        Some(Placed { grid, at, rest, den: i128::try_from(den).ok()?, cut: shift > 0 })
    }

    /// The fraction digits that write a tick of the clock.
    pub(crate) fn tick_digits(&self) -> u32 {
        self.tick_digits
    }

    /// Units per second.
    pub fn per_s(&self) -> i128 {
        self.per_s
    }

    /// Fraction digits that tell one tick from the next.
    pub fn digits(&self) -> u32 {
        self.digits
    }

    /// The finest step as `(n, k)`: `n · 10^-k` seconds.
    pub fn finest(&self) -> (i128, u32) {
        self.finest
    }

    /// Ticks per second as `(num, den)`.
    pub fn rate(&self) -> (i128, i128) {
        (self.num, self.den)
    }

    /// Tick `t` of the clock, exactly.
    pub fn tick(&self, t: Tick) -> Instant {
        // |t · den| < 2^127: an i64 times a u64
        let x = i128::from(t.0) * self.den;
        let (sec, r) = (x.div_euclid(self.num), x.rem_euclid(self.num));
        Instant { sec, sub: r * (self.per_s / self.num) }
    }

    /// The tick containing `t`, rounded down.
    pub fn tick_at(&self, t: Instant) -> Option<Tick> {
        // ticks = t · num / den = (sec·U + sub) · num / (U · den)
        let units = self.units(t)?;
        let ticks = units.checked_mul(self.num)?.div_euclid(self.per_s.checked_mul(self.den)?);
        i64::try_from(ticks).ok().map(Tick)
    }

    /// `t` as a whole number of units; `None` past `i128`.
    pub fn units(&self, t: Instant) -> Option<i128> {
        t.sec.checked_mul(self.per_s)?.checked_add(t.sub)
    }

    /// The instant of `units` units.
    pub fn from_units(&self, units: i128) -> Instant {
        Instant {
            sec: units.div_euclid(self.per_s),
            sub: units.rem_euclid(self.per_s),
        }
    }

    /// `a + b`.
    pub fn add(&self, a: Instant, b: Instant) -> Instant {
        let sub = a.sub + b.sub;
        Instant {
            sec: a.sec + b.sec + sub.div_euclid(self.per_s),
            sub: sub.rem_euclid(self.per_s),
        }
    }

    /// `a - b`, a signed duration.
    pub fn sub(&self, a: Instant, b: Instant) -> Instant {
        let sub = a.sub - b.sub;
        Instant {
            sec: a.sec - b.sec + sub.div_euclid(self.per_s),
            sub: sub.rem_euclid(self.per_s),
        }
    }

    /// The time from `b` to `a` in an `f64`, for drawing.
    pub fn between(&self, a: Instant, b: Instant) -> FloatSecs {
        let d = self.sub(a, b);
        // just below 0 on a grid of femtoseconds, -1 s and a fraction would lose them
        if d.sec == -1 && self.digits >= FINE_DIGITS {
            return FloatSecs::of(-((self.per_s - d.sub) as f64 / self.per_s as f64));
        }
        FloatSecs::of(d.sec as f64 + d.sub as f64 / self.per_s as f64)
    }

    /// The instant `offset` after `base`, rounded down (or up with `up`) to a unit.
    pub fn offset(&self, base: Instant, offset: FloatSecs, up: bool) -> Instant {
        let s = offset.get();
        // below a second on a grid of femtoseconds the product keeps digits the floor of a negative value would lose
        if s.abs() < 1.0 && self.digits >= FINE_DIGITS {
            let units = s * self.per_s as f64;
            let units = if up { units.ceil() } else { units.floor() };
            return self.add(base, self.from_units(units as i128));
        }
        let whole = s.floor();
        let frac = (s - whole) * self.per_s as f64;
        let frac = if up { frac.ceil() } else { frac.floor() };
        let b = self.add(base, Instant { sec: whole as i128, sub: 0 });
        self.add(b, self.from_units(frac as i128))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_hold_ticks_and_steps() {
        let ns = Grid::of_rate(1_000_000_000, 1).expect("grid");
        assert_eq!((ns.per_s(), ns.digits(), ns.finest()), (1_000_000_000, 9, (1, 9)));
        let xtal = Grid::of_rate(32_768, 1).expect("grid");
        assert_eq!((xtal.digits(), xtal.finest()), (6, (1, 5)));
        assert_eq!(xtal.tick(Tick(1)), Instant { sec: 0, sub: xtal.per_s() / 32_768 });
        let audio = Grid::of_rate(48_000, 1).expect("grid");
        assert_eq!(audio.per_s() % 48_000, 0);
        assert_eq!(audio.tick_at(audio.tick(Tick(-7))), Some(Tick(-7)));
        let slow = Grid::of_rate(1, 3600).expect("grid");
        assert_eq!((slow.digits(), slow.finest()), (0, (1, 0)));
        let far = Grid::of_rate(1_000_000_000, 1).expect("grid");
        assert_eq!(far.tick_at(far.tick(Tick(i64::MAX))), Some(Tick(i64::MAX)));
    }
}
