//! Times and durations as people read them: a time on a clock as a clock time, a length of time as a duration, never
//! seconds with an SI prefix ("3.6 ks") (TL-201).
//!
//! Every tooltip, hover card and readout writes through [clock_time] or [duration]; a readout that follows a drag or a
//! live value through a held length, whose digits and unit stay in place.

mod length;

pub(crate) use length::{Fineness, HeldLength, long_time, seconds_per};
pub use length::{HeldExtent, TimeText, duration, duration_exact, duration_of, duration_on};

use std::fmt::{self, Write as _};

use eventfull_time::{Clock, ClockOrigin, FloatSecs, Moment};

use crate::digits::StackText;
use crate::exact::{DIGITS_MAX, Grid, Instant, civil_from_days, group3, pow10};
use crate::ruler::{APPROX, MINUS, THIN_SPACE, exact_digits};

/// Seconds in a minute, an hour and a day.
const MIN_S: i128 = 60;
// spirit-level: allow(C0033) whole seconds of the exact i128 time a text writes: exact_units stores no i128
const HOUR_S: i128 = 3600;
// spirit-level: allow(C0033) whole seconds of the exact i128 time a text writes: exact_units stores no i128
const DAY_S: i128 = 86_400;
/// The fraction digits a clock time shows at any zoom, where the clock counts that finely: milliseconds.
const CLOCK_DIGITS: u32 = 3;
/// How finely a view's width is written: two decimals in every prefix.
pub(crate) const WIDTH_DIGITS: Fineness = Fineness::Digits(3);

/// `t` of `clock`, a tick or an exact point between two, as a clock time.
///
/// It reads "0:00:03.400" or "2 d 3:04:05.000"; on a clock counting from the Unix epoch as the UTC date and time of
/// day, "2026-12-10 12:03:14.452".
///
/// `point` is the time one point of the screen covers: the fraction has milliseconds, and as many groups of three
/// digits more as tell two points apart. Without it the fraction writes the time exactly. A tick is never written finer
/// than the clock counts. A point between ticks has as many digits as it needs, to attoseconds, and "~" stands before
/// one that had to be rounded: for the room of the zoom, or as its decimal does not end (then three digits past the
/// clock's). A clock whose rate has no grid, or that counts places, gives the tick's number, "tick 12". Writing it
/// allocates nothing.
pub fn clock_time(clock: &Clock, t: impl Into<Moment>, point: Option<FloatSecs>) -> impl fmt::Display + '_ {
    let t = t.into();
    fmt::from_fn(move |f| {
        let Some(g) = Grid::of(clock) else {
            let mark = if t.tick().is_none() { "~" } else { "" };
            return write!(f, "{mark}tick {}", t.floor().0);
        };
        let calendar = clock.origin() == ClockOrigin::UnixEpoch;
        let wanted = point.map(FloatSecs::get).filter(|p| p.is_finite() && *p > 0.0).map(|p| {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=18 first")]
            let places = (-p.log10()).ceil().clamp(0.0, 18.0) as u32;
            group3(places)
        });
        let least = CLOCK_DIGITS.min(g.digits());
        let Some(tick) = t.tick() else {
            return write_between(f, (t, &g), wanted, least, calendar);
        };
        let at = g.tick(tick);
        let wanted = wanted.unwrap_or_else(|| exact_digits(at.sub, g.per_s()).unwrap_or(g.digits()));
        let digits = wanted.clamp(least, g.digits());
        write_time(f, &Rounded::of((at, 0), (&g, 1), digits, calendar), digits, calendar)
    })
}

/// A point between two ticks: `wanted` digits at least `least`, and no more than it takes to write it exactly.
fn write_between(f: &mut fmt::Formatter<'_>, (t, g): (Moment, &Grid), wanted: Option<u32>, least: u32, calendar: bool) -> fmt::Result {
    let Some(g) = g.refined(DIGITS_MAX) else {
        return write!(f, "{APPROX}tick {}", t.floor().0);
    };
    let (num, den) = t.fraction();
    let (rate_num, rate_den) = g.rate();
    let per_tick = rate_den * (g.per_s() / rate_num);
    // a fraction too fine for its product with a tick's units loses its last bits, far below an attosecond
    let mut shift = 0;
    while (num >> shift).checked_mul(per_tick.unsigned_abs()).is_none() {
        shift += 1;
    }
    let (num, den) = (num >> shift, (den >> shift).max(1));
    let product = num * per_tick.unsigned_abs();
    let (Ok(whole), Ok(rest), Ok(den)) = (i128::try_from(product / den), i128::try_from(product % den), i128::try_from(den)) else {
        return write!(f, "{APPROX}tick {}", t.floor().0);
    };
    let at = g.add(g.tick(t.floor()), g.from_units(whole));
    let finite = |d: u32| rest == 0 && at.sub % (g.per_s() / pow10(d)) == 0;
    let exact = (0..=DIGITS_MAX).step_by(3).find(|d| finite(*d));
    let most = exact.unwrap_or((g.tick_digits() + 3).min(DIGITS_MAX));
    let digits = wanted.unwrap_or(most).min(exact.unwrap_or(DIGITS_MAX).max(g.tick_digits())).max(least);
    let shown = Rounded::of((at, rest), (&g, den), digits, calendar);
    if !shown.exact || shift > 0 {
        f.write_char(APPROX)?;
    }
    write_time(f, &shown, digits, calendar)
}

/// A time rounded half up to the digits shown, so 59.9996 s reads 0:01:00.000.
struct Rounded {
    negative: bool,
    // spirit-level: allow(C0033) exact time past i64 nanoseconds: exact_units stores no i128
    secs: i128,
    frac: i128,
    exact: bool,
}

impl Rounded {
    /// `at` units and `rest / den` of a unit more, from the clock's origin; `calendar`: the origin is the Unix epoch.
    fn of((at, rest): (Instant, i128), (g, den): (&Grid, i128), digits: u32, calendar: bool) -> Self {
        // a time before the origin of a clock without a calendar counts back from it
        let negative = !calendar && at.sec < 0;
        let (at, rest) = match (negative, rest) {
            (false, _) => (at, rest),
            (true, 0) => (g.sub(Instant { sec: 0, sub: 0 }, at), 0),
            (true, _) => (g.sub(Instant { sec: 0, sub: 0 }, g.add(at, g.from_units(1))), den - rest),
        };
        let ten = pow10(digits);
        let step = (g.per_s() / ten).max(1);
        let (mut frac, left) = (at.sub / step, at.sub % step);
        // half of the step or more: on the whole units, or on the part of one when they are one short of half
        if 2 * left >= step || (2 * left + 1 == step && rest >= den - rest) {
            frac += 1;
        }
        let exact = left == 0 && rest == 0;
        let secs = at.sec + frac / ten;
        let frac = frac % ten;
        Self { negative: negative && (secs, frac) != (0, 0), secs, frac, exact }
    }
}

/// `at` with `digits` fraction digits; `calendar`: its seconds count from the Unix epoch.
fn write_time(f: &mut fmt::Formatter<'_>, at: &Rounded, digits: u32, calendar: bool) -> fmt::Result {
    let (secs, frac) = (at.secs, at.frac);
    if at.negative {
        f.write_char(MINUS)?;
    }
    let (days, rest) = (secs.div_euclid(DAY_S), secs.rem_euclid(DAY_S));
    let (hours, minutes, seconds) = (rest / HOUR_S, rest % HOUR_S / MIN_S, rest % MIN_S);
    if calendar {
        let (year, month, day) = civil_from_days(days);
        if year < 0 {
            f.write_char(MINUS)?;
        }
        write!(f, "{:04}-{month:02}-{day:02} {hours:02}", year.unsigned_abs())?;
    } else {
        if days > 0 {
            write!(f, "{days} d ")?;
        }
        write!(f, "{hours}")?;
    }
    write!(f, ":{minutes:02}:{seconds:02}")?;
    if digits == 0 {
        return Ok(());
    }
    f.write_char('.')?;
    let mut text = StackText::<40>::new();
    write!(text, "{frac:0width$}", width = digits as usize)?;
    for (i, c) in text.as_str().chars().enumerate() {
        if i > 0 && i % 3 == 0 {
            f.write_char(THIN_SPACE)?;
        }
        f.write_char(c)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use eventfull_time::{Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
    use exact_units::Magnitude;

    use super::clock_time;

    fn clock(origin: ClockOrigin, per_s: u64) -> Clock {
        Clock::with_tick_resolution(ClockKey(1), origin, Rate::new(Magnitude::ratio(per_s, 1)), "c".to_owned()).expect("valid clock")
    }

    /// Without the thin spaces between groups of three digits.
    fn plain(s: &str) -> String {
        s.replace(crate::ruler::THIN_SPACE, "")
    }

    #[test]
    fn a_time_reads_as_a_clock_time_from_seconds_to_days() {
        let ns = clock(ClockOrigin::RunStart, 1_000_000_000);
        let cases: [(i64, &str); 8] = [
            (0, "0:00:00.000"),
            (3_400_000_000, "0:00:03.400"),
            (125_000_000_000, "0:02:05.000"),
            (3_600_000_000_000, "1:00:00.000"),
            (3_723_004_000_000, "1:02:03.004"),
            (59_999_600_000, "0:01:00.000"),
            (183_845_000_000_000, "2 d 3:04:05.000"),
            (-1_500_000_000, "\u{2212}0:00:01.500"),
        ];
        for (t, want) in cases {
            assert_eq!(plain(&clock_time(&ns, Tick(t), Some(FloatSecs::of(1.0))).to_string()), want, "tick {t}");
        }
    }

    #[test]
    fn the_fraction_follows_the_zoom_down_to_the_clock() {
        let ns = clock(ClockOrigin::RunStart, 1_000_000_000);
        let t = Tick(3_600_123_456_789);
        for (point_s, want) in [
            (Some(30.0), "1:00:00.123"),
            (Some(1e-3), "1:00:00.123"),
            (Some(1e-5), "1:00:00.123457"),
            (Some(1e-9), "1:00:00.123456789"),
            (Some(1e-15), "1:00:00.123456789"),
            (None, "1:00:00.123456789"),
        ] {
            assert_eq!(plain(&clock_time(&ns, t, point_s.map(FloatSecs::of)).to_string()), want, "{point_s:?} a point");
        }
        let seconds = clock(ClockOrigin::RunStart, 1);
        assert_eq!(
            clock_time(&seconds, Tick(3600), Some(FloatSecs::of(1e-6))).to_string(),
            "1:00:00",
            "no finer than the clock"
        );
    }

    #[test]
    fn a_unix_clock_reads_the_date() {
        let ms = clock(ClockOrigin::UnixEpoch, 1_000);
        assert_eq!(
            plain(&clock_time(&ms, Tick(1_796_904_194_452), Some(FloatSecs::of(1.0))).to_string()),
            "2026-12-10 12:03:14.452"
        );
    }
}
