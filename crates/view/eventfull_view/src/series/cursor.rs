//! A series lane's value at the cursor (E4): the sample at the cursor's tick exactly, or, between two samples, as the
//! lane's [CursorReadout] says: the last sample held (the default), the line between them, or both. A lane writes
//! values in its prefix and its readout's digits ([LaneDigits], TL-45), so the readout keeps its width; a count, an
//! integer whose scale is a whole number, on a lane without a unit is written with every digit.

use std::fmt;
use std::ops::Range;

use eventfull_store::{LayerStretch, NumberBufs, PieceSources, StoreError};
use eventfull_time::{FloatSecs, Tick};
use exact_units::Magnitude;
use exact_units::format::Held;
use shrink_wrap::prelude::*;
use ww_tape::{Element, SeriesStretch};

use super::lane_digits::{LaneDigits, Made};
use super::scale::{Digits, DigitsFrom, NumberWidth, ValueAxis};
use super::{DisplayUnit, SeriesChains, SeriesTrack, read};
use crate::time_text::{Fineness, HeldLength};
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
    /// under [CursorReadout::Neighbours], "1.234 A \u{2026} 1.240 A"; a dash in the number's place, with the unit, where
    /// there is none; each after the channel's name where the lane has one ("low 1.234 A"). In the lane's texts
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

/// How a lane writes its channels' values at the cursor: its unit and digits, the axis a channel is drawn on, and what
/// its readouts hold from frame to frame.
pub(super) struct Forms<'a> {
    pub(super) unit: DisplayUnit<'a>,
    /// The readout takes one more ([Digits::readout]).
    pub(super) digits: Digits,
    pub(super) from: DigitsFrom,
    pub(super) width: NumberWidth,
    /// The row a channel is drawn in, by its index, and the row's axis.
    pub(super) axis_of: &'a dyn Fn(usize) -> (usize, ValueAxis),
    /// By row.
    pub(super) rows: &'a mut [Held],
    /// By channel.
    pub(super) channels: &'a mut [Held],
    /// The form last made.
    pub(super) made: &'a mut Option<Made>,
}

impl Forms<'_> {
    /// The digits of channel `c` writing `values`: those of its row's range; on a log axis those of a prefix that
    /// follows them, unless the width is fixed. A lane of `counts` writes them with every
    /// digit.
    fn of(&mut self, c: usize, values: [Option<f64>; 2], counts: Option<Counts>) -> LaneDigits {
        let (row, axis) = (self.axis_of)(c);
        let digits = self.digits.readout();
        if let Some(counts) = counts {
            let between = (counts == Counts::Between).then_some(digits);
            return LaneDigits::of_counts(axis.range, between, self.width);
        }
        // a lane keeps a place for each of its rows and channels
        let mut fresh = Held::new();
        if axis.log_floor.is_some() && !matches!(self.width, NumberWidth::Fixed { .. }) {
            let most = values.into_iter().flatten().max_by(|a, b| a.abs().total_cmp(&b.abs()));
            return LaneDigits::following(self.channels.get_mut(c).unwrap_or(&mut fresh), most, digits, self.unit);
        }
        let held = self.rows.get_mut(row).unwrap_or(&mut fresh);
        Made::of_lane_held(self.made, held, (axis.range, (digits, self.from)), (self.unit, self.width))
    }
}

/// What a channel reads at the pointer or the cursor, for the lane's card ([super::card]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Reading {
    /// Its value in the unit: the first of two samples written; 0 or 1 of a bit; none where there is no data.
    pub(super) value: Option<f64>,
    /// The digits it is written with, then those of a mean of such values; none for a bit.
    pub(super) digits: Option<(LaneDigits, LaneDigits)>,
}

/// What a lane of counts writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counts {
    /// Samples: whole numbers.
    Whole,
    /// Values on the line between two samples.
    Between,
}

/// The samples read for a cursor that falls `at`, and the two it lies between where `readout` shows both.
fn samples_read(at: CursorSample, readout: CursorReadout) -> (Range<u64>, Option<(u64, u64)>) {
    match at {
        CursorSample::Exact(i) | CursorSample::Past(i) => (i..i + 1, None),
        CursorSample::Between(a, _) if readout == CursorReadout::Held => (a..a + 1, None),
        CursorSample::Between(a, b) => (a..b + 1, Some((a, b))),
        CursorSample::NoData => (0..0, None),
    }
}

/// The texts of `track`'s value at tick `t`, which falls `at` in stretch `s`, read from its source's chain in
/// `chains`, per channel, after the channel's name in `names` where it has one, into `texts`: two samples read at most,
/// into `values` through `raw`. Between two samples `readout` says what is written. Values are written as `forms` says; a
/// count, an integer whose scale is a whole number, on a lane without a unit with every digit. Where there is no value a
/// dash stands in the number's place, the unit in its own.
/// Each channel's reading goes to `reads` too.
/// Answers the texts and, under [CursorReadout::Held], the held sample's index and tick.
pub(super) fn texts<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (t, at, s, readout): (i64, CursorSample, Option<&LayerStretch>, CursorReadout),
    (names, forms): (&[String], &mut Forms<'_>),
    (texts, values, raw, reads): (&mut Texts, &mut Vec<f64>, &mut NumberBufs, &mut Vec<Reading>),
) -> Result<(TextList, Option<(u64, i64)>), StoreError> {
    let channels = track.channels.max(1);
    let start = texts.list_start();
    let bits = track.element.scalar() == Element::Bool;
    // bits have no line between two samples: they hold
    let readout = match readout {
        CursorReadout::Interpolated if bits => CursorReadout::Held,
        CursorReadout::Unknown(_) => CursorReadout::Held,
        r => r,
    };
    let (range, between) = samples_read(at, readout);
    values.clear();
    reads.clear();
    let mut held = None;
    // where the cursor lies between the two samples, 0 to 1, for the line between them
    let mut part = None;
    if let Some((ls, chain)) = s.and_then(|s| Some((s, chains.chain(s.source)?))) {
        let tick = |i: u64| read::tick(&ls.stretch, ls.period, i);
        if readout == CursorReadout::Held || matches!(at, CursorSample::Past(_)) {
            held = tick(range.start).map(|t| (range.start, t));
        }
        #[expect(clippy::cast_precision_loss, reason = "a share of the ticks between two samples")]
        let share = |(ta, tb): (i64, i64)| (tb > ta).then(|| (t - ta) as f64 / (tb - ta) as f64);
        part = between.and_then(|(a, b)| tick(a).zip(tick(b))).and_then(share);
        chain.visit_numbers(track.track, range, raw, &mut |_, part| values.extend_from_slice(part))?;
    }
    // where there is no sample, as the last stretch writes them
    let scale = s.or(track.stretches().last()).map_or(Magnitude::ONE, |s| s.stretch.grid.scale);
    let float = matches!(track.element.scalar(), Element::F32 | Element::F64);
    // a sample worth a fraction, sound's 1/32768, takes the lane's digits
    let whole = forms.unit.is_empty() && !float && matches!(scale.to_ratio(), Some((_, 1)));
    let counts = whole.then_some(if readout == CursorReadout::Interpolated {
        Counts::Between
    } else {
        Counts::Whole
    });
    for c in 0..channels {
        let name = fmt::from_fn(|f| names.get(c).map_or(Ok(()), |n| write!(f, "{n} ")));
        let read = |k: usize| values.get(k * channels + c).map(|v| v * scale.to_f64());
        if bits {
            texts.list_fmt(format_args!("{name}{}", bits_shown(read(0), read(1))));
            reads.push(Reading { value: read(0), digits: None });
            continue;
        }
        let shown = match (read(0), read(1), readout) {
            (Some(a), Some(b), CursorReadout::Interpolated) => [Some(part.map_or(a, |p| a + (b - a) * p)), None],
            (a, b, _) => [a, b],
        };
        let digits = forms.of(c, shown, counts);
        let mean = if counts.is_some() {
            forms.of(c, shown, Some(Counts::Between))
        } else {
            digits
        };
        reads.push(Reading { value: shown[0], digits: Some((digits, mean)) });
        let unit = forms.unit;
        let first = digits.maybe_shown(shown[0], unit);
        match shown[1] {
            None => texts.list_fmt(format_args!("{name}{first}")),
            Some(b) => texts.list_fmt(format_args!("{name}{first} \u{2026} {}", digits.value_shown(b, unit))),
        }
    }
    Ok((texts.list_since(start), held))
}

/// The text of a lane's one `value` at the cursor, a dash in its place without one, into `texts`; its reading into
/// `reads`. A whole number without a unit takes the lane's digits too: a field says nothing of what it counts.
pub(super) fn one_text(value: Option<f64>, forms: &mut Forms<'_>, (texts, reads): (&mut Texts, &mut Vec<Reading>)) -> TextList {
    let start = texts.list_start();
    let digits = forms.of(0, [value, None], None);
    reads.clear();
    reads.push(Reading { value, digits: Some((digits, digits)) });
    texts.list_fmt(format_args!("{}", digits.maybe_shown(value, forms.unit)));
    texts.list_since(start)
}

/// A lane of bits' value at the cursor: the sample `a`, or `a` and `b` where the cursor lies between the two; a dash
/// without one.
fn bits_shown(a: Option<f64>, b: Option<f64>) -> impl fmt::Display {
    let bit = |v: f64| if v == 0.0 { "false" } else { "true" };
    fmt::from_fn(move |f| match (a, b) {
        (Some(a), Some(b)) => write!(f, "{} \u{2026} {}", bit(a), bit(b)),
        (a, _) => f.write_str(a.map_or("\u{2013}", bit)),
    })
}

/// Each value of `track`'s sample held at tick `t`, read from its source's chain in `chains`, into `out` in the unit:
/// the last sample at or before `t` wherever the cursor there would write one ([locate]), the run's live edge or end
/// at `end`. Answers the held sample's tick; none, `out` left empty, where there is no data (TL-162).
pub(crate) fn held_values<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (t, end): (i64, Option<i64>),
    (out, raw): (&mut Vec<f64>, &mut NumberBufs),
) -> Result<Option<Tick>, StoreError> {
    out.clear();
    let (CursorSample::Exact(i) | CursorSample::Past(i) | CursorSample::Between(i, _), Some(ls)) = locate(track, t, end) else {
        return Ok(None);
    };
    let Some(chain) = chains.chain(ls.source) else { return Ok(None) };
    let k = ls.stretch.grid.scale.to_f64();
    chain.visit_numbers(track.track, i..i + 1, raw, &mut |_, part| {
        out.extend(part.iter().map(|v| v * k));
    })?;
    Ok(read::tick(&ls.stretch, ls.period, i).map(Tick).filter(|_| !out.is_empty()))
}

/// The values of the sample after the one held at tick `t`, as [held_values] reads that, into `out`, where `t` lies between
/// the two in one stretch. Answers how far `t` is towards it, 0 to 1; none, `out` left empty, anywhere else: on a sample, in
/// a gap, past the last one.
pub(crate) fn next_values<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    track: &SeriesTrack,
    (t, end): (i64, Option<i64>),
    (out, raw): (&mut Vec<f64>, &mut NumberBufs),
) -> Result<Option<f64>, StoreError> {
    out.clear();
    let (CursorSample::Between(i, next), Some(ls)) = locate(track, t, end) else {
        return Ok(None);
    };
    let (Some(from), Some(to)) = (read::tick(&ls.stretch, ls.period, i), read::tick(&ls.stretch, ls.period, next)) else {
        return Ok(None);
    };
    let Some(chain) = chains.chain(ls.source) else { return Ok(None) };
    let k = ls.stretch.grid.scale.to_f64();
    chain.visit_numbers(track.track, next..next + 1, raw, &mut |_, part| {
        out.extend(part.iter().map(|v| v * k));
    })?;
    #[expect(clippy::cast_precision_loss, reason = "a share of the way between two samples")]
    let share = (t - from) as f64 / (to - from).max(1) as f64;
    Ok((!out.is_empty()).then_some(share))
}

/// How long `age` ago was: "12.0 ms ago", "4.2 s ago", its digits and unit in place as it grows. `held` is what the
/// readout kept from its last age.
pub(super) fn age_shown(held: &mut HeldLength, age: FloatSecs) -> impl fmt::Display + use<> {
    let age = held.show(age, Fineness::Digits(AGE_DIGITS));
    fmt::from_fn(move |f| write!(f, "{age} ago"))
}

/// Significant digits of a held sample's age.
const AGE_DIGITS: u8 = 2;
