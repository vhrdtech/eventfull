//! Times as text: seconds of a clock as exact decimals and back, and UTC dates.

use core::fmt::Write as _;

use eventfull_core::Tick;
use eventfull_time::Clock;
use eventfull_view::civil_from_days;
use exact_units::origins::UnixSecs;
use exact_units::{Nanos, Point, Secs};

/// Characters of one time a CSV may give.
const SECONDS_CHARS_MAX: usize = 40;
const NS_PER_S: i128 = 1_000_000_000;
const S_PER_DAY: i128 = 86_400;

/// Ticks per second of `clock` as `num / den`; none for a clock that counts places.
fn rate(clock: &Clock) -> Option<(i128, i128)> {
    let (num, den) = clock.ticks_per_second()?.parts();
    Some((i128::from(num), i128::from(den)))
}

/// A time since the Unix epoch: its whole second, and the nanoseconds past it.
pub(crate) type SinceEpoch = (UnixSecs<i64>, Nanos<u32>);

/// `ns` nanoseconds since the Unix epoch as its whole second and the nanoseconds past it; none past `i64` seconds.
// spirit-level: allow(C0033) exact_units stores no i128, and an i64 tick scaled to nanoseconds needs 128 bits
fn split(ns: i128) -> Option<SinceEpoch> {
    let s = i64::try_from(ns.div_euclid(NS_PER_S)).ok()?;
    let part = u32::try_from(ns.rem_euclid(NS_PER_S)).expect("a remainder of 10^9 fits u32");
    Some((Point::new(Secs::new(s)), Nanos::new(part)))
}

/// `tick` of a clock counted from the Unix epoch, as a time since it; none past `i64` seconds.
pub(crate) fn since_epoch(clock: &Clock, tick: Tick) -> Option<SinceEpoch> {
    let (num, den) = rate(clock)?;
    split(i128::from(tick.0) * den * NS_PER_S / num)
}

/// Decimals that tell ticks of a clock of `num / den` ticks a second apart: the fewest whose step is no longer than one
/// tick.
fn decimals((num, den): (i128, i128)) -> u32 {
    let (mut d, mut step) = (0, den);
    while step < num && d < 19 {
        step *= 10;
        d += 1;
    }
    d
}

/// `tick` of `clock` in seconds from its tick 0, to the fewest decimals that tell its ticks apart, trailing zeros dropped: [parse_seconds] reads the
/// same tick back. None on a clock that counts places.
pub fn seconds(clock: &Clock, tick: Tick) -> Option<String> {
    let (num, den) = rate(clock)?;
    let d = decimals((num, den));
    let scale = 10_i128.pow(d);
    let scaled = div_round(i128::from(tick.0) * den * scale, num);
    let sign = if scaled < 0 { "-" } else { "" };
    let (whole, part) = (scaled.unsigned_abs() / scale.unsigned_abs(), scaled.unsigned_abs() % scale.unsigned_abs());
    let mut out = format!("{sign}{whole}");
    if part != 0 {
        let digits = format!("{part:0width$}", width = d as usize);
        out.push('.');
        out.push_str(digits.trim_end_matches('0'));
    }
    Some(out)
}

/// The tick of `clock` nearest to `text` seconds; none for text that is no decimal number, or a time past the clock's
/// ticks.
pub fn parse_seconds(clock: &Clock, text: &str) -> Option<Tick> {
    if text.len() > SECONDS_CHARS_MAX {
        return None;
    }
    let (negative, text) = text.strip_prefix('-').map_or((false, text), |t| (true, t));
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty() || !whole.bytes().chain(part.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value: i128 = 0;
    for b in whole.bytes().chain(part.bytes()) {
        value = value.checked_mul(10)?.checked_add(i128::from(b - b'0'))?;
    }
    let scale = 10_i128.checked_pow(u32::try_from(part.len()).ok()?)?;
    let (num, den) = rate(clock)?;
    let tick = div_round(value.checked_mul(num)?, scale.checked_mul(den)?);
    i64::try_from(if negative { -tick } else { tick }).ok().map(Tick)
}

/// `n / d` to the nearest, halves away from zero; `d` is positive.
fn div_round(n: i128, d: i128) -> i128 {
    let q = (n.abs() + d / 2) / d;
    if n < 0 { -q } else { q }
}

/// A wall tick (ns since the Unix epoch) as a UTC date and time.
#[expect(clippy::missing_panics_doc, reason = "i64 nanoseconds always fit i64 seconds")]
pub fn utc_of_wall(wall: Tick) -> String {
    utc(split(i128::from(wall.0)).expect("i64 nanoseconds fit i64 seconds"))
}

/// `at` as a UTC date and time, `2026-12-04T10:00:00.25Z`.
pub(crate) fn utc((second, part): SinceEpoch) -> String {
    let (s, part) = (i128::from(second.get().get()), part.get());
    let (days, of_day) = (s.div_euclid(S_PER_DAY), s.rem_euclid(S_PER_DAY));
    let (y, m, d) = civil_from_days(days);
    let mut out = format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", of_day / 3600, of_day / 60 % 60, of_day % 60);
    if part != 0 {
        let digits = format!("{part:09}");
        write!(out, ".{}", digits.trim_end_matches('0')).expect("a String takes every write");
    }
    out.push('Z');
    out
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate};
    use exact_units::Magnitude;

    use super::*;

    fn clock(rate: Magnitude) -> Clock {
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::RunStart, Rate::new(rate), "c".into()).expect("a clock")
    }

    #[test]
    fn seconds_read_back_as_their_tick() {
        for rate in [1_u64, 32_768, 3_000_000, 1_000_000_000] {
            let c = clock(Magnitude::ratio(rate, 1));
            for t in [i64::MIN / 2, -32_769, -1, 0, 1, 7, 32_767, 1_000_000_007, i64::MAX / 2] {
                let text = seconds(&c, Tick(t)).expect("a clock of time");
                assert_eq!(parse_seconds(&c, &text), Some(Tick(t)), "{rate} Hz, {text}");
            }
        }
        let ns = clock(Magnitude::pow10(9));
        assert_eq!(seconds(&ns, Tick(-1_500_000_000)).as_deref(), Some("-1.5"));
        for bad in ["", "-", ".5", "1.5.0", "1e3", " 1", "1,5"] {
            assert_eq!(parse_seconds(&ns, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn dates_are_utc() {
        assert_eq!(utc_of_wall(Tick(0)), "1970-01-01T00:00:00Z");
        assert_eq!(utc_of_wall(Tick(1_763_200_000_250_000_000)), "2025-11-15T09:46:40.25Z");
    }
}
