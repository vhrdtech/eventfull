//! A series row's value at the cursor (E4): the sample at the cursor's tick exactly, or the two samples it lies
//! between, marked as such. Values are written exactly; one that cannot be gets "~" and four significant digits.

use eventfull_store::{ChainReader, PieceSources, StoreError};
use exact_units::Magnitude;
use ww_tape::{Element, SeriesStretch};

use super::{SeriesTrack, read};

/// Significant digits of a value that is not written exactly.
const APPROX_DIGITS: usize = 4;

/// Where the cursor falls among a track's samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorSample {
    /// On sample `0`'s tick.
    Exact(u64),
    /// Between two consecutive samples of one stretch.
    Between(u64, u64),
    /// In a restart's gap, or before the first sample or after the last: no value.
    NoData,
}

/// A series row's value at the cursor.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorValue {
    /// The cursor along the axis.
    pub along: f64,
    /// Where it falls among the samples.
    pub at: CursorSample,
    /// Per channel, its value with the unit: "1.234 A"; between samples both, "1.234 A \u{2026} 1.240 A"; "no data"
    /// for every channel where there is none.
    pub texts: Vec<String>,
}

/// The sample of stretch `s` at or before tick `t`, and whether it lies on `t`; None before its first sample or
/// past its last.
fn sample_at(s: &SeriesStretch, period: exact_units::Ratio64, t: i64) -> Option<(u64, bool)> {
    let first = read::tick(s, period, s.first_item)?;
    let last = read::tick(s, period, read::last(s))?;
    if t < first || t > last {
        return None;
    }
    // a sample's tick is its grid's, rounded: the one found is checked against its neighbours' own ticks
    let mut i = read::index_at(s, period, t);
    while i > s.first_item && read::tick(s, period, i)? > t {
        i -= 1;
    }
    while i < read::last(s) && read::tick(s, period, i + 1)? <= t {
        i += 1;
    }
    Some((i, read::tick(s, period, i)? == t))
}

/// Where tick `t` falls among `track`'s samples.
pub(super) fn locate(track: &SeriesTrack, t: i64) -> (CursorSample, Option<&SeriesStretch>) {
    let period = track.timeline.period();
    for s in track.timeline.stretches() {
        match sample_at(s, period, t) {
            Some((i, true)) => return (CursorSample::Exact(i), Some(s)),
            Some((i, false)) if i + 1 < s.end_item => return (CursorSample::Between(i, i + 1), Some(s)),
            Some((i, false)) => return (CursorSample::Exact(i), Some(s)),
            None => {}
        }
    }
    (CursorSample::NoData, None)
}

/// The texts of `track`'s value at `at` in stretch `s`, per channel, with `unit`: two samples read at most.
pub(super) fn texts<P: PieceSources>(
    chain: &ChainReader<P>,
    track: &SeriesTrack,
    (at, s): (CursorSample, Option<&SeriesStretch>),
    unit: &str,
) -> Result<Vec<String>, StoreError> {
    let channels = track.channels.max(1);
    let (range, between) = match at {
        CursorSample::Exact(i) => (i..i + 1, false),
        CursorSample::Between(a, b) => (a..b + 1, true),
        CursorSample::NoData => return Ok(vec!["no data".to_owned(); channels]),
    };
    let Some(s) = s else {
        return Ok(vec!["no data".to_owned(); channels]);
    };
    let values: Vec<f64> = read::samples(chain, track.track, track.element, range)?.into_iter().flat_map(|(_, v)| v).collect();
    let text = |v: &f64| value_text(track.element, *v, s.grid.scale, unit);
    Ok((0..channels)
        .map(|c| {
            let at = |k: usize| values.get(k * channels + c);
            match (at(0), at(1), between) {
                (Some(a), _, false) => text(a),
                (Some(a), Some(b), true) => format!("{} \u{2026} {}", text(a), text(b)),
                _ => "no data".to_owned(),
            }
        })
        .collect())
}

/// Sample value `v` as read (a count for an integer element) times `scale`, with `unit`: exact where its decimal ends,
/// else "~" and `APPROX_DIGITS` significant digits; NaN and infinities by name.
///
/// A float sample at scale 1 is written in the shortest form that reads back as the same float.
pub fn value_text(element: Element, v: f64, scale: Magnitude, unit: &str) -> String {
    let t = number_text(element, v, scale);
    if unit.is_empty() { t } else { format!("{t} {unit}") }
}

fn number_text(element: Element, v: f64, scale: Magnitude) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v.is_infinite() {
        return if v > 0.0 { "+inf".to_owned() } else { "\u{2212}inf".to_owned() };
    }
    let float = matches!(element, Element::F32 | Element::F64);
    let one = scale.to_ratio() == Some((1, 1));
    if float && one {
        let t = if element == Element::F32 {
            #[expect(clippy::cast_possible_truncation, reason = "an f32 sample, read as f64: back to itself")]
            let f = v as f32;
            f.to_string()
        } else {
            v.to_string()
        };
        return minus(&t);
    }
    // an integer count below 2^53 is exact in f64; its value is count * num / den
    let exact = (!float && v.abs() < 9_007_199_254_740_992.0).then_some(()).and(scale.to_ratio());
    #[expect(clippy::cast_possible_truncation, reason = "an integer count below 2^53, exact")]
    let decimal = exact.and_then(|(n, d)| decimal(v as i128, (n, d)));
    match decimal {
        Some(t) => minus(&t),
        None => format!("~{}", minus(&significant(v * scale.to_f64(), APPROX_DIGITS))),
    }
}

/// `count * n / d` as a decimal written exactly, when its digits end: the reduced denominator holds only 2s and 5s.
fn decimal(count: i128, (n, d): (u128, u128)) -> Option<String> {
    let n = i128::try_from(n).ok()?;
    let d = i128::try_from(d).ok()?;
    let p = count.checked_mul(n)?;
    let g = gcd(p.unsigned_abs(), d.unsigned_abs());
    let (p, mut q) = (p / i128::try_from(g).ok()?, d / i128::try_from(g).ok()?);
    let (mut twos, mut fives) = (0u32, 0u32);
    while q % 2 == 0 {
        q /= 2;
        twos += 1;
    }
    while q % 5 == 0 {
        q /= 5;
        fives += 1;
    }
    if q != 1 {
        return None;
    }
    let digits = twos.max(fives);
    let scaled = p.checked_mul(10i128.checked_pow(digits)?)? / (d / i128::try_from(g).ok()?);
    let neg = scaled < 0;
    let s = scaled.unsigned_abs().to_string();
    let digits = digits as usize;
    let body = if digits == 0 {
        s
    } else {
        let s = format!("{s:0>width$}", width = digits + 1);
        let (int, frac) = s.split_at(s.len() - digits);
        format!("{int}.{frac}")
    };
    Some(if neg { format!("-{body}") } else { body })
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// `x` to `digits` significant digits, trailing zeros dropped.
fn significant(x: f64, digits: usize) -> String {
    let t = format!("{:.*e}", digits.saturating_sub(1), x);
    let back: f64 = t.parse().unwrap_or(x);
    let s = back.to_string();
    if s.contains('e') { t } else { s }
}

/// `t` with a true minus sign.
fn minus(t: &str) -> String {
    t.replacen('-', "\u{2212}", 1)
}

#[cfg(test)]
mod tests {
    use exact_units::Magnitude;
    use ww_tape::Element;

    use super::value_text;

    #[test]
    fn values_are_written_exactly_or_marked() {
        let milli = Magnitude::ratio(1, 1000);
        assert_eq!(value_text(Element::I16, 1234.0, milli, "A"), "1.234 A");
        assert_eq!(value_text(Element::I16, -50.0, milli, "A"), "\u{2212}0.05 A");
        assert_eq!(value_text(Element::I16, 0.0, milli, ""), "0");
        assert_eq!(value_text(Element::I16, 7.0, Magnitude::ratio(1, 1), "V"), "7 V");
        assert_eq!(value_text(Element::I16, 1.0, Magnitude::ratio(1, 3), "V"), "~0.3333 V");
        assert_eq!(value_text(Element::I16, 3.0, Magnitude::ratio(1, 3), "V"), "1 V");
        assert_eq!(value_text(Element::I32, 1.0, Magnitude::ratio(1, 1024), ""), "0.0009765625");
        assert_eq!(value_text(Element::F32, f64::from(0.1f32), Magnitude::ratio(1, 1), "V"), "0.1 V");
        assert_eq!(value_text(Element::F32, f64::from(-2.5f32), Magnitude::ratio(1, 1), ""), "\u{2212}2.5");
        assert_eq!(value_text(Element::F32, f64::NAN, Magnitude::ratio(1, 1), "V"), "NaN V");
        assert_eq!(value_text(Element::F32, f64::INFINITY, Magnitude::ratio(1, 1), ""), "+inf");
        assert_eq!(value_text(Element::F32, f64::from(0.5f32), milli, "V"), "~0.0005 V");
    }
}
