//! Times and durations as people read them: a time on a clock as a clock time, a length of time as a duration, never
//! seconds with an SI prefix ("3.6 ks") (TL-201).
//!
//! Every tooltip, hover card and readout writes through [clock_time] or [duration].

use std::fmt::{self, Write as _};

use eventfull_time::{Clock, ClockOrigin, FloatSecs, Tick};

use crate::digits::StackText;
use crate::exact::{Grid, Instant, civil_from_days, div_round, group3, pow10};
use crate::ruler::{MINUS, THIN_SPACE, exact_digits};

/// Seconds in a minute, an hour and a day.
const MIN_S: i128 = 60;
// spirit-level: allow(C0033) whole seconds of the exact i128 time a text writes: exact_units stores no i128
const HOUR_S: i128 = 3600;
// spirit-level: allow(C0033) whole seconds of the exact i128 time a text writes: exact_units stores no i128
const DAY_S: i128 = 86_400;
/// The fraction digits a clock time shows at any zoom, where the clock counts that finely: milliseconds.
const CLOCK_DIGITS: u32 = 3;

/// Tick `t` of `clock` as a clock time: "0:00:03.400", "1:02:03.000", "2 d 3:04:05.000"; on a clock counting from the
/// Unix epoch the UTC date and time of day, "2026-12-10 12:03:14.452".
///
/// `point` is the time one point of the screen covers: the fraction has milliseconds, and as many groups of three
/// digits more as tell two points apart. Without it the fraction writes the tick exactly. It is never finer than the
/// clock counts. A clock whose rate has no grid gives the tick's number, "tick 12". Writing it allocates nothing.
pub fn clock_time(clock: &Clock, t: Tick, point: Option<FloatSecs>) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        let Some(g) = Grid::of(clock) else {
            return write!(f, "tick {}", t.0);
        };
        let at = g.tick(t);
        let least = CLOCK_DIGITS.min(g.digits());
        let wanted = match point.map(FloatSecs::get) {
            Some(p) if p.is_finite() && p > 0.0 => {
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=18 first")]
                let places = (-p.log10()).ceil().clamp(0.0, 18.0) as u32;
                group3(places)
            }
            _ => exact_digits(at.sub, g.per_s()).unwrap_or(g.digits()),
        };
        let digits = wanted.clamp(least, g.digits());
        write_time(f, (at, &g), digits, clock.origin() == ClockOrigin::UnixEpoch)
    })
}

/// `at`, a time counted from the clock's origin, with `digits` fraction digits; `calendar`: the origin is the Unix
/// epoch.
fn write_time(f: &mut fmt::Formatter<'_>, (at, g): (Instant, &Grid), digits: u32, calendar: bool) -> fmt::Result {
    // a time before the origin of a clock without a calendar counts back from it
    let negative = !calendar && at.sec < 0;
    let at = if negative { g.sub(Instant { sec: 0, sub: 0 }, at) } else { at };
    let ten = pow10(digits);
    // rounded half up to the digits shown, so 59.9996 s reads 0:01:00.000
    let (frac, _) = div_round(at.sub, (g.per_s() / ten).max(1));
    let secs = at.sec + frac / ten;
    let frac = frac % ten;
    if negative && (secs, frac) != (0, 0) {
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

/// `d` as a duration: "120 ms", "3.4 s", "2 min 05 s", "1 h 02 min", "2 d 03 h".
///
/// Under a minute it has three significant digits in the largest unit that keeps one before the point; from there the
/// two largest units. A negative one starts with a minus.
pub fn duration(d: FloatSecs) -> impl fmt::Display {
    fmt::from_fn(move |f| write_duration(f, d))
}

/// Units of a duration under a minute, largest first: name and seconds of one.
const SMALL_UNITS: [(&str, f64); 5] = [("s", 1.0), ("ms", 1e-3), ("µs", 1e-6), ("ns", 1e-9), ("ps", 1e-12)];
/// From this many seconds a duration is written in minutes: what would round to "60 s".
const MINUTES_FROM_S: f64 = 59.95;

fn write_duration(f: &mut fmt::Formatter<'_>, d: FloatSecs) -> fmt::Result {
    let seconds = d.get();
    if !seconds.is_finite() {
        return write!(f, "{seconds} s");
    }
    if seconds < 0.0 {
        f.write_char(MINUS)?;
    }
    let s = seconds.abs();
    if s >= MINUTES_FROM_S {
        #[expect(clippy::cast_possible_truncation, reason = "a float past i128 saturates")]
        let whole = s.round() as i128;
        if whole < HOUR_S {
            return write!(f, "{} min {:02} s", whole / MIN_S, whole % MIN_S);
        }
        let minutes = (whole + MIN_S / 2) / MIN_S;
        if minutes < DAY_S / MIN_S {
            return write!(f, "{} h {:02} min", minutes / 60, minutes % 60);
        }
        let hours = (whole + HOUR_S / 2) / HOUR_S;
        return write!(f, "{} d {:02} h", hours / 24, hours % 24);
    }
    let (name, one) = SMALL_UNITS.iter().copied().find(|(_, one)| s >= *one).unwrap_or(("ps", 1e-12));
    let v = s / one;
    let digits = if v >= 100.0 {
        0
    } else if v >= 10.0 {
        1
    } else {
        2
    };
    let mut buf = StackText::<32>::new();
    write!(buf, "{v:.digits$}")?;
    let t = buf.as_str();
    // trailing zeros are dropped: 1.50 ms reads 1.5 ms
    let t = if t.contains('.') {
        t.trim_end_matches('0').trim_end_matches('.')
    } else {
        t
    };
    write!(f, "{t} {name}")
}

/// Seconds in one of the unit `symbol`, where it is the second or a part of it.
pub(crate) fn seconds_per(symbol: &str) -> Option<f64> {
    match symbol {
        "s" => Some(1.0),
        "ms" => Some(1e-3),
        "\u{b5}s" | "us" => Some(1e-6),
        "ns" => Some(1e-9),
        _ => None,
    }
}

/// `v` of the unit `symbol` as a time, where it is a minute or more: what is written as a [duration].
pub(crate) fn long_time(v: f64, symbol: &str) -> Option<FloatSecs> {
    let s = v * seconds_per(symbol)?;
    (s.is_finite() && s.abs() >= MINUTES_FROM_S).then_some(FloatSecs::of(s))
}

#[cfg(test)]
mod tests {
    use eventfull_time::{Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick};
    use exact_units::Magnitude;

    use super::{clock_time, duration};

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

    #[test]
    fn durations_from_picoseconds_to_days() {
        let cases = [
            (0.0, "0 ps"),
            (12e-9, "12 ns"),
            (310e-6, "310 µs"),
            (0.12, "120 ms"),
            (1.5e-3, "1.5 ms"),
            (3.4, "3.4 s"),
            (35.0, "35 s"),
            (59.97, "1 min 00 s"),
            (125.0, "2 min 05 s"),
            (3599.7, "1 h 00 min"),
            (3600.0, "1 h 00 min"),
            (3720.0, "1 h 02 min"),
            (86_400.0, "1 d 00 h"),
            (183_600.0, "2 d 03 h"),
            (-125.0, "\u{2212}2 min 05 s"),
        ];
        for (s, want) in cases {
            assert_eq!(duration(FloatSecs::of(s)).to_string(), want, "{s} s");
        }
    }
}
