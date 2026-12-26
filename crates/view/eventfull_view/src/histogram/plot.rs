//! A histogram's layout in a plot of a given size (AX-2): its bars, its axes and their ticks, the percentiles' lines
//! and the fitted law's curve, in points from the plot's upper left, and the value under a point.
//!
//! A frame lays out its bins, not its values: `O(bins + ticks + FIT_POINTS)`, whatever the track's length.

use super::{Bins, Distribution, Fraction, Measure, PowerLaw, Range, Scale, Settings};

/// The points the fitted law's curve is drawn with.
pub const FIT_POINTS: usize = 64;
/// The narrowest range of an axis, as a share of its greatest end: below it neighbouring numbers of an f64 stand apart.
const NARROWEST: f64 = 1e-12;
/// How close to both ends of the whole a range counts as all of it, in points.
const WHOLE_WITHIN_PX: f64 = 1e-3;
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

    /// The range that shows `share` of this one, the value `about_px` from the low end left where it is: 0.5 zooms in to
    /// half. None where the axis can't have it.
    pub fn scaled(&self, about_px: f64, share: f64) -> Option<Range> {
        let end = |px: f64| self.value(about_px + (px - about_px) * share);
        self.can_have(end(0.0), end(self.len_px))
    }

    /// The range that begins `by_px` from this one's low end, as long on the axis. None where the axis can't have it.
    pub fn moved(&self, by_px: f64) -> Option<Range> {
        self.can_have(self.value(by_px), self.value(self.len_px + by_px))
    }

    /// The range zoomed in by `zoom` about `about_px` and then moved by `by_px`, no further than the ends of `whole`.
    /// None for all of `whole`; this one's own range where the axis can't go there.
    pub fn turned(&self, (about_px, zoom, by_px): (f64, f64, f64), whole: Range) -> Option<Range> {
        let ends = |axis: &Self| Some((axis.px(whole.lo)?, axis.px(whole.hi)?));
        let zoomed = self.scaled(about_px, 1.0 / zoom).and_then(|r| {
            let within = Range { lo: r.lo.max(whole.lo), hi: r.hi.min(whole.hi) };
            Self::new(self.scale, within, self.len_px)
        });
        let axis = zoomed.unwrap_or(*self);
        let moved = ends(&axis).and_then(|(lo, hi)| axis.moved(by_px.max(lo.min(0.0)).min((hi - axis.len_px).max(0.0))));
        let range = moved.unwrap_or(axis.range);
        // the ends come through logarithms: a hair inside is all of it
        let shown = Self::new(self.scale, range, self.len_px).and_then(|axis| ends(&axis));
        let is_all = shown.is_some_and(|(lo, hi)| lo > -WHOLE_WITHIN_PX && hi < self.len_px + WHOLE_WITHIN_PX);
        (!is_all).then_some(range)
    }

    /// The range from `lo` to `hi` where they stand apart, above 0 on a log axis.
    fn can_have(&self, lo: f64, hi: f64) -> Option<Range> {
        let is_wide = hi - lo > lo.abs().max(hi.abs()) * NARROWEST;
        let is_placed = self.scale == Scale::Linear || lo > 0.0;
        ((hi - lo).is_finite() && is_wide && is_placed).then_some(Range { lo, hi })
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
        let whole = Range::new(*first, *last)?;
        let shown = settings.shown.and_then(|shown| Axis::new(bins.scale(), shown, size[0]));
        let x = shown.or_else(|| Axis::new(bins.scale(), whole, size[0]))?;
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
            .filter(|bar| bar.x.1 >= 0.0 && bar.x.0 <= size[0])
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
    let (a, b) = (a.max(0.0), b.min(x.len_px));
    if a >= b {
        return Vec::new();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(scale: Scale, lo: f64, hi: f64) -> Axis {
        Axis::new(scale, Range { lo, hi }, 100.0).expect("an axis")
    }

    fn close(range: Option<Range>, lo: f64, hi: f64) {
        let range = range.expect("a range");
        let is_close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1.0);
        assert!(is_close(range.lo, lo), "{range:?} begins at {lo}");
        assert!(is_close(range.hi, hi), "{range:?} ends at {hi}");
    }

    #[test]
    fn the_value_under_the_pointer_stays() {
        close(axis(Scale::Linear, 0.0, 10.0).scaled(20.0, 0.5), 1.0, 6.0);
        close(axis(Scale::Log, 1.0, 1e4).scaled(50.0, 0.5), 10.0, 1e3);
    }

    #[test]
    fn a_pan_keeps_the_span_and_a_log_axis_its_ratio() {
        close(axis(Scale::Linear, 0.0, 10.0).moved(25.0), 2.5, 12.5);
        close(axis(Scale::Log, 1.0, 1e4).moved(25.0), 10.0, 1e5);
    }

    #[test]
    fn a_range_no_axis_can_have_is_none() {
        assert_eq!(axis(Scale::Linear, 1.0, 1.000_000_000_01).scaled(50.0, 1e-3), None);
        assert_eq!(axis(Scale::Linear, -1e300, 1e300).scaled(50.0, 1e20), None);
        assert_eq!(axis(Scale::Log, 1e-300, 1e300).scaled(50.0, 1e20), None);
        assert_eq!(axis(Scale::Linear, 0.0, 1.0).moved(f64::NAN), None);
    }
}
