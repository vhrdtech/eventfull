//! A series: each channel along time, how its samples spread, and the largest of them close up.

use eventfull_spread::{Samples, Spread, Stat};
use exact_units::Ratio64;
use ww_tape::{ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use super::Count;
use super::numbers::{Bars, BarsScale, TimeSpan, seconds_of, time_text, value_text};
use crate::digits::group_digits;
use crate::inspect::ticks_of;
use crate::series::{DisplayUnit, value_name};

/// The most bars of a channel's values.
const VALUE_BARS_MAX: usize = 128;
/// How much higher the quiet part is drawn at least, for a figure of its own.
const QUIET_TIMES_MIN: f64 = 4.0;
/// How much higher it is drawn at most.
const QUIET_TIMES_MAX: f64 = 1_048_576.0;

/// The values of a sample.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Values {
    channels: usize,
    parts: usize,
    period: Ratio64,
    unit: String,
    /// Whether the numbers are stored as whole ones
    whole: bool,
}

impl Values {
    /// Those of the series `def`; None where its samples are of another type than numbers.
    pub(super) fn of(def: &TrackDefOwned) -> Option<Self> {
        let (TrackKindOwned::Series(series), ItemsOwned::Numbers { element, unit }) = (&def.kind, &def.items) else {
            return None;
        };
        Some(Self {
            channels: usize::try_from(series.channels.0).ok()?.max(1),
            parts: usize::try_from(element.parts.0).ok()?.max(1),
            period: series.period,
            unit: unit_name(unit.as_ref()),
            whole: element.exponent_bits == 0,
        })
    }

    pub(super) fn count(&self) -> usize {
        self.channels.saturating_mul(self.parts)
    }

    fn name(&self, lane: usize) -> String {
        if self.count() == 1 {
            String::new()
        } else {
            value_name(lane, (self.channels.saturating_mul(self.parts), self.parts), None).to_string()
        }
    }
}

/// The symbol of an `exact_units` unit by its path: "Hz"; empty without one.
pub(super) fn unit_name(unit: Option<&TypeRefOwned>) -> String {
    unit.map_or_else(String::new, |u| u.path.rsplit("::").next().unwrap_or_default().to_owned())
}

/// A series' figures.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesFigure {
    /// The time along every channel.
    pub time: TimeSpan,
    /// The width of a column along it, 0 to 1.
    pub column: f64,
    /// Each value of a sample: a channel, or a part of a complex one.
    pub lanes: Vec<LaneFigure>,
}

/// One value of the samples.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneFigure {
    /// Its name; empty where a sample is one number.
    pub name: String,
    /// The columns that hold samples, in order of time.
    pub columns: Vec<Column>,
    /// The values at the bottom and the top of the figure, in the unit.
    pub range: (f64, f64),
    /// The same as text.
    pub range_texts: (String, String),
    /// How many times higher the quiet part is worth drawing; None where nothing is quiet.
    pub quiet_times: Option<f64>,
    /// The samples around the largest one.
    pub largest: Option<LargestFigure>,
    /// How often which values come; None where all are one.
    pub bars: Option<Bars>,
    /// The texts under the bars: their ends, and zero with its place where it lies between them.
    pub bar_texts: Option<(String, String, Option<f64>)>,
    /// The numbers over the whole track.
    pub in_all: Vec<InAll>,
}

/// The samples of one column of the figure, in the unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    /// Where it starts along the time, 0 to 1.
    pub at: f64,
    /// The least and the most of its samples.
    pub ends: (f64, f64),
    /// What is drawn solid: minus to plus the rms of samples around zero, else their mean twice.
    pub inner: (f64, f64),
}

/// The samples around the one furthest from zero.
#[derive(Debug, Clone, PartialEq)]
pub struct LargestFigure {
    /// Each sample's place along the figure, 0 to 1, and its value in the unit; NaN where that is no finite number.
    pub points: Vec<(f64, f64)>,
    /// The values at the bottom and the top.
    pub range: (f64, f64),
    /// When it starts, from the track's first sample.
    pub start: String,
    /// How long it is.
    pub width: String,
}

/// One number over the whole track.
#[derive(Debug, Clone, PartialEq)]
pub struct InAll {
    /// What it is.
    pub name: &'static str,
    /// The number as stored; empty where that is the number in the unit.
    pub stored: String,
    /// The number in the unit.
    pub text: String,
}

pub(super) fn figure(values: &Values, samples: &Samples, spreads: &[Spread], count: &Count<'_>) -> Option<SeriesFigure> {
    let columns = samples.columns();
    let (first, last) = columns.span()?;
    let time = TimeSpan::new(count.clock, first, last.saturating_add(ticks_of(values.period)));
    let lanes = spreads
        .iter()
        .enumerate()
        .filter_map(|(lane, spread)| lane_figure(values, samples, (lane, spread), (&time, count)));
    let lanes: Vec<_> = lanes.collect();
    let width = time.share(first.saturating_add(i64::try_from(columns.width()).unwrap_or(i64::MAX)));
    (!lanes.is_empty()).then_some(SeriesFigure { column: width, time, lanes })
}

fn lane_figure(
    values: &Values,
    samples: &Samples,
    (lane, spread): (usize, &Spread),
    (time, count): (&TimeSpan, &Count<'_>),
) -> Option<LaneFigure> {
    let worth = count.worth;
    let all = samples.all(lane);
    let (lo, hi) = (all.least()? * worth, all.most()? * worth);
    let around_zero = lo < 0.0 && hi > 0.0;
    let columns = samples.columns();
    let held = columns.iter().enumerate().filter_map(|(at, rows)| {
        let stat = rows.get(lane)?;
        let (least, most) = (stat.least()? * worth, stat.most()? * worth);
        let inner = if around_zero {
            let rms = stat.rms()? * worth;
            (-rms, rms)
        } else {
            let mean = stat.mean()? * worth;
            (mean, mean)
        };
        Some(Column {
            at: time.share(columns.ticks(at).start),
            ends: (least, most),
            inner,
        })
    });
    let held: Vec<Column> = held.collect();
    let range = range_of(lo, hi);
    let unit = DisplayUnit::from(values.unit.as_str());
    let bars = Bars::new(spread, BarsScale::Linear, VALUE_BARS_MAX, worth);
    let bar_texts = bars.as_ref().map(|b| {
        let zero = (b.ends.0 < 0.0 && b.ends.1 > 0.0).then(|| b.mark(0.0).at);
        (value_text(b.ends.0, unit), value_text(b.ends.1, unit), zero)
    });
    Some(LaneFigure {
        name: values.name(lane),
        quiet_times: around_zero.then(|| quiet_times(&held, range.1)).flatten(),
        columns: held,
        range,
        range_texts: (value_text(range.0, unit), value_text(range.1, unit)),
        largest: largest(samples, lane, time, count),
        bars,
        bar_texts,
        in_all: in_all(values, &all, samples, (lane, worth)),
    })
}

/// The range a figure of values from `lo` to `hi` is drawn over: even around zero where they lie on both its sides.
fn range_of(lo: f64, hi: f64) -> (f64, f64) {
    if lo < 0.0 && hi > 0.0 {
        let most = hi.max(-lo);
        (-most, most)
    } else if hi > lo {
        (lo, hi)
    } else {
        // one value stands in the middle
        let half = if lo == 0.0 { 1.0 } else { lo.abs() / 2.0 };
        (lo - half, lo + half)
    }
}

/// How many times higher to draw `columns` for half of them to fill a figure up to `most`: a power of two.
fn quiet_times(columns: &[Column], most: f64) -> Option<f64> {
    let mut peaks: Vec<f64> = columns.iter().map(|c| c.ends.1.max(-c.ends.0)).filter(|p| *p > 0.0).collect();
    peaks.sort_by(f64::total_cmp);
    let middle = peaks.get(peaks.len() / 2)?;
    let times = (most / middle).log2().floor().exp2().min(QUIET_TIMES_MAX);
    (times >= QUIET_TIMES_MIN).then_some(times)
}

fn largest(samples: &Samples, lane: usize, time: &TimeSpan, count: &Count<'_>) -> Option<LargestFigure> {
    let around = samples.largest(lane)?.around();
    let (from, to) = (around.first()?.0, around.last()?.0);
    if to <= from {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "places drawn, not stored")]
    let at = |tick: i64| tick.saturating_sub(from) as f64 / to.saturating_sub(from) as f64;
    // an infinite sample is a gap, as one that is not a number: it would leave the others no height
    let value = |v: f64| if v.is_finite() { v * count.worth } else { f64::NAN };
    let points: Vec<(f64, f64)> = around.iter().map(|(tick, v)| (at(*tick), value(*v))).collect();
    let ends = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, v)| (lo.min(*v), hi.max(*v)));
    Some(LargestFigure {
        points,
        range: range_of(ends.0, ends.1),
        start: time_text(seconds_of(count.clock, time.ticks_to(from))),
        width: time_text(seconds_of(count.clock, to.saturating_sub(from))),
    })
}

fn in_all(values: &Values, all: &Stat, samples: &Samples, (lane, worth): (usize, f64)) -> Vec<InAll> {
    let unit = DisplayUnit::from(values.unit.as_str());
    let scaled = values.whole && worth != 1.0;
    let of = |name, v: Option<f64>| {
        v.map(|v| InAll {
            name,
            stored: if scaled {
                value_text(v, DisplayUnit::from(""))
            } else {
                String::new()
            },
            text: value_text(v * worth, unit),
        })
    };
    let mut rows: Vec<InAll> = [
        ("most", all.most()),
        ("least", all.least()),
        ("mean", all.mean()),
        ("rms", all.rms()),
    ]
    .into_iter()
    .filter_map(|(name, v)| of(name, v))
    .collect();
    if samples.limits().is_some() {
        let n = samples.at_limit(lane);
        let text = format!("{} {}", group_digits(n), if n == 1 { "sample" } else { "samples" });
        rows.push(InAll { name: "at the limit", stored: String::new(), text });
    }
    rows
}
