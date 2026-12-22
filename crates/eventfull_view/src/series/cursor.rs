//! A series lane's value at the cursor (E4): the sample at the cursor's tick exactly, or, between two samples, as the
//! lane's [CursorReadout] says: the last sample held (the default), the line between them, or both. A lane writes
//! values in its prefix and its readout's digits ([LaneDigits], TL-45), so the readout keeps its width; a count, an
//! integer whose scale is a whole number, on a lane without a unit is written exactly, or with "~" and those digits.

use std::fmt::{self, Write as _};

use eventfull_store::{LayerStretch, PieceSources, StoreError};
use eventfull_time::{FloatSecs, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::{Element, SeriesStretch};

use super::scale::{CountWidth, Digits, DigitsFrom, LaneDigits, NumberWidth, ValueAxis};
use super::{DisplayUnit, SeriesChains, SeriesTrack, read};
use crate::digits::{MinusSign, StackText};
use crate::time_text::{duration, long_time};
use crate::{Text, TextList, Texts};

/// Where the cursor falls among a track's samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorSample {
    /// On sample `0`'s tick.
    Exact(u64),
    /// Between two consecutive samples of one stretch.
    Between(u64, u64),
    /// Past sample `0` with no sample after it to read: after the track's last sample up to its coverage
    /// ([covered_to]), or before a stretch that goes on from it without a gap. Every [CursorReadout] writes it held.
    Past(u64),
    /// In a restart's gap, before the first sample, or past the last sample's coverage: no value.
    NoData,
}

/// What a series lane writes at the cursor when it lies between two samples (TRK-2), saved per lane
/// ([crate::LaneDef::cursor_readout]). On a sample's tick each writes that sample.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum CursorReadout {
    /// The last sample at or before the cursor: always one value, steady as the cursor crosses a live run's sample
    /// grid; its dot is ringed and its age shown ([CursorValue::held]).
    #[default]
    Held,
    /// The line between the two samples at the cursor's tick; bits, which have no line between, as held.
    Interpolated,
    /// Both samples: "0.474 m … 0.460 m".
    Neighbours,
}

impl CursorReadout {
    /// Its name in a menu: "held", "interpolated", "neighbours".
    pub fn name(self) -> &'static str {
        match self {
            Self::Held | Self::Unknown(_) => "held",
            Self::Interpolated => "interpolated",
            Self::Neighbours => "neighbours",
        }
    }
}

/// The sample a held readout writes ([CursorReadout::Held]): the last at or before the cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeldSample {
    /// Its index in the track: its point in each channel's trace ([super::TracePoint::index]), ringed.
    pub index: u64,
    /// Its tick.
    pub tick: Tick,
    /// Its tick along the axis.
    pub along: f64,
    /// How long before the cursor it was taken, "12 ms ago", shown faintly; only from the tick the next sample is due,
    /// a period on, when it is late: none within the track's period, on the cursor's tick among them. In the lane's texts
    /// ([super::SeriesLane::text]).
    pub age: Option<Text>,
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
    /// Per channel, its value with the unit: "1.234 A"; between samples as the lane's [CursorReadout] says, both
    /// under [CursorReadout::Neighbours], "1.234 A \u{2026} 1.240 A"; "no data" for every channel where there is none;
    /// each after the channel's name where the lane has one ("low 1.234 A"). In the lane's texts
    /// ([super::SeriesLane::list]).
    pub texts: TextList,
    /// The sample written under [CursorReadout::Held]; none under the others or where there is no data.
    pub held: Option<HeldSample>,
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

/// How far the last sample of a track's last stretch `ls` holds, and whether that tick is inside.
///
/// It holds to `end`, the run's live edge or end, inclusive, where there is one; else up to one period past it, as a
/// sample holds until the next. The cursor's value and a lane of bits both use it ([CursorSample::Past],
/// [super::BitRun]). None without samples.
pub fn covered_to(ls: &LayerStretch, end: Option<i64>) -> Option<(i64, bool)> {
    match end {
        Some(e) => Some((e, true)),
        None => ls.tick(ls.samples().end).map(|next| (next, false)),
    }
}

/// Where tick `t` falls among `track`'s samples, the run's live edge or end at `end` ([covered_to]).
pub(super) fn locate(track: &SeriesTrack, t: i64, end: Option<i64>) -> (CursorSample, Option<&LayerStretch>) {
    let stretches = track.stretches();
    for (k, ls) in stretches.iter().enumerate() {
        let s = &ls.stretch;
        match sample_at(s, ls.period, t) {
            Some((i, false)) if i + 1 < s.end_item.get() => return (CursorSample::Between(i, i + 1), Some(ls)),
            Some((i, _)) => return (CursorSample::Exact(i), Some(ls)),
            None => {}
        }
        // past this stretch's last sample: held up to the next stretch where it goes on without a gap, else up to the
        // run's end after the last stretch
        let (Some(last), Some(i)) = (ls.last_tick(), ls.samples().end.checked_sub(1)) else {
            continue;
        };
        let held = match stretches.get(k + 1) {
            Some(next) => !crate::jump::gap(ls, next) && next.first_tick().is_some_and(|f| t < f),
            None => covered_to(ls, end).is_some_and(|(to, inclusive)| t < to || (inclusive && t == to)),
        };
        if t > last && held {
            return (CursorSample::Past(i), Some(ls));
        }
    }
    (CursorSample::NoData, None)
}

/// The axis a channel is drawn on, by its index.
pub(super) type AxisOf<'a> = &'a dyn Fn(usize) -> ValueAxis;

/// The texts of `track`'s value at tick `t`, which falls `at` in stretch `s`, read from its source's chain in
/// `chains`, per channel, with `unit`, after the channel's name in `names` where it has one, into `texts`: two samples
/// read at most, into `values` through `raw`. Between two samples `readout` says what is written. Values take the
/// readout of the lane's `digits`, counted as `from` says over the axis `axis_of` gives the channel; a count, an integer
/// whose scale is a whole number, on a lane without a unit is written exactly.
/// Answers the texts and, under [CursorReadout::Held], the held sample's index and tick.
pub(super) fn texts<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (t, at, s, readout): (i64, CursorSample, Option<&LayerStretch>, CursorReadout),
    (unit, names, axis_of, (digits, from, width)): (DisplayUnit<'_>, &[String], AxisOf<'_>, (Digits, DigitsFrom, NumberWidth)),
    (texts, values, raw): (&mut Texts, &mut Vec<f64>, &mut read::RawBufs),
) -> Result<(TextList, Option<(u64, i64)>), StoreError> {
    let channels = track.channels.max(1);
    let start = texts.list_start();
    let name = |c: usize| fmt::from_fn(move |f| names.get(c).map_or(Ok(()), |n| write!(f, "{n} ")));
    let no_data = |texts: &mut Texts| {
        for c in 0..channels {
            texts.list_fmt(format_args!("{}no data", name(c)));
        }
        (texts.list_since(start), None)
    };
    let bits = track.element.scalar() == Element::Bool;
    // bits have no line between two samples: they hold
    let readout = match readout {
        CursorReadout::Interpolated if bits => CursorReadout::Held,
        CursorReadout::Unknown(_) => CursorReadout::Held,
        r => r,
    };
    let (range, between) = match at {
        CursorSample::Exact(i) | CursorSample::Past(i) => (i..i + 1, None),
        CursorSample::Between(a, _) if readout == CursorReadout::Held => (a..a + 1, None),
        CursorSample::Between(a, b) => (a..b + 1, Some((a, b))),
        CursorSample::NoData => return Ok(no_data(texts)),
    };
    let Some((ls, chain)) = s.and_then(|s| Some((s, chains.chain(s.source)?))) else {
        return Ok(no_data(texts));
    };
    let s = &ls.stretch;
    let held = match (readout, at) {
        (CursorReadout::Held, _) | (_, CursorSample::Past(_)) => read::tick(s, ls.period, range.start).map(|tick| (range.start, tick)),
        _ => None,
    };
    // where the cursor lies between the two samples, 0 to 1, for the line between them
    let part = between.and_then(|(a, b)| {
        let (ta, tb) = (read::tick(s, ls.period, a)?, read::tick(s, ls.period, b)?);
        #[expect(clippy::cast_precision_loss, reason = "a share of the ticks between two samples")]
        (tb > ta).then(|| (t - ta) as f64 / (tb - ta) as f64)
    });
    values.clear();
    read::visit_raw(chain, (track.track, track.element), range, raw, &mut |_, part| values.extend_from_slice(part))?;
    let readout_digits = digits.readout();
    let fixed = matches!(width, NumberWidth::Fixed { .. });
    let scale = s.grid.scale;
    let float = matches!(track.element.scalar(), Element::F32 | Element::F64);
    // a count is written exactly, in no prefix; a sample worth a fraction, sound's 1/32768, in the lane's digits
    let count = unit.is_empty() && !float && matches!(scale.to_ratio(), Some((_, 1)));
    let text = |v: f64, axis: ValueAxis| {
        fmt::from_fn(move |f| {
            if bits {
                return write!(f, "{}", value_shown(track.element, v, scale, "", readout_digits));
            }
            if count {
                let n = value_shown(track.element, v, scale, "", readout_digits);
                return write!(f, "{}", CountWidth::shown(CountWidth::of_range(axis.range, width), n));
            }
            // in the lane's prefix and digits; on a log axis each value in its own, unless the width is fixed
            let x = v * scale.to_f64();
            let digits = if axis.log_floor.is_some() && !fixed {
                LaneDigits::of_value(x, readout_digits, unit)
            } else {
                LaneDigits::of_lane_at(axis.range, (readout_digits, from), unit, width)
            };
            write!(f, "{}", digits.value_shown(x, unit))
        })
    };
    for c in 0..channels {
        let axis = axis_of(c);
        let at = |k: usize| values.get(k * channels + c).copied();
        match (at(0), at(1), readout) {
            (Some(a), None, _) => texts.list_fmt(format_args!("{}{}", name(c), text(a, axis))),
            (Some(a), Some(b), CursorReadout::Interpolated) => {
                let v = part.map_or(a, |p| a + (b - a) * p);
                texts.list_fmt(format_args!("{}{}", name(c), text(v, axis)));
            }
            (Some(a), Some(b), _) => texts.list_fmt(format_args!("{}{} \u{2026} {}", name(c), text(a, axis), text(b, axis))),
            _ => texts.list_fmt(format_args!("{}no data", name(c))),
        }
    }
    Ok((texts.list_since(start), held))
}

/// Each value of `track`'s sample held at tick `t`, read from its source's chain in `chains`, into `out` in the unit:
/// the last sample at or before `t` wherever the cursor there would write one ([locate]), the run's live edge or end
/// at `end`. Answers the held sample's tick; none, `out` left empty, where there is no data (TL-162).
pub(crate) fn held_values<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (t, end): (i64, Option<i64>),
    (out, raw): (&mut Vec<f64>, &mut read::RawBufs),
) -> Result<Option<Tick>, StoreError> {
    out.clear();
    let (CursorSample::Exact(i) | CursorSample::Past(i) | CursorSample::Between(i, _), Some(ls)) = locate(track, t, end) else {
        return Ok(None);
    };
    let Some(chain) = chains.chain(ls.source) else { return Ok(None) };
    let k = ls.stretch.grid.scale.to_f64();
    read::visit_raw(chain, (track.track, track.element), i..i + 1, raw, &mut |_, part| {
        out.extend(part.iter().map(|v| v * k));
    })?;
    Ok(read::tick(&ls.stretch, ls.period, i).map(Tick).filter(|_| !out.is_empty()))
}

/// How long `age` ago was, to two digits: "12 ms ago", "4.2 s ago".
pub(super) fn age_shown(age: FloatSecs) -> impl fmt::Display {
    let age = age.get();
    fmt::from_fn(move |f| match long_time(age, "s") {
        Some(s) => write!(f, "{} ago", duration(s)),
        None => write!(f, "{} ago", LaneDigits::of_value(age, AGE_DIGITS, "s").value_shown(age, "s")),
    })
}

/// Significant digits of a held sample's age.
const AGE_DIGITS: u8 = 2;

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
    // an interpolated count between two is no count: approximate
    let exact = (!float && v.abs() < 9_007_199_254_740_992.0 && v.fract() == 0.0)
        .then_some(())
        .and(scale.to_ratio());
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
