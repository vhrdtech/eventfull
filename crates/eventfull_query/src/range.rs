//! A range of a track's time, as it is typed and as answers say it.

use eventfull_export::parse_seconds;
use eventfull_time::{Clock, ClockOrigin, Tick, TickSpan};
use eventfull_view::ruler::days_from_civil;
use eventfull_view::time_text::{clock_time, duration_on};
use exact_units::Secs;
use serde::Serialize;

use crate::error::QueryError;

/// A day of a UTC date: no leap second.
const DAY: Secs<i64> = Secs::new(86_400);
/// Characters of a typed time.
const TIME_CHARS_MAX: usize = 40;

/// A stretch of a clock's time, its end not in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Span {
    /// The first tick; none for an open start.
    pub start: Option<i64>,
    /// One past the last tick; none for an open end.
    pub end: Option<i64>,
    /// Both in words, as times of the clock; one time for an instant.
    pub text: String,
    /// How long it is; empty with an open end.
    pub length: String,
}

impl Span {
    /// `span` on `clock`; ticks alone where the clock is not known.
    pub(crate) fn of(clock: Option<&Clock>, span: TickSpan) -> Self {
        let (start, end) = (span.start().0, span.end().0);
        let open = start == i64::MIN || end == i64::MAX;
        let ticks = i128::from(end) - i128::from(start);
        Self {
            start: (start != i64::MIN).then_some(start),
            end: (end != i64::MAX).then_some(end),
            text: match clock {
                // an instant: its end would read as the same time
                Some(c) if ticks <= 1 => clock_time(c, span.start(), None).to_string(),
                None if ticks <= 1 => format!("tick {start}"),
                Some(c) => eventfull_view::inspect::time::span_text(c, span),
                None => format!("ticks {start} to {end}"),
            },
            length: match clock {
                Some(c) if !open => duration_on(c, ticks).to_string(),
                _ => String::new(),
            },
        }
    }
}

/// The range `from` to `to` on `clock`; `first` is the track's first tick, what a `+` counts from.
pub(crate) fn range(clock: Option<&Clock>, first: Option<Tick>, (from, to): (Option<&str>, Option<&str>)) -> Result<TickSpan, QueryError> {
    let read = |name, text: Option<&str>, open| match text {
        None => Ok(Tick(open)),
        Some(t) => at(clock, first, t).map_err(|why| QueryError::Argument { name, why }),
    };
    let (start, end) = (read("from", from, i64::MIN)?, read("to", to, i64::MAX)?);
    TickSpan::new(start, end)
        .filter(|s| !s.is_instant())
        .ok_or_else(|| QueryError::Argument { name: "to", why: "it is not after \"from\"".to_owned() })
}

/// The tick `text` names.
fn at(clock: Option<&Clock>, first: Option<Tick>, text: &str) -> Result<Tick, String> {
    let text = text.trim();
    if text.len() > TIME_CHARS_MAX {
        return Err(format!("a time has at most {TIME_CHARS_MAX} characters"));
    }
    if let Ok(tick) = text.parse::<i64>()
        && !text.starts_with('+')
    {
        return Ok(Tick(tick));
    }
    let unread = || {
        format!(
            "\"{}\" is no time: a tick (1200), 1.5s, 20ms, 0:01:30.5, +2s after the start, or a UTC date",
            crate::text::name(text)
        )
    };
    let clock = clock.ok_or_else(|| "the track's clock is not known: give ticks".to_owned())?;
    if let Some(after) = text.strip_prefix('+') {
        let first = first.ok_or_else(|| "the track has no data to count from".to_owned())?;
        let after = length(clock, after).ok_or_else(unread)?;
        return first.0.checked_add(after.0).map(Tick).ok_or_else(|| "past the clock's end".to_owned());
    }
    if text.contains('T') {
        if clock.origin() != ClockOrigin::UnixEpoch {
            return Err(format!("clock \"{}\" does not count from a date", crate::text::name(clock.label())));
        }
        return date(clock, text).ok_or_else(unread);
    }
    length(clock, text).or_else(|| of_day(clock, text)).ok_or_else(unread)
}

/// `text` as a decimal number with its unit: `1.5s`, `-20ms`.
pub(crate) fn length(clock: &Clock, text: &str) -> Option<Tick> {
    let units = [("ms", 3), ("us", 6), ("µs", 6), ("ns", 9), ("s", 0)];
    let (number, places) = units.iter().find_map(|(u, places)| Some((text.strip_suffix(u)?.trim_end(), *places)))?;
    parse_seconds(clock, &point_moved(number, places))
}

/// `number` over ten to the `places`, exactly.
fn point_moved(number: &str, places: usize) -> String {
    let (sign, number) = number.strip_prefix('-').map_or(("", number), |n| ("-", n));
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() {
        // no number: parse_seconds refuses it
        return String::new();
    }
    let whole = format!("{whole:0>width$}", width = places + 1);
    let (whole, moved) = whole.split_at_checked(whole.len() - places).unwrap_or((&whole, ""));
    format!("{sign}{whole}.{moved}{part}")
}

/// `text` as answers write a time: `1:02:03.5`, `2:03.5`.
fn of_day(clock: &Clock, text: &str) -> Option<Tick> {
    let (sign, text) = text.strip_prefix('-').map_or(("", text), |t| ("-", t));
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let parts: Vec<&str> = whole.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut s: i128 = 0;
    for p in parts {
        s = s.checked_mul(60)?.checked_add(i128::from(p.parse::<u32>().ok()?))?;
    }
    parse_seconds(clock, &format!("{sign}{s}.{part}"))
}

/// `text` as a UTC date with its time: `2026-12-04T10:00:00.25Z`.
fn date(clock: &Clock, text: &str) -> Option<Tick> {
    let (day, time) = text.strip_suffix('Z').unwrap_or(text).split_once('T')?;
    let mut fields = day.splitn(3, '-').map(|f| f.parse::<u16>().ok());
    let (y, m, d) = (fields.next()??, fields.next()??, fields.next()??);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(i128::from(y), i128::from(m), i128::from(d));
    if days < 0 {
        // the part of a second below counts up from the whole ones, which a date before 1970 has negative
        return None;
    }
    let (whole, part) = time.split_once('.').unwrap_or((time, "0"));
    let mut s: i128 = 0;
    let parts: Vec<&str> = whole.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for i in 0..3 {
        let n = parts.get(i).map_or(Some(0), |p| p.parse::<u8>().ok())?;
        s = s * 60 + i128::from(n);
    }
    parse_seconds(clock, &format!("{}.{part}", days * i128::from(DAY.get()) + s))
}

#[cfg(test)]
mod tests {
    use eventfull_samples::{clock, ns_clock};
    use eventfull_time::ClockKey;

    use super::*;

    #[test]
    fn a_time_reads_in_each_way_it_is_written() {
        let ns = ns_clock().expect("a clock");
        let read = |t: &str| at(Some(&ns), Some(Tick(100)), t).map(|t| t.0);
        for (text, tick) in [
            ("1200", 1200),
            ("-3", -3),
            ("1.5s", 1_500_000_000),
            ("20ms", 20_000_000),
            ("1.25 us", 1250),
            ("-7ns", -7),
            ("+1us", 1100),
            ("1:02:03.5", 3_723_500_000_000),
            ("2:03", 123_000_000_000),
        ] {
            assert_eq!(read(text), Ok(tick), "{text}");
        }
        for bad in ["", "s", "1.5", "1h", "1:2:3:4", "+", "é", "1é2ms", "9999999999999s"] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_range_ends_after_it_starts() {
        let c = clock(ClockKey(1), exact_ns(), "c").expect("a clock");
        assert!(range(Some(&c), None, (Some("5"), Some("5"))).is_err());
        assert!(range(None, None, (Some("1s"), None)).is_err(), "a time needs a clock");
        let all = range(None, None, (None, None)).expect("all");
        assert_eq!((all.start().0, all.end().0), (i64::MIN, i64::MAX));
        assert_eq!(Span::of(Some(&c), all).start, None);
    }

    #[test]
    fn a_utc_date_reads_on_a_clock_that_counts_from_one() {
        let rate = eventfull_time::Rate::new(exact_ns());
        let wall = Clock::with_tick_resolution(ClockKey(2), ClockOrigin::UnixEpoch, rate, "wall".into()).expect("a clock");
        let read = |t: &str| at(Some(&wall), None, t).map(|t| t.0);
        assert_eq!(read("2026-12-04T10:00:00.25Z"), Ok(1_796_378_400_250_000_000));
        assert_eq!(read("1970-01-02T00:01"), Ok(86_460_000_000_000));
        for bad in ["2026-13-04T10:00:00Z", "2026-12-04T", "2026-12T10:00", "1969-12-31T23:59:59Z", "T"] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
        let boot = ns_clock().expect("a clock");
        assert!(at(Some(&boot), None, "2026-12-04T10:00:00Z").is_err());
    }

    fn exact_ns() -> exact_units::Magnitude {
        exact_units::Magnitude::pow10(9)
    }
}
