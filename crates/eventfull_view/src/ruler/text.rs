//! The ruler's texts: wall times, offsets, durations and rates, fraction digits grouped by three (TL-47).
//!
//! Every value is exact: a time is an [Instant] on a [Grid], a duration `units / per_s` seconds. A text that had to
//! round its value starts with [APPROX] ("~11 ms", "~42.6 Hz"); one without it is the value itself.

use super::exact::{Grid, Instant, civil_from_days, div_round, pow10};
use super::ladder::{DAY_S, Rung};

/// Groups fraction digits by three.
pub const THIN_SPACE: char = '\u{2009}';
/// The minus sign of offsets.
pub const MINUS: char = '\u{2212}';
/// Marks a text whose value was rounded.
pub const APPROX: char = '~';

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
    pub fn of(rung: Rung, calendar: bool) -> WallShape {
        match rung {
            Rung::Years(_) => WallShape::Year,
            Rung::Months(_) => WallShape::Month,
            Rung::Days(_) => WallShape::Day,
            Rung::Secs(n) if calendar && n % DAY_S == 0 => WallShape::Day,
            Rung::Secs(n) if n % 60 == 0 => WallShape::Minutes,
            Rung::Secs(_) => WallShape::Seconds,
            Rung::Sub { .. } => WallShape::Fraction(rung.digits()),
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

/// `t` as whole seconds and a fraction of `digits` digits, rounded half up; whether that was exact. `digits` is at
/// most the grid's.
fn split_digits(t: Instant, g: &Grid, digits: u32) -> (i128, i128, bool) {
    let digits = digits.min(g.digits());
    let (frac, exact) = div_round(t.sub, g.per_s() / pow10(digits));
    let ten = pow10(digits);
    (t.sec + frac.div_euclid(ten), frac.rem_euclid(ten), exact)
}

/// A year: four digits at least, a minus before year 0.
fn push_year(out: &mut String, y: i128) {
    if y < 0 {
        out.push(MINUS);
    }
    out.push_str(&format!("{:04}", y.unsigned_abs()));
}

/// The wall time `t` in `shape`. `calendar`: the clock counts from the Unix epoch, so the text is a UTC date and
/// time of day (days of 86 400 s, no leap seconds); otherwise hours count on from the origin, with a minus before
/// it. [WallShape::Fraction] rounds to its digits and then starts with [APPROX]; the other shapes name the year,
/// month, day, minute or second the instant lies in.
pub fn fmt_wall(t: Instant, g: &Grid, shape: WallShape, calendar: bool) -> String {
    let digits = match shape {
        WallShape::Fraction(d) => d.min(g.digits()),
        _ => 0,
    };
    let mut out = String::new();
    let (neg, t) = if !calendar && t.sec < 0 {
        (true, g.sub(Instant { sec: 0, sub: 0 }, t))
    } else {
        (false, t)
    };
    let (secs, frac, exact) = match shape {
        WallShape::Fraction(_) => split_digits(t, g, digits),
        _ => (t.sec, 0, true),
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
                out.push_str(&format!("-{m:02}"));
                return out;
            }
            _ => out.push_str(&format!("-{m:02}-{d:02}")),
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
    out.push_str(&format!("{h:02}:{mi:02}"));
    if matches!(shape, WallShape::Seconds | WallShape::Fraction(_)) {
        out.push_str(&format!(":{s:02}"));
    }
    if digits > 0 {
        out.push('.');
        push_fraction(&mut out, frac, digits);
    }
    out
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
    let (secs, frac, exact) = split_digits(t, g, digits);
    if !exact {
        out.insert(0, APPROX);
    }
    out.push_str(&secs.to_string());
    if digits > 0 {
        out.push('.');
        push_fraction(&mut out, frac, digits.min(g.digits()));
    }
    out.push_str(" s");
    out
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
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

/// The rate of one event per `units / per_s` seconds, one decimal: "42.6 Hz", "1.2 kHz", "10.0 GHz".
pub fn fmt_hz(units: i128, per_s: i128) -> String {
    let mut last = (0, false, "Hz");
    for (j, name) in HZ_UNITS.iter().enumerate() {
        let Some(b) = units.checked_mul(pow10(3 * j as u32)) else { break };
        let Some((r, exact)) = scaled_round(per_s, b, 10) else { continue };
        last = (r, exact, name);
        if r < 10_000 {
            break;
        }
    }
    let (r, exact, name) = last;
    let approx = if exact { "" } else { "~" };
    format!("{approx}{}.{} {name}", r / 10, r % 10)
}

/// A selection's extent, "Δ 23.5 ms", and its rate, "~42.6 Hz", for spans of a second and shorter.
pub fn delta(units: i128, per_s: i128) -> (String, Option<String>) {
    let rate = (units > 0 && units <= per_s).then(|| fmt_hz(units, per_s));
    (format!("Δ {}", fmt_dur(units, per_s)), rate)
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
        let bc = crate::ruler::exact::days_from_civil(-44, 3, 15) * 86_400 * NS;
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
        assert_eq!(fmt_hz(1, 10 * NS), "10.0 GHz");
        assert_eq!(fmt_hz(23_500_000, NS), "~42.6 Hz");
        assert_eq!(fmt_hz(1, 4_000), "4.0 kHz");
        assert_eq!(fmt_hz(1, 1_000_000 * NS), "1000.0 THz");
        assert_eq!(delta(23_500_000, NS), ("Δ 23.5 ms".into(), Some("~42.6 Hz".into())));
        assert_eq!(delta(2 * NS, NS).1, None);
        assert_eq!(delta(NS, NS).1, Some("1.0 Hz".into()));
        assert_eq!(fmt_seconds(at(1_234_560_000_000), &ns(), 3), "1234.560 s");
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
