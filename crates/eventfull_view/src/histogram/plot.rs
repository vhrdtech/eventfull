//! A histogram's layout in a plot of a given size (AX-2): its bars, its axes and their ticks, the percentiles' lines
//! and the fitted law's curve, in points from the plot's upper left, and the value under a point.
//!
//! A frame lays out its bins, not its values: `O(bins + ticks + FIT_POINTS)`, whatever the track's length.

use super::{Bins, Distribution, Fraction, Measure, PowerLaw, Range, Scale, Settings};
use crate::series::LaneDigits;

/// The points the fitted law's curve is drawn with.
pub const FIT_POINTS: usize = 64;
/// The most ticks an axis gets.
pub const TICKS_MAX: usize = 12;
/// Room above the tallest bar, as a share of the height axis: a ratio on a log axis.
const HEAD_ROOM: f64 = 1.08;
const LOG_HEAD_ROOM: f64 = 1.6;

/// One axis of a plot: a range of values on a scale over a length in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    /// How values are placed.
    pub scale: Scale,
    /// The values at its ends, above 0 on a log scale.
    pub range: Range,
    /// Its length in points.
    pub len_px: f64,
}

impl Axis {
    /// The axis over `range` on `scale`, `len_px` long. None for a log axis not above 0 or a length not above 0.
    pub fn new(scale: Scale, range: Range, len_px: f64) -> Option<Self> {
        let ok = len_px > 0.0 && range.hi > range.lo && (scale == Scale::Linear || range.lo > 0.0);
        ok.then_some(Self { scale, range, len_px })
    }

    /// Where `v` lies, as a share of the axis from its low end; None where the scale has no place for it.
    pub fn share(&self, v: f64) -> Option<f64> {
        match self.scale {
            Scale::Linear => Some((v - self.range.lo) / (self.range.hi - self.range.lo)),
            Scale::Log => (v > 0.0).then(|| (v / self.range.lo).ln() / (self.range.hi / self.range.lo).ln()),
        }
    }

    /// Where `v` lies, in points from the axis' low end.
    pub fn px(&self, v: f64) -> Option<f64> {
        self.share(v).map(|s| s * self.len_px)
    }

    /// The value `px` points from the axis' low end.
    pub fn value(&self, px: f64) -> f64 {
        let s = px / self.len_px;
        match self.scale {
            Scale::Linear => self.range.lo + s * (self.range.hi - self.range.lo),
            Scale::Log => self.range.lo * (self.range.hi / self.range.lo).powf(s),
        }
    }

    /// Round values on the axis for its ticks, at most [TICKS_MAX]: steps of 1, 2 or 5 times a power of ten on a
    /// linear axis, powers of ten on a log one (every second or more where they are many).
    pub fn ticks(&self) -> Vec<f64> {
        let (lo, hi) = (self.range.lo, self.range.hi);
        match self.scale {
            Scale::Linear => {
                let raw = (hi - lo) / (TICKS_MAX as f64 / 2.0);
                let p = 10f64.powf(raw.log10().floor());
                let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * p).find(|s| *s >= raw).unwrap_or(10.0 * p);
                let first = (lo / step).ceil();
                (0..=TICKS_MAX)
                    .map(|k| (first + k as f64) * step)
                    .take_while(|v| *v <= hi * (1.0 + 1e-12) + f64::EPSILON)
                    .collect()
            }
            Scale::Log => {
                let (a, b) = (lo.log10().ceil() as i32, hi.log10().floor() as i32);
                let every = usize::try_from(b - a).unwrap_or(0) / TICKS_MAX + 1;
                (a..=b).step_by(every).map(|e| 10f64.powi(e)).collect()
            }
        }
    }

    /// [Self::ticks] with the text of each: on a linear axis all in one form, with as many decimals as the step between
    /// them needs; on a log one each as short as it is. Thousands stand apart.
    pub fn tick_texts(&self) -> Vec<(f64, String)> {
        let ticks = self.ticks();
        let step = match (self.scale, ticks.as_slice()) {
            (Scale::Linear, [a, b, ..]) => Some(b - a),
            _ => None,
        };
        let shared = step.map(|step| LaneDigits::of_span((self.range.lo, self.range.hi), Some(step), 1, "".into()));
        let text = |t: f64| shared.unwrap_or_else(|| LaneDigits::of_value(t, 1, "")).tick_shown(t, "".into()).to_string();
        ticks.into_iter().map(|t| (t, text(t))).collect()
    }
}

/// One bar of a plot, in points: along the value axis from the left, its top from the plot's top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// Its bin.
    pub bin: usize,
    /// Its left and right edges.
    pub x: (f64, f64),
    /// Its top; its foot is the plot's bottom.
    pub top: f64,
}

/// A percentile's line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Percentile {
    /// Which.
    pub q: Fraction,
    /// Its value.
    pub value: f64,
    /// Where its line is, from the left.
    pub x: f64,
}

/// A histogram laid out in a plot, in points from its upper left, y down.
#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    /// The value axis, left to right.
    pub x: Axis,
    /// The height axis, bottom to top.
    pub y: Axis,
    /// The bars with a height the axis shows: a bin of no height on a log axis has none.
    pub bars: Vec<Bar>,
    /// The percentiles of the settings, those the value axis shows.
    pub percentiles: Vec<Percentile>,
    /// The fitted law's curve as the bars would show it, over its range; empty without a fit.
    pub fit: Vec<[f64; 2]>,
}

impl Plot {
    /// Lays `bins` of `d` out in a plot of `size` points as `settings` say, with the curve of `fit` where given.
    /// None for a plot of no room or a height axis it cannot place: a log axis over heights all 0.
    pub fn new(d: &Distribution, bins: &Bins, settings: &Settings, fit: Option<&PowerLaw>, size: [f64; 2]) -> Option<Self> {
        let (first, last) = (bins.edges().first()?, bins.edges().last()?);
        let x = Axis::new(bins.scale(), Range::new(*first, *last)?, size[0])?;
        let y = Axis::new(settings.height_scale, height_range(bins, settings)?, size[1])?;
        let top = |h: f64| y.px(h).map(|p| size[1] - p);
        let bars = bins
            .edges()
            .windows(2)
            .zip(bins.heights())
            .enumerate()
            .filter_map(|(bin, (w, &h))| {
                let ([a, b], Some(top)) = (w, top(h).filter(|_| h > 0.0)) else {
                    return None;
                };
                Some(Bar { bin, x: (x.px(*a)?, x.px(*b)?), top })
            })
            .collect();
        let percentiles = settings
            .percentiles
            .iter()
            .filter_map(|&q| {
                let value = d.percentile(q)?;
                let px = x.px(value).filter(|p| (0.0..=size[0]).contains(p))?;
                Some(Percentile { q, value, x: px })
            })
            .collect();
        let fit = fit.map(|f| curve(d, bins, settings.measure, f, (&x, &top))).unwrap_or_default();
        Some(Self { x, y, bars, percentiles, fit })
    }

    /// The bin whose bar spans `px` points from the left, None off the bins.
    pub fn bin_at(&self, bins: &Bins, px: f64) -> Option<usize> {
        let v = self.x.value(px);
        let edges = bins.edges();
        if !(*edges.first()? <= v && v <= *edges.last()?) {
            return None;
        }
        let i = edges.partition_point(|&e| e <= v);
        Some(i.saturating_sub(1).min(bins.counts().len().saturating_sub(1)))
    }
}

/// The heights the height axis spans: from 0, or on a log axis from below the least height above 0, to above the
/// greatest.
fn height_range(bins: &Bins, settings: &Settings) -> Option<Range> {
    let max = match settings.measure {
        Measure::Counts => bins.heights().iter().copied().fold(0.0, f64::max),
        Measure::Ccdf => 1.0,
    };
    match settings.height_scale {
        Scale::Linear => Range::new(0.0, max.max(1.0) * HEAD_ROOM),
        Scale::Log => {
            let least = bins.heights().iter().copied().filter(|&h| h > 0.0).fold(f64::INFINITY, f64::min);
            (least.is_finite() && max > 0.0).then_some(())?;
            Range::new(least / LOG_HEAD_ROOM, max * LOG_HEAD_ROOM)
        }
    }
}

/// The curve of `fit` over its range as the bars show it, `FIT_POINTS` points evenly along the value axis: the count
/// it expects in a bin's width about each point, or its share of the values at or above each point.
fn curve(d: &Distribution, bins: &Bins, measure: Measure, fit: &PowerLaw, (x, top): (&Axis, &dyn Fn(f64) -> Option<f64>)) -> Vec<[f64; 2]> {
    let (Some(a), Some(b)) = (x.px(fit.range.lo), x.px(fit.range.hi)) else {
        return Vec::new();
    };
    let edges = bins.edges();
    let placed = bins.placed() as f64;
    let above = Range::new(fit.range.hi.next_up(), f64::MAX).map_or(0, |r| d.count_in(r)) as f64;
    let height = |v: f64| match (measure, bins.scale()) {
        (Measure::Counts, Scale::Linear) => {
            let w = edges.get(1).zip(edges.first()).map_or(0.0, |(e1, e0)| e1 - e0);
            fit.expected(v - w / 2.0, v + w / 2.0)
        }
        (Measure::Counts, Scale::Log) => {
            let r = edges.get(1).zip(edges.first()).map_or(1.0, |(e1, e0)| (e1 / e0).sqrt());
            fit.expected(v / r, v * r)
        }
        (Measure::Ccdf, _) => (above + fit.n as f64 * (1.0 - fit.cdf(v))) / placed,
    };
    (0..FIT_POINTS)
        .filter_map(|k| {
            let px = a + (b - a) * k as f64 / (FIT_POINTS - 1) as f64;
            let h = height(x.value(px));
            Some([px, top(h).filter(|_| h > 0.0)?])
        })
        .collect()
}
