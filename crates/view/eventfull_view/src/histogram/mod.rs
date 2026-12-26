//! The distribution of one numeric value over a track's events (AX-2).
//!
//! Bins on a linear or log scale, counts or the complementary cumulative distribution, percentiles, and a power law
//! fitted over a range. [Distribution] keeps the values ascending and grows as a track does. [Bins] are made from it
//! for one [Settings] in `O(bins * log n)`: a change of settings or a grown track never walks every value again.
//! [TrackValues] reads one [Quantity] of an events track's items into a distribution, and gives the items of a range
//! of values as a [Highlight](crate::Highlight) for linked views. [Plot] lays the bins out in points for a painter.

mod fit;
mod plot;
mod ticks;
mod values;

use std::num::NonZeroU16;

pub use fit::PowerLaw;
pub use plot::{Axis, Bar, FIT_POINTS, Percentile, Plot};
pub use ticks::{AxisTicks, Lies, Measured, TICKS_MAX, raised, span_text};
pub use values::{Quantity, TrackValues};

/// Bins of a new histogram.
pub const BINS_DEFAULT: NonZeroU16 = NonZeroU16::new(40).expect("40 is not zero");
/// The most bins a histogram takes: more than a screen's width of bars.
pub const BINS_MAX: NonZeroU16 = NonZeroU16::new(4096).expect("4096 is not zero");

/// How values are placed along an axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    /// Equal steps of value.
    #[default]
    Linear,
    /// Equal ratios of value; only values above 0 have a place.
    Log,
}

/// What a bar's height counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Measure {
    /// The values in the bin.
    #[default]
    Counts,
    /// The fraction of values at or above the bin's lower edge: the complementary cumulative distribution, a straight
    /// line of slope `1 - alpha` on log-log axes where the values follow a power law.
    Ccdf,
}

/// A fraction of the values, `0..=1`: the 99th percentile is `Fraction::new(0.99)`.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Fraction(f64);

impl Fraction {
    /// The fraction `f`. None outside `0..=1` or not a number.
    pub fn new(f: f64) -> Option<Self> {
        (0.0..=1.0).contains(&f).then_some(Self(f))
    }

    /// The fraction as a number in `0..=1`.
    pub fn get(self) -> f64 {
        self.0
    }
}

/// A closed range of values, `lo <= hi`, both finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    /// The lowest value in the range.
    pub lo: f64,
    /// The highest value in the range.
    pub hi: f64,
}

impl Range {
    /// The range from `a` to `b` in either order. None when either is not finite.
    pub fn new(a: f64, b: f64) -> Option<Self> {
        (a.is_finite() && b.is_finite()).then(|| Self { lo: a.min(b), hi: a.max(b) })
    }

    /// Whether `v` lies in the range.
    pub fn contains(&self, v: f64) -> bool {
        self.lo <= v && v <= self.hi
    }
}

/// How a histogram is made and shown; the host keeps it, a view changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Bins between the smallest and the largest value on the value scale.
    pub bins: NonZeroU16,
    /// The scale of the value axis and of the bins on it.
    pub value_scale: Scale,
    /// The scale of the bars' heights. On a log scale an empty bin has no bar.
    pub height_scale: Scale,
    /// What a bar's height counts.
    pub measure: Measure,
    /// Percentiles marked along the value axis.
    pub percentiles: Vec<Fraction>,
    /// The range a power law is fitted over; none fits nothing.
    pub fit: Option<Range>,
    /// The values the value axis shows; None, or a range its scale has no place for, shows every bin.
    pub shown: Option<Range>,
    /// Fine lines between the ticks of both axes.
    pub fine_lines: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bins: BINS_DEFAULT,
            value_scale: Scale::Linear,
            height_scale: Scale::Linear,
            measure: Measure::Counts,
            percentiles: [0.5, 0.9, 0.99].into_iter().filter_map(Fraction::new).collect(),
            fit: None,
            shown: None,
            fine_lines: true,
        }
    }
}

impl Settings {
    /// Log-log axes: log bins and log heights, as sizes of crackling noise are shown.
    pub fn log_log() -> Self {
        Self {
            value_scale: Scale::Log,
            height_scale: Scale::Log,
            ..Self::default()
        }
    }
}

/// Values left out of a distribution or of its bins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Values that are not finite numbers: left out of the distribution.
    pub not_finite: u64,
    /// Finite values at or below 0: in the distribution, without a place on a log scale.
    pub not_positive: u64,
}

/// The values of a distribution, ascending, each with a tag: the ordinal of the event it is of. Grows with its track.
#[derive(Clone, Debug, Default)]
pub struct Distribution {
    sorted: Vec<f64>,
    /// The tag of each value of `sorted`.
    tags: Vec<u64>,
    not_finite: u64,
}

impl Distribution {
    /// A distribution of `values`, each tagged with its place among them.
    pub fn new(values: impl IntoIterator<Item = f64>) -> Self {
        let mut d = Self::default();
        d.extend(values.into_iter().zip(0..));
        d
    }

    /// Adds `values` with their tags: sorts them and merges them in, `O(n + k log k)` for `k` new values. Of equal
    /// values the ones added earlier come first.
    pub fn extend(&mut self, values: impl IntoIterator<Item = (f64, u64)>) {
        let mut new = Vec::new();
        for (v, tag) in values {
            if v.is_finite() {
                new.push((v, tag));
            } else {
                self.not_finite += 1;
            }
        }
        new.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some(&(first, _)) = new.first() else {
            return;
        };
        if self.sorted.last().is_none_or(|&last| last <= first) {
            self.sorted.extend(new.iter().map(|p| p.0));
            self.tags.extend(new.iter().map(|p| p.1));
            return;
        }
        let (values, tags) = (std::mem::take(&mut self.sorted), std::mem::take(&mut self.tags));
        let total = values.len() + new.len();
        self.sorted.reserve(total);
        self.tags.reserve(total);
        let mut old = values.into_iter().zip(tags).peekable();
        let mut new = new.into_iter().peekable();
        loop {
            let old_first = match (old.peek(), new.peek()) {
                (Some(a), Some(b)) => a.0 <= b.0,
                (a, _) => a.is_some(),
            };
            let Some((v, t)) = (if old_first { old.next() } else { new.next() }) else {
                break;
            };
            self.sorted.push(v);
            self.tags.push(t);
        }
    }

    /// The tags of the values in `range`, ascending.
    pub fn tags_in(&self, range: Range) -> Vec<u64> {
        let (from, to) = self.bounds(range);
        let mut tags = self.tags.get(from..to).unwrap_or_default().to_vec();
        tags.sort_unstable();
        tags
    }

    /// Where the values of `range` start and end in `sorted`.
    fn bounds(&self, range: Range) -> (usize, usize) {
        let from = self.sorted.partition_point(|&v| v < range.lo);
        (from, self.sorted.partition_point(|&v| v <= range.hi).max(from))
    }

    /// The finite values, ascending.
    pub fn values(&self) -> &[f64] {
        &self.sorted
    }

    /// How many finite values it holds.
    pub fn len(&self) -> usize {
        self.sorted.len()
    }

    /// Whether it holds no finite value.
    pub fn is_empty(&self) -> bool {
        self.sorted.is_empty()
    }

    /// Values left out: not finite, and finite but not above 0.
    pub fn skipped(&self) -> Skipped {
        Skipped {
            not_finite: self.not_finite,
            not_positive: self.sorted.partition_point(|&v| v <= 0.0) as u64,
        }
    }

    /// The value below which the fraction `q` of the values lie, interpolated linearly between neighbours (the
    /// definition of most statistics packages' default). None when it holds no value.
    pub fn percentile(&self, q: Fraction) -> Option<f64> {
        let last = self.sorted.len().checked_sub(1)?;
        let at = q.get() * last as f64;
        let below = at.floor() as usize;
        let lower = *self.sorted.get(below)?;
        let Some(&upper) = self.sorted.get(below + 1) else {
            return Some(lower);
        };
        Some(lower + (upper - lower) * (at - below as f64))
    }

    /// How many values lie in `range`.
    pub fn count_in(&self, range: Range) -> u64 {
        let (from, to) = self.bounds(range);
        (to - from) as u64
    }

    /// A power law fitted to the values in `range` by maximum likelihood. None when the range does not lie above 0 or
    /// holds fewer than 2 distinct values.
    pub fn fit(&self, range: Range) -> Option<PowerLaw> {
        PowerLaw::fit(&self.sorted, range)
    }

    /// The range of the values that have a place on `scale`: all on a linear one, those above 0 on a log one.
    pub fn extent(&self, scale: Scale) -> Option<Range> {
        let first = match scale {
            Scale::Linear => self.sorted.first(),
            Scale::Log => self.sorted.get(self.sorted.partition_point(|&v| v <= 0.0)),
        };
        Range::new(*first?, *self.sorted.last()?)
    }
}

/// A distribution's bins for one [Settings]: edges, counts and heights.
#[derive(Clone, Debug, PartialEq)]
pub struct Bins {
    edges: Vec<f64>,
    counts: Vec<u64>,
    heights: Vec<f64>,
    scale: Scale,
    placed: u64,
}

impl Bins {
    /// The bins of `d` by `settings`. None when no value has a place on the value scale.
    pub fn new(d: &Distribution, settings: &Settings) -> Option<Self> {
        let scale = settings.value_scale;
        let extent = d.extent(scale)?;
        let (lo, hi) = widen(extent, scale);
        let bins = settings.bins.min(BINS_MAX).get();
        let n = usize::from(bins);
        let edges: Vec<f64> = (0..=bins)
            .map(|i| {
                let t = f64::from(i) / f64::from(bins);
                match (i, scale) {
                    (0, _) => lo,
                    (i, _) if i == bins => hi,
                    (_, Scale::Linear) => lo + (hi - lo) * t,
                    (_, Scale::Log) => lo * (hi / lo).powf(t),
                }
            })
            .collect();
        let v = d.values();
        let below = |e: f64| v.partition_point(|&x| x < e);
        let first = below(lo);
        let end = v.partition_point(|&x| x <= hi);
        let mut counts = Vec::with_capacity(n);
        let mut from = first;
        for (i, &e) in edges.iter().enumerate().skip(1) {
            let to = if i == n { end } else { below(e) };
            counts.push(to.saturating_sub(from) as u64);
            from = to;
        }
        let placed = end.saturating_sub(first) as u64;
        let heights = match settings.measure {
            Measure::Counts => counts.iter().map(|&c| c as f64).collect(),
            Measure::Ccdf => {
                let mut left = placed;
                counts
                    .iter()
                    .map(|&c| {
                        let h = left as f64 / placed as f64;
                        left -= c;
                        h
                    })
                    .collect()
            }
        };
        Some(Self { edges, counts, heights, scale, placed })
    }

    /// The bins' edges, ascending, one more than the bins: bin `i` holds `edges[i] <= v < edges[i + 1]`, the last one
    /// its upper edge too.
    pub fn edges(&self) -> &[f64] {
        &self.edges
    }

    /// The values in each bin.
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// Each bar's height by the settings' measure: a count, or a fraction of the placed values.
    pub fn heights(&self) -> &[f64] {
        &self.heights
    }

    /// The scale the bins are spaced on.
    pub fn scale(&self) -> Scale {
        self.scale
    }

    /// The values that have a bin.
    pub fn placed(&self) -> u64 {
        self.placed
    }

    /// The bins a value range touches, with the range of values they hold: from the first's lower edge to the last's
    /// upper one, that edge left out unless it is the last bin's. None when it misses every bin.
    pub fn snap(&self, range: Range) -> Option<(std::ops::RangeInclusive<usize>, Range)> {
        let (first, last) = (*self.edges.first()?, *self.edges.last()?);
        if range.hi < first || range.lo > last {
            return None;
        }
        let bins = self.counts.len();
        let bin_of = |v: f64| self.edges.partition_point(|&e| e <= v).saturating_sub(1).min(bins - 1);
        let (a, b) = (bin_of(range.lo), bin_of(range.hi));
        // The last bin holds its upper edge; any other ends just below the next bin's lower one.
        let hi = if b + 1 == bins { last } else { self.edges.get(b + 1)?.next_down() };
        Some((a..=b, Range { lo: *self.edges.get(a)?, hi }))
    }
}

/// A range of values widened so its bins have a width: a point becomes a range around it.
fn widen(r: Range, scale: Scale) -> (f64, f64) {
    if r.hi > r.lo {
        return (r.lo, r.hi);
    }
    match scale {
        Scale::Linear if r.lo == 0.0 => (-0.5, 0.5),
        Scale::Linear => (r.lo - r.lo.abs() / 2.0, r.hi + r.hi.abs() / 2.0),
        Scale::Log => (r.lo / 2.0, r.hi * 2.0),
    }
}
