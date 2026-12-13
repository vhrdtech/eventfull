//! Exact time for the ruler and the axis.
//!
//! An [Instant] is whole seconds from the clock's origin and a fraction in units of `1 / U` of a second. The [Grid]
//! of a clock picks `U = lcm(n, 10^K)`, with the clock's rate `n / d` ticks per second and `K` the fraction digits
//! of the ruler's finest step: every tick of the clock and every step of the ladder down to that clock's tick is
//! then a whole number of units, so ticks, labels and offsets are exact. `K` is at most [DIGITS_MAX]; a clock whose
//! `U` would pass `i128` gets no grid.

use eventfull_time::{Clock, FloatSecs, Tick};

/// The most fraction digits the ruler shows: attoseconds.
pub const DIGITS_MAX: u32 = 18;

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

impl Grid {
    /// The grid of `clock`; `None` where its unit passes `i128`.
    pub fn of(clock: &Clock) -> Option<Self> {
        let (num, den) = clock.ticks_per_second().parts();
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
        Some(Self { per_s, digits, finest, num, den })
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
        FloatSecs::of(d.sec as f64 + d.sub as f64 / self.per_s as f64)
    }

    /// The instant `offset` after `base`, rounded down (or up with `up`) to a unit.
    pub fn offset(&self, base: Instant, offset: FloatSecs, up: bool) -> Instant {
        let s = offset.get();
        let whole = s.floor();
        let frac = (s - whole) * self.per_s as f64;
        let frac = if up { frac.ceil() } else { frac.floor() };
        let b = self.add(base, Instant { sec: whole as i128, sub: 0 });
        self.add(b, self.from_units(frac as i128))
    }
}

/// Days from 1970-01-01 to the civil date `y-m-d` (proleptic Gregorian, UTC).
pub fn days_from_civil(y: i128, m: i128, d: i128) -> i128 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(y, m, d)` of `days` from 1970-01-01 (proleptic Gregorian, UTC).
// spirit-level: allow(C0033) calendar arithmetic on whole days in i128: exact_units stores no i128
pub fn civil_from_days(days: i128) -> (i128, i128, i128) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i128::from(m <= 2), m, d)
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

    #[test]
    fn civil_dates_round_trip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2026, 11, 18), 20_775);
        for d in [-1_000_000, -719_468, -1, 0, 59, 11_016, 20_775, 2_932_896] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }
}
