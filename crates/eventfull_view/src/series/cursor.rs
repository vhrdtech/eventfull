//! A series lane's value at the cursor (E4): the sample at the cursor's tick exactly, or the two samples it lies
//! between, marked as such. A lane writes values in its prefix and its readout's digits ([LaneDigits], TL-45), so the
//! readout keeps its width; an integer on a lane without a unit is written exactly, or with "~" and those digits.

use std::fmt::{self, Write as _};

use eventfull_store::{LayerStretch, PieceSources, StoreError};
use eventfull_time::Tick;
use exact_units::Magnitude;
use ww_tape::{Element, SeriesStretch};

use super::scale::{Digits, DigitsFrom, LaneDigits, ValueAxis};
use super::{SeriesChains, SeriesTrack, read};
use crate::digits::{MinusSign, StackText};
use crate::{TextList, Texts};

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

/// A series lane's value at the cursor, or at the pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorValue {
    /// The tick it is at.
    pub tick: Tick,
    /// The tick along the axis.
    pub along: f64,
    /// Where it falls among the samples.
    pub at: CursorSample,
    /// Per channel, its value with the unit: "1.234 A"; between samples both, "1.234 A \u{2026} 1.240 A"; "no data"
    /// for every channel where there is none; each after the channel's name where the lane has one ("low 1.234 A").
    /// In the lane's texts ([super::SeriesLane::list]).
    pub texts: TextList,
}

/// The sample of stretch `s` at or before tick `t`, and whether it lies on `t`; None before its first sample or
/// past its last.
fn sample_at(s: &SeriesStretch, period: exact_units::Ratio64, t: i64) -> Option<(u64, bool)> {
    let first = read::tick(s, period, s.first_item.get())?;
    let last = read::tick(s, period, read::last(s))?;
    if t < first || t > last {
        return None;
    }
    // a sample's tick is its grid's, rounded: the one found is checked against its neighbours' own ticks
    let mut i = read::index_at(s, period, t);
    while i > s.first_item.get() && read::tick(s, period, i)? > t {
        i -= 1;
    }
    while i < read::last(s) && read::tick(s, period, i + 1)? <= t {
        i += 1;
    }
    Some((i, read::tick(s, period, i)? == t))
}

/// Where tick `t` falls among `track`'s samples.
pub(super) fn locate(track: &SeriesTrack, t: i64) -> (CursorSample, Option<&LayerStretch>) {
    for ls in track.stretches() {
        let s = &ls.stretch;
        match sample_at(s, ls.period, t) {
            Some((i, false)) if i + 1 < s.end_item.get() => return (CursorSample::Between(i, i + 1), Some(ls)),
            Some((i, _)) => return (CursorSample::Exact(i), Some(ls)),
            None => {}
        }
    }
    (CursorSample::NoData, None)
}

/// The texts of `track`'s value at `at` in stretch `s`, read from its source's chain in `chains`, per channel, with `unit`,
/// after the channel's name in `names` where it has one, into `texts`: two samples read at most, into `values` through
/// `raw`. Values take the readout of the lane's `digits`, counted as `from` says; an integer on a lane without a unit
/// is written exactly.
pub(super) fn texts<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (at, s): (CursorSample, Option<&LayerStretch>),
    (unit, names, axis, (digits, from)): (&str, &[String], ValueAxis, (Digits, DigitsFrom)),
    (texts, values, raw): (&mut Texts, &mut Vec<f64>, &mut read::RawBufs),
) -> Result<TextList, StoreError> {
    let channels = track.channels.max(1);
    let start = texts.list_start();
    let name = |c: usize| fmt::from_fn(move |f| names.get(c).map_or(Ok(()), |n| write!(f, "{n} ")));
    let no_data = |texts: &mut Texts| {
        for c in 0..channels {
            texts.list_fmt(format_args!("{}no data", name(c)));
        }
        texts.list_since(start)
    };
    let (range, between) = match at {
        CursorSample::Exact(i) => (i..i + 1, false),
        CursorSample::Between(a, b) => (a..b + 1, true),
        CursorSample::NoData => return Ok(no_data(texts)),
    };
    let Some((s, chain)) = s.and_then(|s| Some((&s.stretch, chains.chain(s.source)?))) else {
        return Ok(no_data(texts));
    };
    values.clear();
    read::visit_raw(chain, (track.track, track.element), range, raw, &mut |_, part| values.extend_from_slice(part))?;
    let readout = digits.readout();
    let lane = LaneDigits::of_lane(axis.range, (readout, from), unit);
    let scale = s.grid.scale;
    let float = matches!(track.element.scalar(), Element::F32 | Element::F64);
    let text = |v: f64| {
        fmt::from_fn(move |f| {
            if track.element.scalar() == Element::Bool || (unit.is_empty() && !float) {
                return write!(f, "{}", value_shown(track.element, v, scale, "", readout));
            }
            // in the lane's prefix and digits; on a log axis each value in its own
            let x = v * scale.to_f64();
            let digits = if axis.log_floor.is_some() {
                LaneDigits::of_value(x, readout, unit)
            } else {
                lane
            };
            write!(f, "{}", digits.value_shown(x, unit))
        })
    };
    for c in 0..channels {
        let at = |k: usize| values.get(k * channels + c).copied();
        match (at(0), at(1), between) {
            (Some(a), _, false) => texts.list_fmt(format_args!("{}{}", name(c), text(a))),
            (Some(a), Some(b), true) => texts.list_fmt(format_args!("{}{} \u{2026} {}", name(c), text(a), text(b))),
            _ => texts.list_fmt(format_args!("{}no data", name(c))),
        }
    }
    Ok(texts.list_since(start))
}

/// Sample value `v` as read (a count for an integer element) times `scale`, with `unit`, exact where it can be.
///
/// A value whose decimal does not end is written with "~" and the significant digits of a readout by default
/// ([Digits::readout]); NaN and infinities by name. A float sample at scale 1 is written in the shortest form that
/// reads back as the same float.
pub fn value_text(element: Element, v: f64, scale: Magnitude, unit: &str) -> String {
    value_shown(element, v, scale, unit, Digits::DEFAULT.readout()).to_string()
}

/// [value_text], written straight into a formatter, a value not written exactly with `approx` significant digits.
pub(crate) fn value_shown(element: Element, v: f64, scale: Magnitude, unit: &str, approx: u8) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        write_number(f, (element, v, scale), approx)?;
        write!(f, "{}", super::scale::Unit(unit))
    })
}

fn write_number(f: &mut fmt::Formatter<'_>, (element, v, scale): (Element, f64, Magnitude), approx: u8) -> fmt::Result {
    let element = element.scalar();
    if element == Element::Bool {
        return f.write_str(if v == 0.0 { "false" } else { "true" });
    }
    if v.is_nan() {
        return f.write_str("NaN");
    }
    if v.is_infinite() {
        return f.write_str(if v > 0.0 { "+inf" } else { "\u{2212}inf" });
    }
    let float = matches!(element, Element::F32 | Element::F64);
    let one = scale.to_ratio() == Some((1, 1));
    if float && one {
        if element == Element::F32 {
            #[expect(clippy::cast_possible_truncation, reason = "an f32 sample, read as f64: back to itself")]
            let x = v as f32;
            return write!(MinusSign::new(f), "{x}");
        }
        return write!(MinusSign::new(f), "{v}");
    }
    // an integer count below 2^53 is exact in f64; its value is count * num / den
    let exact = (!float && v.abs() < 9_007_199_254_740_992.0).then_some(()).and(scale.to_ratio());
    #[expect(clippy::cast_possible_truncation, reason = "an integer count below 2^53, exact")]
    if let Some(d) = exact.and_then(|(n, d)| decimal(v as i128, (n, d))) {
        write!(f, "{d}")
    } else {
        f.write_char('~')?;
        write_significant(&mut MinusSign::new(f), v * scale.to_f64(), usize::from(approx))
    }
}

/// A decimal written exactly: its sign, integer part, and fraction of `digits` digits.
struct Decimal {
    negative: bool,
    int: u128,
    frac: u128,
    digits: usize,
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_char(crate::ruler::MINUS)?;
        }
        write!(f, "{}", self.int)?;
        if self.digits > 0 {
            write!(f, ".{:0>w$}", self.frac, w = self.digits)?;
        }
        Ok(())
    }
}

/// `count * n / d` as a decimal written exactly, when its digits end: the reduced denominator holds only 2s and 5s.
fn decimal(count: i128, (n, d): (u128, u128)) -> Option<Decimal> {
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
    let pow = 10i128.checked_pow(digits)?;
    let scaled = p.checked_mul(pow)? / (d / i128::try_from(g).ok()?);
    let abs = scaled.unsigned_abs();
    let pow = pow.unsigned_abs();
    Some(Decimal {
        negative: scaled < 0,
        int: abs / pow,
        frac: abs % pow,
        digits: digits as usize,
    })
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// `x` to `digits` significant digits, trailing zeros dropped.
fn write_significant(f: &mut impl fmt::Write, x: f64, digits: usize) -> fmt::Result {
    let mut t = StackText::<48>::new();
    write!(t, "{:.*e}", digits.saturating_sub(1), x)?;
    let back: f64 = t.as_str().parse().unwrap_or(x);
    write!(f, "{back}")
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
        assert_eq!(value_text(Element::Bool, 1.0, Magnitude::ratio(1, 1), ""), "true");
        assert_eq!(value_text(Element::Bool, 0.0, Magnitude::ratio(1, 1), ""), "false");
    }
}
