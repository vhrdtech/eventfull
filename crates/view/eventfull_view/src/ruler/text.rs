//! The ruler's wall times, fraction digits grouped by three (TL-47); its lengths of time are `time_text`'s.
//!
//! Every value is exact: a time is an [Instant] on a [Grid]. A text that had to round its value starts with [APPROX];
//! one without it is the value itself.

use super::ladder::{DAY_S, Rung};
use crate::exact::{Grid, Instant, civil_from_days, div_round, gcd, group3, point_digits, pow10};
use eventfull_time::{Moment, push_fmt};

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
        push_fmt!(out, "{a:04}");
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
                push_fmt!(out, "-{m:02}");
                return out;
            }
            _ => push_fmt!(out, "-{m:02}-{d:02}"),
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
        push_fmt!(out, "{h:02}");
    }
    push_fmt!(out, ":{mi:02}");
    if matches!(shape, WallShape::Seconds | WallShape::Fraction(_)) {
        push_fmt!(out, ":{s:02}");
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
    let least = g.tick_digits();
    let d = exact_digits(t.sub, g.per_s()).map_or(least, |d| d.max(least));
    fmt_wall(t, g, WallShape::Fraction(d), calendar)
}

/// The wall time of `m`, a tick or a point between two, `zero` past the clock's, where a point of the screen covers
/// `point` seconds.
///
/// A tick reads as [fmt_wall_exact]. Between two ticks it has the digits the zoom tells apart, at least the ticks', and
/// no more than write it exactly; [APPROX] before one that had to be rounded.
pub(crate) fn fmt_wall_moment(m: Moment, g: &Grid, calendar: bool, (zero, point): (Instant, Option<f64>)) -> String {
    let placed = match m.tick() {
        Some(t) => return fmt_wall_exact(g.add(g.tick(t), zero), g, calendar),
        None => g.moment(m),
    };
    let Some(p) = placed else {
        return fmt_wall_exact(g.add(g.tick(m.floor()), zero), g, calendar);
    };
    let digits = p.digits(point_digits(point), g.tick_digits());
    let zero = p.grid.from_units(g.units(zero).unwrap_or(0) * (p.grid.per_s() / g.per_s()));
    let text = fmt_wall(p.grid.add(p.at, zero), &p.grid, WallShape::Fraction(digits), calendar);
    let lost = p.cut || p.rest != 0;
    if lost && !text.starts_with(APPROX) {
        format!("{APPROX}{text}")
    } else {
        text
    }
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
pub(crate) fn scaled_round(a: i128, b: i128, m: i128) -> Option<(i128, bool)> {
    let g = gcd(m, b);
    let (m, b) = (m / g, b / g);
    let (q, r) = (a / b, a % b);
    let (lo, exact) = div_round(r.checked_mul(m)?, b);
    Some((q.checked_mul(m)?.checked_add(lo)?, exact))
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

    #[test]
    fn a_time_in_seconds_keeps_its_decimals() {
        assert_eq!(fmt_seconds(at(1_234_560_000_000), &ns(), 3), "1234.560 s");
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
