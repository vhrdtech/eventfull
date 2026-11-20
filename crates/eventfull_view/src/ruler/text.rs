//! The ruler's texts: wall times, offsets, durations and rates, fraction digits grouped by three (TL-47).
//!
//! Every value is exact: a time is an [Instant] on a [Grid], a duration `units / per_s` seconds. A text that had to
//! round its value starts with [APPROX] ("~11 ms", "~42.6 Hz"); one without it is the value itself.

use super::ladder::{DAY_S, Rung};
use crate::exact::{Grid, Instant, civil_from_days, div_round, gcd, group3, pow10};
use std::fmt::Write as _;

/// Groups fraction digits by three.
pub const THIN_SPACE: char = '\u{2009}';
/// The minus sign of offsets.
pub const MINUS: char = '\u{2212}';
/// Marks a text whose value was rounded.
pub const APPROX: char = '~';
/// Groups the digits of long years by three; no place to split a label.
pub const YEAR_GROUP: char = '\u{202F}';
/// Whole numbers of this many digits and more are grouped by three: years by [YEAR_GROUP], hours by [THIN_SPACE].
pub const GROUP_FROM_DIGITS: usize = 5;
/// The most fraction digits an exact text shows: past them a value reads rounded, with [APPROX].
pub const EXACT_DIGITS_MAX: u32 = 36;

/// How much of a wall time a text shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WallShape {
    /// "2026".
    Year,
    /// "2026-11".
    Month,
    /// "2026-11-18".
    Day,
    /// "2026-11-18 12:03", or "12:03" on a clock without a calendar.
    Minutes,
    /// "… 12:03:14".
    Seconds,
    /// "… 12:03:14.452 820" with this many fraction digits, a multiple of three: the value rounded to them ("… 12:03:14"
    /// for none).
    Fraction(u32),
}

impl WallShape {
    /// The shape a label of `rung` needs; `calendar`: the clock counts from the Unix epoch.
    pub fn of(rung: Rung, calendar: bool) -> Self {
        match rung {
            Rung::Years(_) => Self::Year,
            Rung::Months(_) => Self::Month,
            Rung::Days(_) => Self::Day,
            Rung::Secs(n) if calendar && n % DAY_S == 0 => Self::Day,
            Rung::Secs(n) if n % 60 == 0 => Self::Minutes,
            Rung::Secs(_) => Self::Seconds,
            Rung::Sub { .. } => Self::Fraction(rung.digits()),
        }
    }
}

/// Pushes `frac` (a fraction of `digits` digits) grouped by three.
fn push_fraction(out: &mut String, frac: i128, digits: u32) {
    let f = format!("{frac:0width$}", width = digits as usize);
    for (i, c) in f.chars().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(THIN_SPACE);
        }
        out.push(c);
    }
}

/// `t` as whole seconds and a fraction of `digits` digits, rounded half up; whether that was exact. `None` where
/// the digits pass `i128`.
fn split_digits(t: Instant, g: &Grid, digits: u32) -> Option<(i128, i128, bool)> {
    let (frac, exact) = scaled_round(t.sub, g.per_s(), pow10(digits))?;
    let ten = pow10(digits);
    Some((t.sec + frac.div_euclid(ten), frac.rem_euclid(ten), exact))
}

/// The fraction digits, a multiple of three, that write `sub / per_s` exactly; `None` where its decimal does not
/// terminate within [EXACT_DIGITS_MAX] digits.
pub fn exact_digits(sub: i128, per_s: i128) -> Option<u32> {
    let mut d = per_s / gcd(sub, per_s).max(1);
    let (mut twos, mut fives) = (0, 0);
    while d % 2 == 0 {
        d /= 2;
        twos += 1;
    }
    while d % 5 == 0 {
        d /= 5;
        fives += 1;
    }
    let k = group3(u32::max(twos, fives));
    (d == 1 && k <= EXACT_DIGITS_MAX).then_some(k)
}

/// `n` in decimal, grouped by three with `sep` from [GROUP_FROM_DIGITS] digits on.
fn grouped(n: u128, sep: char) -> String {
    let digits = n.to_string();
    if digits.len() < GROUP_FROM_DIGITS {
        return digits;
    }
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// A year: four digits at least, grouped from five on, a minus before year 0.
fn push_year(out: &mut String, y: i128) {
    if y < 0 {
        out.push(MINUS);
    }
    let a = y.unsigned_abs();
    if a < 10_000 {
        write!(out, "{a:04}").expect("writing to a String cannot fail");
    } else {
        out.push_str(&grouped(a, YEAR_GROUP));
    }
}

/// The wall time `t` in `shape`.
///
/// `calendar`: the clock counts from the Unix epoch, so the text is a UTC date and time of day (days of 86 400 s, no
/// leap seconds); otherwise hours count on from the origin, with a minus before it. [WallShape::Fraction] rounds to its
/// digits (at most [EXACT_DIGITS_MAX]) and then starts with [APPROX]; the other shapes name the year, month, day,
/// minute or second the instant lies in. Years and hours of [GROUP_FROM_DIGITS] digits and more are grouped by three.
pub fn fmt_wall(t: Instant, g: &Grid, shape: WallShape, calendar: bool) -> String {
    let digits = match shape {
        WallShape::Fraction(d) => d.min(EXACT_DIGITS_MAX),
        _ => 0,
    };
    let mut out = String::new();
    let (neg, t) = if !calendar && t.sec < 0 {
        (true, g.sub(Instant { sec: 0, sub: 0 }, t))
    } else {
        (false, t)
    };
    let (secs, frac, exact, digits) = match shape {
        WallShape::Fraction(_) => {
            if let Some((s, f, e)) = split_digits(t, g, digits) {
                (s, f, e, digits)
            } else {
                // the grid's digits always fit
                let d = digits.min(g.digits());
                let (s, f, e) = split_digits(t, g, d).unwrap_or((t.sec, 0, t.sub == 0));
                (s, f, e, d)
            }
        }
        _ => (t.sec, 0, true, 0),
    };
    if !exact {
        out.push(APPROX);
    }
    if neg {
        out.push(MINUS);
    }
    let (day, tod) = (secs.div_euclid(DAY_S), secs.rem_euclid(DAY_S));
    if calendar {
        let (y, m, d) = civil_from_days(day);
        push_year(&mut out, y);
        match shape {
            WallShape::Year => return out,
            WallShape::Month => {
                write!(out, "-{m:02}").expect("writing to a String cannot fail");
                return out;
            }
            _ => write!(out, "-{m:02}-{d:02}").expect("writing to a String cannot fail"),
        }
        if shape == WallShape::Day {
            return out;
        }
        out.push(' ');
    }
    let (h, mi, s) = if calendar {
        (tod / 3600, tod / 60 % 60, tod % 60)
    } else {
        (secs / 3600, secs / 60 % 60, secs % 60)
    };
    if h >= 10_000 {
        out.push_str(&grouped(h.unsigned_abs(), THIN_SPACE));
    } else {
        write!(out, "{h:02}").expect("writing to a String cannot fail");
    }
    write!(out, ":{mi:02}").expect("writing to a String cannot fail");
    if matches!(shape, WallShape::Seconds | WallShape::Fraction(_)) {
        write!(out, ":{s:02}").expect("writing to a String cannot fail");
    }
    if digits > 0 {
        out.push('.');
        push_fraction(&mut out, frac, digits);
    }
    out
}

/// The wall time of `t` in full.
///
/// As many fraction digits as write it exactly, at least the grid's, so a tick's time shows down to the tick
/// ("12:03:14.452 837 400"); [APPROX] with the grid's digits only where its decimal does not terminate.
pub fn fmt_wall_exact(t: Instant, g: &Grid, calendar: bool) -> String {
    let d = exact_digits(t.sub, g.per_s()).map_or(g.digits(), |d| d.max(g.digits()));
    fmt_wall(t, g, WallShape::Fraction(d), calendar)
}

/// Seconds `t` from the clock's origin with `digits` fraction digits: "1234.560 s".
pub fn fmt_seconds(t: Instant, g: &Grid, digits: u32) -> String {
    let mut out = String::new();
    let t = if t.sec < 0 {
        out.push(MINUS);
        g.sub(Instant { sec: 0, sub: 0 }, t)
    } else {
        t
    };
    let digits = digits.min(g.digits());
    let (secs, frac, exact) = split_digits(t, g, digits).unwrap_or((t.sec, 0, t.sub == 0));
    if !exact {
        out.insert(0, APPROX);
    }
    out.push_str(&secs.to_string());
    if digits > 0 {
        out.push('.');
        push_fraction(&mut out, frac, digits);
    }
    out.push_str(" s");
    out
}

/// `a · m / b` rounded half up and whether it was exact, for `a >= 0`, `b > 0`, `m > 0`; `None` past `i128`.
fn scaled_round(a: i128, b: i128, m: i128) -> Option<(i128, bool)> {
    let g = gcd(m, b);
    let (m, b) = (m / g, b / g);
    let (q, r) = (a / b, a % b);
    let (lo, exact) = div_round(r.checked_mul(m)?, b);
    Some((q.checked_mul(m)?.checked_add(lo)?, exact))
}

/// Units of a duration, finest first: name and decimal exponent below a second.
const DUR_UNITS: [(&str, u32); 6] = [("fs", 15), ("ps", 12), ("ns", 9), ("µs", 6), ("ms", 3), ("s", 0)];
/// Seconds print in seconds below this many hundredths (120 s); longer ones in minutes.
const SECONDS_HUNDREDTHS_MAX: i128 = 12_000;
/// Minutes print below this many seconds (2 h); longer ones in hours.
const MINUTES_S_MAX: i128 = 7_200;
/// Hours print below this many tenths of an hour (48 h); longer ones in days.
const HOURS_TENTHS_MAX: i128 = 480;

/// `r` hundredths with as many decimals as it needs, at most two.
fn hundredths(r: i128) -> String {
    match (r % 100, r % 10) {
        (0, _) => format!("{}", r / 100),
        (_, 0) => format!("{}.{}", r / 100, r % 100 / 10),
        _ => format!("{}.{:02}", r / 100, r % 100),
    }
}

/// `r` tenths with one decimal unless whole.
fn tenths(r: i128) -> String {
    if r % 10 == 0 {
        format!("{}", r / 10)
    } else {
        format!("{}.{}", r / 10, r % 10)
    }
}

/// The magnitude of a duration: the value rounded to the digits shown, then the unit; whether that was exact.
fn magnitude(a: i128, per_s: i128) -> (String, bool) {
    for (name, e) in DUR_UNITS {
        let Some((r, exact)) = scaled_round(a, per_s, 100 * pow10(e)) else {
            continue;
        };
        let max = if e == 0 { SECONDS_HUNDREDTHS_MAX } else { 100_000 };
        if r < max {
            return (format!("{} {name}", hundredths(r)), exact);
        }
    }
    if let Some((s, exact)) = scaled_round(a, per_s, 1)
        && s < MINUTES_S_MAX
    {
        let (m, sec) = (s / 60, s % 60);
        let text = if sec == 0 {
            format!("{m} min")
        } else {
            format!("{m}:{sec:02} min")
        };
        return (text, exact);
    }
    if let Some((r, exact)) = per_s.checked_mul(3600).and_then(|b| scaled_round(a, b, 10))
        && r < HOURS_TENTHS_MAX
    {
        return (format!("{} h", tenths(r)), exact);
    }
    match per_s.checked_mul(DAY_S).and_then(|b| scaled_round(a, b, 10)) {
        Some((r, exact)) => (format!("{} d", tenths(r)), exact),
        None => (format!("{:.1} d", a as f64 / per_s as f64 / DAY_S as f64), false),
    }
}

fn signed(units: i128, per_s: i128, plus: bool) -> String {
    if units == 0 {
        return if plus { "0".into() } else { "0 s".into() };
    }
    let (body, exact) = magnitude(units.checked_abs().unwrap_or(i128::MAX), per_s);
    let mut out = String::new();
    if !exact {
        out.push(APPROX);
    }
    if units < 0 {
        out.push(MINUS);
    } else if plus {
        out.push('+');
    }
    out.push_str(&body);
    out
}

/// A duration of `units / per_s` seconds: "23.5 ms", "1.2 s", "3:20 min", "6 h", "2.5 d"; a minus when negative.
///
/// The value is rounded to the digits shown before the unit is picked, so 999 999 999 ns reads "~1 s", never
/// "1000 ms".
pub fn fmt_dur(units: i128, per_s: i128) -> String {
    signed(units, per_s, false)
}

/// A signed offset of `units / per_s` seconds: "+20 ms", "−1.5 µs", "0".
pub fn fmt_off(units: i128, per_s: i128) -> String {
    signed(units, per_s, true)
}

/// Rate prefixes, by thousands.
const HZ_UNITS: [&str; 5] = ["Hz", "kHz", "MHz", "GHz", "THz"];
/// Significant digits of a rate.
const HZ_DIGITS: u32 = 4;

/// The rate of one event per `units / per_s` seconds (`units > 0`) to four significant digits, trailing zeros of an
/// exact value left out: "~42.55 Hz", "4 kHz", "~250.6 kHz".
pub fn fmt_hz(units: i128, per_s: i128) -> String {
    let rough = || format!("{APPROX}{:.3e} Hz", per_s as f64 / units as f64);
    let mut pick = None;
    for (j, name) in HZ_UNITS.iter().enumerate() {
        let Some(b) = units.checked_mul(pow10(3 * j as u32)) else { break };
        let whole = per_s / b.max(1);
        pick = Some((b, whole, *name));
        if whole < 1000 {
            break;
        }
    }
    let Some((b, whole, name)) = pick else { return rough() };
    let mut dec = HZ_DIGITS.saturating_sub(whole.max(1).ilog10() + 1);
    let Some((mut r, exact)) = scaled_round(per_s, b, pow10(dec)) else {
        return rough();
    };
    while exact && dec > 0 && r % 10 == 0 {
        r /= 10;
        dec -= 1;
    }
    let ten = pow10(dec);
    let approx = if exact { "" } else { "~" };
    match dec {
        0 => format!("{approx}{r} {name}"),
        _ => format!("{approx}{}.{:0w$} {name}", r / ten, r % ten, w = dec as usize),
    }
}

/// Fraction digits a duration shows where its decimal does not terminate.
const DUR_APPROX_DIGITS: u32 = 3;
/// SI units of a duration in full: decimal exponents below a second.
const DUR_EXPONENTS: [u32; 6] = [0, 3, 6, 9, 12, 15];

/// A duration of `units / per_s` seconds in full.
///
/// Fraction digits in groups of three, as many as write it exactly ("3.990 µs", "23.500 ms", "30.517 578 125 µs");
/// `DUR_APPROX_DIGITS` and [APPROX] where its decimal does not terminate ("~333.333 ms").
///
/// From 2 min on it reads as a clock: "m:ss min", "h:mm:ss h", "d d hh:mm:ss", with the same fraction.
pub fn fmt_dur_exact(units: i128, per_s: i128) -> String {
    if units == 0 {
        return "0 s".into();
    }
    let a = units.checked_abs().unwrap_or(i128::MAX);
    let sign = if units < 0 { MINUS.to_string() } else { String::new() };
    let whole = a / per_s;
    let exact_s = exact_digits(a % per_s, per_s);
    let si = whole < SECONDS_HUNDREDTHS_MAX / 100;
    // the largest unit in which the value is 1 or more, seconds at most
    let e = if si {
        DUR_EXPONENTS
            .into_iter()
            .find(|e| a.checked_mul(pow10(*e)).is_none_or(|x| x >= per_s))
            .unwrap_or(15)
    } else {
        0
    };
    let d = exact_s.map_or(DUR_APPROX_DIGITS, |k| group3(k.saturating_sub(e)));
    let Some((n, _)) = (e + d <= EXACT_DIGITS_MAX).then(|| scaled_round(a, per_s, pow10(e + d))).flatten() else {
        return fmt_dur(units, per_s);
    };
    let lead = if exact_s.is_some() { "" } else { "~" };
    let (int, frac) = (n / pow10(d), n % pow10(d));
    let mut fr = String::new();
    if d > 0 {
        fr.push('.');
        push_fraction(&mut fr, frac, d);
    }
    if si {
        let name = DUR_UNITS.iter().find(|(_, x)| *x == e).map_or("s", |(n, _)| n);
        return format!("{lead}{sign}{int}{fr} {name}");
    }
    let (m, sec) = (int / 60, int % 60);
    if int < MINUTES_S_MAX {
        return format!("{lead}{sign}{m}:{sec:02}{fr} min");
    }
    let (h, mi) = (m / 60, m % 60);
    if h < HOURS_TENTHS_MAX / 10 {
        return format!("{lead}{sign}{h}:{mi:02}:{sec:02}{fr} h");
    }
    format!("{lead}{sign}{} d {:02}:{mi:02}:{sec:02}{fr}", h / 24, h % 24)
}

/// A selection's extent in full, "Δ 23.500 ms", and its rate, "~42.55 Hz", for spans of a second and shorter.
pub fn delta(units: i128, per_s: i128) -> (String, Option<String>) {
    let rate = (units > 0 && units <= per_s).then(|| fmt_hz(units, per_s));
    (format!("Δ {}", fmt_dur_exact(units, per_s)), rate)
}

/// The ruler's size (S30, an app setting: the user's, across projects), apart from the app's zoom: its text, combs
/// and thickness grow by [RulerSize::factor], its scale along the axis stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RulerSize {
    /// 85 %.
    P85,
    /// 100 %, the design's sizes.
    #[default]
    P100,
    /// 115 %.
    P115,
    /// 125 %.
    P125,
    /// 150 %.
    P150,
}

impl RulerSize {
    /// Every size, smallest first.
    pub const ALL: [Self; 5] = [Self::P85, Self::P100, Self::P115, Self::P125, Self::P150];

    /// The size in percent of the design's.
    pub fn percent(self) -> u16 {
        match self {
            Self::P85 => 85,
            Self::P100 => 100,
            Self::P115 => 115,
            Self::P125 => 125,
            Self::P150 => 150,
        }
    }

    /// The factor on the design's sizes.
    pub fn factor(self) -> f64 {
        f64::from(self.percent()) / 100.0
    }
}

/// How a calendar date reads (S29, an app setting): "18 Nov 2026", the default, or ISO 8601, "2026-11-18".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DateStyle {
    /// "18 Nov 2026"; a label past a prefix holding the year reads "18 Nov", one holding the month "18".
    #[default]
    DayMonthYear,
    /// "2026-11-18".
    Iso,
}

/// Month names of [DateStyle::DayMonthYear].
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// How much of the date an ISO prefix holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Nothing,
    Year,
    YearMonth,
    Date,
}

fn holds(prefix: &str) -> Holds {
    let p = prefix.trim_start_matches(APPROX);
    if p.contains(' ') {
        return Holds::Date;
    }
    match p.matches('-').count() {
        1 => Holds::Year,
        2 => Holds::YearMonth,
        _ => Holds::Nothing,
    }
}

fn month(mm: &str) -> Option<&'static str> {
    MONTHS.get(mm.parse::<usize>().ok()?.checked_sub(1)?).copied()
}

fn day(dd: &str) -> &str {
    dd.strip_prefix('0').unwrap_or(dd)
}

/// An ISO date with [APPROX] before it ("~2026-11-18", "2026-11", "2026") as day, month and year.
fn dmy_date(iso: &str) -> String {
    let (lead, d) = match iso.strip_prefix(APPROX) {
        Some(r) => ("~", r),
        None => ("", iso),
    };
    let parts: Vec<&str> = d.split('-').collect();
    match parts.as_slice() {
        [y, m, dd] => month(m).map_or_else(|| iso.to_owned(), |m| format!("{lead}{} {m} {y}", day(dd))),
        [y, m] => month(m).map_or_else(|| iso.to_owned(), |m| format!("{lead}{m} {y}")),
        _ => iso.to_owned(),
    }
}

/// An ISO wall-time prefix (see [split_prefix]) in [DateStyle::DayMonthYear]: "2026-" reads "2026", "2026-11-"
/// "Nov 2026", "2026-11-18 12:03:" "18 Nov 2026 12:03:".
pub fn dmy_prefix(prefix: &str) -> String {
    match holds(prefix) {
        Holds::Nothing => prefix.to_owned(),
        Holds::Year => prefix.trim_end_matches('-').to_owned(),
        Holds::YearMonth => dmy_date(prefix.trim_end_matches('-')),
        Holds::Date => match prefix.split_once(' ') {
            Some((date, rest)) => format!("{} {rest}", dmy_date(date)),
            None => prefix.to_owned(),
        },
    }
}

/// An ISO wall-time label past `prefix` in [DateStyle::DayMonthYear].
///
/// Past "2026-", "11-18 12:00" reads "18 Nov 12:00"; past "2026-11-", "08 12:00" reads "8 12:00"; past no prefix,
/// "2026-11-18 12:00" reads "18 Nov 2026 12:00"; past a prefix holding the date, the label is unchanged.
pub fn dmy_label(prefix: &str, label: &str) -> String {
    let (date, rest) = match label.split_once(' ') {
        Some((d, r)) => (d, Some(r)),
        None => (label, None),
    };
    let tail = rest.map_or(String::new(), |r| format!(" {r}"));
    match holds(prefix) {
        Holds::Date => label.to_owned(),
        Holds::Nothing => format!("{}{tail}", dmy_date(date)),
        Holds::YearMonth => format!("{}{tail}", day(date)),
        Holds::Year => {
            let text = match date.split_once('-') {
                Some((m, dd)) => month(m).map(|m| format!("{} {m}", day(dd))),
                None => month(date).map(str::to_owned),
            };
            text.map_or_else(|| label.to_owned(), |t| format!("{t}{tail}"))
        }
    }
}

/// Characters every label keeps past the shared prefix.
pub const SUFFIX_MIN_CHARS: usize = 5;

/// The prefix `labels` share up to a separator (`:`, `.`, `-`, a space, a thin space), shown once in the ruler's
/// head, and its length in characters; every label keeps at least [SUFFIX_MIN_CHARS] characters.
pub fn split_prefix(labels: &[String]) -> (String, usize) {
    let (Some(a), Some(b)) = (labels.first(), labels.last()) else {
        return (String::new(), 0);
    };
    let chars: Vec<char> = a.chars().collect();
    let common = labels
        .iter()
        .map(|l| a.chars().zip(l.chars()).take_while(|(x, y)| x == y).count())
        .min()
        .unwrap_or(0);
    let common = common.min(b.chars().count());
    let sep = |c: &char| matches!(*c, ':' | '.' | '-' | ' ' | THIN_SPACE);
    let mut cut = chars.iter().take(common).rposition(sep).map_or(0, |p| p + 1);
    let shortest = labels.iter().map(|l| l.chars().count()).min().unwrap_or(0);
    while cut > 0 && shortest - cut < SUFFIX_MIN_CHARS {
        cut = chars.iter().take(cut - 1).rposition(sep).map_or(0, |p| p + 1);
    }
    (chars.iter().take(cut).collect(), cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: i128 = 1_000_000_000;

    fn ns() -> Grid {
        Grid::of_rate(NS, 1).expect("grid")
    }

    fn at(ns: i128) -> Instant {
        Instant { sec: ns.div_euclid(NS), sub: ns.rem_euclid(NS) }
    }

    #[test]
    fn wall_times() {
        let g = ns();
        let t = 20_775 * 86_400 * NS + (12 * 3600 + 3 * 60 + 14) * NS + 452_820_000;
        let w = |t, s, c| fmt_wall(at(t), &g, s, c);
        assert_eq!(w(t, WallShape::Fraction(3), true), "~2026-11-18 12:03:14.453");
        assert_eq!(w(t, WallShape::Fraction(0), true), "~2026-11-18 12:03:14");
        assert_eq!(w(t, WallShape::Fraction(6), true), "2026-11-18 12:03:14.452\u{2009}820");
        assert_eq!(w(t, WallShape::Fraction(9), true), "2026-11-18 12:03:14.452\u{2009}820\u{2009}000");
        assert_eq!(w(t, WallShape::Seconds, true), "2026-11-18 12:03:14");
        assert_eq!(w(t, WallShape::Minutes, true), "2026-11-18 12:03");
        assert_eq!(w(t, WallShape::Day, true), "2026-11-18");
        assert_eq!(w(t, WallShape::Month, true), "2026-11");
        assert_eq!(w(t, WallShape::Year, true), "2026");
        assert_eq!(w(3 * 86_400 * NS + 43_380 * NS, WallShape::Minutes, false), "84:03");
        assert_eq!(w(-NS, WallShape::Seconds, false), "\u{2212}00:00:01");
        let bc = crate::exact::days_from_civil(-44, 3, 15) * 86_400 * NS;
        assert_eq!(w(bc, WallShape::Day, true), "\u{2212}0044-03-15");
        // a tick of a 32 768 Hz clock is no whole microsecond: rounded, and marked
        let x = Grid::of_rate(32_768, 1).expect("grid");
        assert_eq!(
            fmt_wall(x.tick(eventfull_time::Tick(1)), &x, WallShape::Fraction(6), false),
            "~00:00:00.000\u{2009}031"
        );
    }

    /// Unit edges: the value is rounded to the digits shown before the unit is picked, the sign in every branch.
    #[test]
    fn durations_round_at_unit_edges() {
        let cases: [(i128, &str); 16] = [
            (0, "0 s"),
            (10_999_999, "~11 ms"),
            (999_999_999, "~1 s"),
            (119_999_000_000, "~2 min"),
            (1_999, "~2 µs"),
            (1_500, "1.5 µs"),
            (23_500_000, "23.5 ms"),
            (999, "999 ns"),
            (99_999, "~100 µs"),
            (-200 * NS, "\u{2212}3:20 min"),
            (21_600 * NS, "6 h"),
            (-7_200 * NS, "\u{2212}2 h"),
            (47 * 3600 * NS + 59 * 60 * NS, "~2 d"),
            (48 * 3600 * NS, "2 d"),
            (-90 * 3600 * NS, "~\u{2212}3.8 d"),
            (34_700_000_000, "34.7 s"),
        ];
        for (units, text) in cases {
            assert_eq!(fmt_dur(units, NS), text, "{units} ns");
        }
        assert_eq!(fmt_off(10_999_999, NS), "~+11 ms");
        assert_eq!(fmt_off(-1_500, NS), "\u{2212}1.5 µs");
        assert_eq!(fmt_off(0, NS), "0");
        // femtoseconds on an attosecond grid
        assert_eq!(fmt_dur(1_500, 1_000_000_000_000_000_000), "1.5 fs");
    }

    #[test]
    fn rates() {
        assert_eq!(fmt_hz(1, 10 * NS), "10 GHz");
        assert_eq!(fmt_hz(23_500_000, NS), "~42.55 Hz");
        assert_eq!(fmt_hz(1, 4_000), "4 kHz");
        assert_eq!(fmt_hz(1, 1_000_000 * NS), "1000 THz");
        assert_eq!(fmt_hz(3_990, NS), "~250.6 kHz");
        assert_eq!(fmt_hz(8, 1_000), "125 Hz");
        assert_eq!(fmt_hz(64, 1_000), "~15.63 Hz");
        assert_eq!(delta(23_500_000, NS), ("Δ 23.500 ms".into(), Some("~42.55 Hz".into())));
        assert_eq!(delta(2 * NS, NS).1, None);
        assert_eq!(delta(NS, NS).1, Some("1 Hz".into()));
        assert_eq!(fmt_seconds(at(1_234_560_000_000), &ns(), 3), "1234.560 s");
    }

    /// O3: a selection's extent in full where it terminates, "~" with three fraction digits where it does not.
    #[test]
    fn exact_durations() {
        let cases: [(i128, i128, &str); 11] = [
            (3_990, NS, "3.990 µs"),
            (3_990_123, NS, "3.990\u{2009}123 ms"),
            (999, NS, "999 ns"),
            (NS, NS, "1 s"),
            (1, 32_768, "30.517\u{2009}578\u{2009}125 µs"),
            (1, 3, "~333.333 ms"),
            (-1_500, NS, "\u{2212}1.500 µs"),
            (200 * NS + 1, NS, "3:20.000\u{2009}000\u{2009}001 min"),
            (7_200 * NS, NS, "2:00:00 h"),
            (49 * 3_600 * NS, NS, "2 d 01:00:00"),
            (0, NS, "0 s"),
        ];
        for (units, per_s, text) in cases {
            assert_eq!(fmt_dur_exact(units, per_s), text, "{units} / {per_s}");
        }
    }

    #[test]
    fn long_years_and_hours_group_digits() {
        let slow = Grid::of_rate(1, 3_600).expect("grid");
        let far = Instant {
            sec: crate::exact::days_from_civil(292_277_026, 1, 1) * DAY_S,
            sub: 0,
        };
        assert_eq!(fmt_wall(far, &slow, WallShape::Year, true), "292\u{202F}277\u{202F}026");
        assert_eq!(
            fmt_wall(Instant { sec: 2_562_047 * 3_600, sub: 0 }, &ns(), WallShape::Minutes, false),
            "2\u{2009}562\u{2009}047:00"
        );
        assert_eq!(fmt_wall(Instant { sec: 9_999 * 3_600, sub: 0 }, &ns(), WallShape::Minutes, false), "9999:00");
        assert_eq!(exact_digits(1_000, 32_768 * 1_000), Some(15));
        assert_eq!(exact_digits(1, 3_000), None);
        assert_eq!(exact_digits(0, NS), Some(0));
        let x = Grid::of_rate(32_768, 1).expect("grid");
        assert_eq!(
            fmt_wall_exact(x.tick(eventfull_time::Tick(1)), &x, false),
            "00:00:00.000\u{2009}030\u{2009}517\u{2009}578\u{2009}125"
        );
        let third = Grid::of_rate(3, 1).expect("grid");
        assert_eq!(fmt_wall_exact(third.tick(eventfull_time::Tick(1)), &third, false), "~00:00:00.333");
    }

    /// O1: day, month and year in the prefix, as much of the date as it holds.
    #[test]
    fn prefixes_read_day_month_year() {
        assert_eq!(dmy_prefix("2026-"), "2026");
        assert_eq!(dmy_prefix("2026-11-"), "Nov 2026");
        assert_eq!(dmy_prefix("2026-11-18 12:03:"), "18 Nov 2026 12:03:");
        assert_eq!(dmy_prefix("~2026-11-18 12:03:14.452\u{2009}"), "~18 Nov 2026 12:03:14.452\u{2009}");
        assert_eq!(dmy_prefix(""), "");
    }

    /// O1: day, month and year in a label, its part of the date by what the prefix holds.
    #[test]
    fn labels_read_day_month_year() {
        assert_eq!(dmy_label("", "2026-11-18 12:00"), "18 Nov 2026 12:00");
        assert_eq!(dmy_label("", "2026-11-08"), "8 Nov 2026");
        assert_eq!(dmy_label("", "2026-11"), "Nov 2026");
        assert_eq!(dmy_label("", "2026"), "2026");
        assert_eq!(dmy_label("", "\u{2212}0044-03-15"), "15 Mar \u{2212}0044");
        assert_eq!(dmy_label("", "~2026-11-18 12:03:14.333"), "~18 Nov 2026 12:03:14.333");
        assert_eq!(dmy_label("2026-", "11-18"), "18 Nov");
        assert_eq!(dmy_label("2026-", "11-18 12:00"), "18 Nov 12:00");
        assert_eq!(dmy_label("2026-", "11"), "Nov");
        assert_eq!(dmy_label("2026-11-", "08 12:00"), "8 12:00");
        assert_eq!(dmy_label("2026-11-18 12:03:", "14.360"), "14.360");
    }

    #[test]
    fn prefix_splits_at_a_separator_and_keeps_five_characters() {
        let l = [
            "12:03:14.452 820".replace(' ', "\u{2009}"),
            "12:03:14.453 020".replace(' ', "\u{2009}"),
        ];
        assert_eq!(split_prefix(&l), ("12:03:14.".into(), 9));
        let l = ["12:03:14".to_owned(), "12:03:19".to_owned()];
        assert_eq!(split_prefix(&l), ("12:".into(), 3));
        let l = ["12:03".to_owned(), "12:04".to_owned()];
        assert_eq!(split_prefix(&l), (String::new(), 0));
        assert_eq!(split_prefix(&[]), (String::new(), 0));
        let l = ["2026-11-18 12:03".to_owned(), "2026-11-18 12:09".to_owned()];
        assert_eq!(split_prefix(&l), ("2026-11-18 ".into(), 11));
        let l = ["2026-11-18".to_owned(), "2026-11-19".to_owned()];
        assert_eq!(split_prefix(&l), ("2026-".into(), 5));
    }
}
