//! The ruler's texts: wall times, offsets, durations and rates, fraction digits grouped by three (TL-47).

const NS_PER_S: i128 = 1_000_000_000;
const NS_PER_DAY: i128 = 86_400 * NS_PER_S;
/// Groups fraction digits by three.
pub const THIN_SPACE: char = '\u{2009}';
/// The minus sign of offsets.
pub const MINUS: char = '\u{2212}';

/// Fraction digits a label at `step_ns` needs, a multiple of three: 3 for 1 ms to 500 ms, 6 below, 9 below 1 µs.
fn fraction_digits(step_ns: i64) -> usize {
    let decade = step_ns.max(1).ilog10() as usize;
    (9 - decade.min(9)).div_ceil(3) * 3
}

/// Pushes `frac` (nanoseconds below a second) with `digits` digits, grouped by three.
fn push_fraction(out: &mut String, frac: i128, digits: usize) {
    let f = format!("{frac:09}");
    for (i, c) in f.chars().take(digits).enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(THIN_SPACE);
        }
        out.push(c);
    }
}

/// The wall time `ns` nanoseconds from the clock's origin with the digits `step_ns` needs: `hh:mm` from 1 min up,
/// `hh:mm:ss` from 1 s, else `hh:mm:ss.fff fff`. `day`: the origin is the Unix epoch, so it shows the time of day
/// (UTC); otherwise hours count on from the origin, with a minus before it.
pub fn fmt_wall(ns: i128, step_ns: i64, day: bool) -> String {
    let (neg, t) = if day {
        (false, ns.rem_euclid(NS_PER_DAY))
    } else {
        (ns < 0, ns.abs())
    };
    let secs = t / NS_PER_S;
    let frac = t % NS_PER_S;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut out = String::new();
    if neg {
        out.push(MINUS);
    }
    if step_ns >= 60_000_000_000 {
        out.push_str(&format!("{h:02}:{m:02}"));
        return out;
    }
    out.push_str(&format!("{h:02}:{m:02}:{s:02}"));
    if step_ns < 1_000_000_000 {
        out.push('.');
        push_fraction(&mut out, frac, fraction_digits(step_ns));
    }
    out
}

/// Seconds `ns` nanoseconds from the clock's origin with the digits `step_ns` needs: "1234.560 s".
pub fn fmt_seconds(ns: i128, step_ns: i64) -> String {
    let mut out = String::new();
    if ns < 0 {
        out.push(MINUS);
    }
    let t = ns.abs();
    out.push_str(&(t / NS_PER_S).to_string());
    if step_ns < 1_000_000_000 {
        out.push('.');
        push_fraction(&mut out, t % NS_PER_S, fraction_digits(step_ns));
    }
    out.push_str(" s");
    out
}

/// A duration: "23.5 ms", "1.2 s", "3:20 min", "6 h".
pub fn fmt_dur(s: f64) -> String {
    let a = s.abs();
    let (v, unit) = if a == 0.0 {
        (0.0, "s")
    } else if a < 1e-6 {
        (s * 1e9, "ns")
    } else if a < 1e-3 {
        (s * 1e6, "µs")
    } else if a < 1.0 {
        (s * 1e3, "ms")
    } else if a < 120.0 {
        (s, "s")
    } else if a < 7200.0 {
        let total = a.round() as u64;
        let (m, sec) = (total / 60, total % 60);
        return if sec == 0 {
            format!("{m} min")
        } else {
            format!("{m}:{sec:02} min")
        };
    } else {
        let h = a / 3600.0;
        return if (h - h.round()).abs() < 1e-6 {
            format!("{} h", h.round())
        } else {
            format!("{h:.1} h")
        };
    };
    let txt = if (v - v.round()).abs() < 1e-6 {
        format!("{}", v.round())
    } else if (v * 10.0 - (v * 10.0).round()).abs() < 1e-6 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    };
    format!("{txt} {unit}")
}

/// A signed offset: "+20 ms", "−1.5 µs", "0".
pub fn fmt_off(d_ns: i128) -> String {
    if d_ns == 0 {
        return "0".into();
    }
    let sign = if d_ns < 0 { MINUS } else { '+' };
    format!("{sign}{}", fmt_dur(d_ns.unsigned_abs() as f64 * 1e-9))
}

/// A rate: "42.6 Hz", "1.2 kHz".
pub fn fmt_hz(f: f64) -> String {
    if f >= 1e6 {
        format!("{:.1} MHz", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1} kHz", f / 1e3)
    } else {
        format!("{f:.1} Hz")
    }
}

/// A selection's extent, "Δ 23.5 ms", and its rate "42.6 Hz" from 1 Hz up (spans of 1 s and shorter).
pub fn delta(d_s: f64) -> (String, Option<String>) {
    let rate = (d_s > 0.0 && d_s <= 1.0).then(|| fmt_hz(1.0 / d_s));
    (format!("Δ {}", fmt_dur(d_s)), rate)
}

/// Characters every label keeps past the shared prefix.
pub const SUFFIX_MIN_CHARS: usize = 5;

/// The prefix `labels` share up to a separator (`:`, `.`, a thin space), shown once in the ruler's head, and its
/// length in characters; every label keeps at least [SUFFIX_MIN_CHARS] characters.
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
    let sep = |c: &char| matches!(*c, ':' | '.' | THIN_SPACE);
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

    #[test]
    fn wall_times() {
        let t = (12 * 3600 + 3 * 60 + 14) * NS_PER_S + 452_820_000;
        assert_eq!(fmt_wall(t, 10_000_000, true), "12:03:14.452");
        assert_eq!(fmt_wall(t, 1_000, true), "12:03:14.452\u{2009}820");
        assert_eq!(fmt_wall(t, 100, true), "12:03:14.452\u{2009}820\u{2009}000");
        assert_eq!(fmt_wall(t, 1_000_000_000, true), "12:03:14");
        assert_eq!(fmt_wall(t, 60_000_000_000, true), "12:03");
        assert_eq!(fmt_wall(t + 3 * NS_PER_DAY, 60_000_000_000, true), "12:03");
        assert_eq!(fmt_wall(t + 3 * NS_PER_DAY, 60_000_000_000, false), "84:03");
        assert_eq!(fmt_wall(-NS_PER_S, 1_000_000_000, false), "\u{2212}00:00:01");
    }

    #[test]
    fn offsets_and_durations() {
        assert_eq!(fmt_off(0), "0");
        assert_eq!(fmt_off(20_000_000), "+20 ms");
        assert_eq!(fmt_off(-1_500), "\u{2212}1.5 µs");
        assert_eq!(fmt_dur(200.0), "3:20 min");
        assert_eq!(fmt_dur(21_600.0), "6 h");
        assert_eq!(delta(0.0235), ("Δ 23.5 ms".into(), Some("42.6 Hz".into())));
        assert_eq!(delta(2.0).1, None);
        assert_eq!(fmt_seconds(1_234_560_000_000, 1_000_000), "1234.560 s");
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
    }
}
