//! A heat-map lane's levels and colours: the range of a grid's values from its statistics, in decibels for a power,
//! and the colour of each level along it.

use exact_units::Fixed;
use exact_units::prefix::One;
use exact_units::units::Decibel;
use shrink_wrap::prelude::*;

/// Decibels a level range of a power or of levels spans at most below its top, where a lane sets it (TL-294): a floor of
/// rounding noise doesn't stretch it. A lane that sets none spans all its levels.
pub type LevelSpan = Fixed<Decibel, One, u8>;

/// Where a heat-map lane's levels start when its [LaneDef](crate::LaneDef) says so without a span (TL-294).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum LevelFloor {
    /// At the grid's lowest level.
    Lowest,
    /// At the average level of its quietest area.
    Quietest,
}

/// Which of its levels a heat-map lane of a power or of levels gives colours of their own (TL-294): a view's default
/// for its lanes, and what a lane's menu picks for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LevelsShown {
    /// Every level the grid holds, from its lowest: nothing is left out.
    #[default]
    All,
    /// From the average level of its quietest area up; what lies below it takes the lowest colour.
    Quietest,
    /// At most this far below its top; a quietest area louder than that starts it higher.
    Span(LevelSpan),
}

impl LevelsShown {
    /// The span it holds a range to, if it sets one.
    pub fn span(self) -> Option<LevelSpan> {
        match self {
            Self::Span(span) => Some(span),
            Self::All | Self::Quietest => None,
        }
    }
}

/// Decibels a range spans where its grid says no lowest level: one of zeros, or one without a cell.
pub const DB_SPAN_NO_FLOOR: f64 = 120.0;

/// The spans a lane's menu offers beside all levels (TL-294). 90 dB leaves out 16-bit sound's rounding noise, at −95 to
/// −100 dB below its loudest.
pub const LEVEL_SPANS: [LevelSpan; 4] = [LevelSpan::new(60), LevelSpan::new(80), LevelSpan::new(90), LevelSpan::new(120)];

/// The level a range up to `hi` starts at: `floor`, at most `span` below `hi` where one is set; without a finite floor
/// the span below `hi`, or [DB_SPAN_NO_FLOOR].
fn lowest(floor: f64, hi: f64, span: Option<LevelSpan>) -> f64 {
    let span = span.map(|s| f64::from(s.get()));
    if floor.is_finite() {
        span.map_or(floor, |s| floor.max(hi - s))
    } else {
        hi - span.unwrap_or(DB_SPAN_NO_FLOOR)
    }
}

/// The share of the greatest value, below zero or above, that a range off decibels spans at least (TL-368): 60 dB of an
/// amplitude. Values around a constant far from zero, -5 V to a rounding step, are no picture of their rounding.
const LINEAR_LEAST_SHARE: f64 = 1e-3;

/// How values become levels: a power in decibels, levels in decibels as they are, or the values themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LevelScale {
    /// 10·log10 of the value: a power, never negative.
    #[default]
    Decibels,
    /// The value as it is, a level in decibels: a grid of levels, a spectrogram's compact form.
    Levels,
    /// The value as it is: a grid with values below zero, or of counts.
    Linear,
}

impl LevelScale {
    /// The level of value `v`: NaN for a value that has none (NaN, or a negative power).
    pub fn level(self, v: f64) -> f64 {
        match self {
            Self::Decibels if v >= 0.0 => 10.0 * v.log10(),
            Self::Decibels => f64::NAN,
            Self::Levels | Self::Linear => v,
        }
    }

    /// The unit of its levels: "dB", or the grid's own.
    pub fn unit(self, own: &str) -> &str {
        match self {
            Self::Decibels | Self::Levels => "dB",
            Self::Linear => own,
        }
    }
}

/// The levels a lane's colours span, from the lowest colour to the highest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelRange {
    /// How the values become levels.
    pub scale: LevelScale,
    /// The level of the lowest colour.
    pub lo: f64,
    /// The level of the highest colour.
    pub hi: f64,
}

impl Default for LevelRange {
    fn default() -> Self {
        Self { scale: LevelScale::Decibels, lo: -DB_SPAN_NO_FLOOR, hi: 0.0 }
    }
}

impl LevelRange {
    /// The range of a grid whose values run from `min` to `max`: in decibels where none is below zero, from the
    /// level of the maximum down to that of the minimum but at most `span` where one is set; else linear over them.
    /// None without a finite value.
    pub fn of_stats(min: f64, max: f64, span: Option<LevelSpan>) -> Option<Self> {
        if !(min.is_finite() && max.is_finite()) || min > max {
            return None;
        }
        let (scale, lo, hi) = if min >= 0.0 {
            let hi = LevelScale::Decibels.level(max);
            // a grid of zeros has no level: the span below a level of 0 dB
            let hi = if hi.is_finite() { hi } else { 0.0 };
            (LevelScale::Decibels, lowest(LevelScale::Decibels.level(min), hi, span), hi)
        } else {
            (LevelScale::Linear, min, max)
        };
        // a grid of one value still spans a colour
        let lo = if lo < hi { lo } else { hi - 1.0 };
        Some(Self { scale, lo, hi })
    }

    /// The range of a grid of counts up to `max`: linear from none, a grid of no count up to 1. None without a finite
    /// maximum of at least 0.
    pub fn of_counts(max: f64) -> Option<Self> {
        if !(max.is_finite() && max >= 0.0) {
            return None;
        }
        Some(Self {
            scale: LevelScale::Linear,
            lo: 0.0,
            hi: if max > 0.0 { max } else { 1.0 },
        })
    }

    /// The range of a grid of levels in decibels up to `max`: down to `floor` but at most `span` where one is set;
    /// without a finite floor down the span from `max`, or [DB_SPAN_NO_FLOOR]. None without a finite maximum.
    pub fn of_levels(floor: f64, max: f64, span: Option<LevelSpan>) -> Option<Self> {
        if !max.is_finite() {
            return None;
        }
        let lo = lowest(floor, max, span);
        // a grid of one value still spans a colour
        let lo = if lo < max { lo } else { max - 1.0 };
        Some(Self { scale: LevelScale::Levels, lo, hi: max })
    }

    /// The range, at least so wide that its lowest levels stay dark (TL-368): in decibels up from its low end by `least`,
    /// or by `span` where that is narrower; off decibels around its middle by a thousandth of its greatest value.
    #[must_use]
    pub fn at_least(self, least: Option<LevelSpan>, span: Option<LevelSpan>) -> Self {
        if self.scale == LevelScale::Linear {
            let half = self.lo.abs().max(self.hi.abs()) * LINEAR_LEAST_SHARE / 2.0;
            let middle = f64::midpoint(self.lo, self.hi);
            return Self {
                lo: self.lo.min(middle - half),
                hi: self.hi.max(middle + half),
                ..self
            };
        }
        let least = least.map(|l| span.map_or(l, |s| l.min(s)));
        Self {
            hi: least.map_or(self.hi, |l| self.hi.max(self.lo + f64::from(l.get()))),
            ..self
        }
    }

    /// The range over `self` and `other`, in `self`'s scale: from the lower low end to the higher high end, at
    /// most `span` decibels where one is set (TL-255).
    #[must_use]
    pub fn hull(self, other: Self, span: Option<LevelSpan>) -> Self {
        let hi = self.hi.max(other.hi);
        let lo = self.lo.min(other.lo);
        let lo = match self.scale {
            LevelScale::Linear => lo,
            LevelScale::Decibels | LevelScale::Levels => lowest(lo, hi, span),
        };
        Self { scale: self.scale, lo, hi }
    }

    /// Where level `l` lies along the range, 0 at its low end to 1 at its high end, held to them; NaN for NaN.
    pub fn along(&self, l: f64) -> f64 {
        if l.is_nan() {
            f64::NAN
        } else {
            ((l - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
        }
    }
}

/// The magma map's anchors, evenly spaced from its low end to its high end (public domain, CC0): dark to bright, its
/// lightness rising throughout so a level reads the same in grey.
const MAGMA: [[u8; 3]; 9] = [
    [0, 0, 4],
    [28, 16, 68],
    [79, 18, 123],
    [129, 37, 129],
    [181, 54, 122],
    [229, 80, 100],
    [251, 135, 97],
    [254, 194, 135],
    [252, 253, 191],
];

/// The RdPu map's anchors, evenly spaced from its low end to its high end: white through pink and magenta to deep
/// purple, its lightness falling throughout (ColorBrewer, Cynthia Brewer, Apache-2.0).
const RED_PURPLE: [[u8; 3]; 9] = [
    [255, 247, 243],
    [253, 224, 221],
    [252, 197, 192],
    [250, 159, 181],
    [247, 104, 161],
    [221, 52, 151],
    [174, 1, 126],
    [122, 1, 119],
    [73, 0, 106],
];

/// The viridis map's anchors, evenly spaced (public domain, CC0): dark blue through teal and green to yellow.
const VIRIDIS: [[u8; 3]; 10] = [
    [68, 1, 84],
    [72, 40, 120],
    [62, 74, 137],
    [49, 104, 142],
    [38, 130, 142],
    [31, 158, 137],
    [53, 183, 121],
    [109, 205, 89],
    [180, 222, 44],
    [253, 231, 37],
];

/// The inferno map's anchors, evenly spaced (public domain, CC0): black through purple, red and orange to pale yellow.
const INFERNO: [[u8; 3]; 10] = [
    [0, 0, 4],
    [27, 12, 66],
    [75, 12, 107],
    [120, 28, 109],
    [165, 44, 96],
    [207, 68, 70],
    [237, 105, 37],
    [251, 154, 6],
    [247, 208, 60],
    [252, 255, 164],
];

/// The plasma map's anchors, evenly spaced (public domain, CC0): deep blue through purple and pink to yellow.
const PLASMA: [[u8; 3]; 10] = [
    [13, 8, 135],
    [71, 3, 159],
    [115, 1, 168],
    [156, 23, 158],
    [189, 55, 134],
    [216, 87, 107],
    [237, 121, 83],
    [250, 158, 59],
    [253, 201, 38],
    [240, 249, 33],
];

/// The cividis map's anchors, evenly spaced (public domain, CC0): dark blue through grey to yellow, read alike with
/// red-green colour blindness.
const CIVIDIS: [[u8; 3]; 10] = [
    [0, 32, 77],
    [0, 51, 111],
    [57, 72, 107],
    [87, 92, 109],
    [112, 113, 115],
    [138, 135, 121],
    [166, 157, 117],
    [196, 181, 108],
    [228, 207, 91],
    [255, 234, 70],
];

/// The grey map's anchors: black to white.
const GREY: [[u8; 3]; 2] = [[0, 0, 0], [255, 255, 255]];

/// Which colours a heat map draws its levels with, their lightness changing one way throughout, saved per lane
/// ([LaneDef::heat_map](crate::LaneDef::heat_map)).
///
/// The theme picks one whose low end lies near the background it is drawn on, so a quiet stretch reads as background
/// and a loud one stands out; a lane may take another.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum ColourMap {
    /// The magma map, black through purple and orange to pale yellow: for a dark background.
    #[default]
    Magma,
    /// The RdPu map, white through pink to deep purple: for a light background.
    RedPurple,
    /// The viridis map, dark blue through green to yellow.
    Viridis,
    /// The inferno map, black through red and orange to pale yellow.
    Inferno,
    /// The plasma map, deep blue through pink to yellow.
    Plasma,
    /// The cividis map, dark blue through grey to yellow, read alike with red-green colour blindness.
    Cividis,
    /// Black to white.
    Grey,
}

impl ColourMap {
    /// Every map, in the order a menu lists them.
    pub const ALL: [Self; 7] = [
        Self::Magma,
        Self::RedPurple,
        Self::Viridis,
        Self::Inferno,
        Self::Plasma,
        Self::Cividis,
        Self::Grey,
    ];

    /// The colour at `t` along the map, 0 its low end to 1 its high end, held to them; None for NaN: no colour. A map
    /// of a newer revision draws as [Self::Magma].
    pub fn colour(self, t: f64) -> Option<[u8; 3]> {
        along(self.anchors(), t)
    }

    /// Its name in a menu: "magma", "red-purple".
    pub fn name(self) -> &'static str {
        match self {
            Self::Magma | Self::Unknown(_) => "magma",
            Self::RedPurple => "red-purple",
            Self::Viridis => "viridis",
            Self::Inferno => "inferno",
            Self::Plasma => "plasma",
            Self::Cividis => "cividis",
            Self::Grey => "grey",
        }
    }

    /// What its colours run through, for a tooltip.
    pub fn about(self) -> &'static str {
        match self {
            Self::Magma | Self::Unknown(_) => "Black through purple and orange to pale yellow: quiet levels dark.",
            Self::RedPurple => "White through pink to deep purple: quiet levels light.",
            Self::Viridis => "Dark blue through teal and green to yellow: quiet levels dark.",
            Self::Inferno => "Black through purple, red and orange to pale yellow: quiet levels dark, more contrast than magma.",
            Self::Plasma => "Deep blue through purple and pink to yellow: no black, quiet levels still coloured.",
            Self::Cividis => "Dark blue through grey to yellow: read alike with red-green colour blindness.",
            Self::Grey => "Black to white: levels as lightness alone.",
        }
    }

    /// Its anchors, evenly spaced from its low end to its high end.
    fn anchors(self) -> &'static [[u8; 3]] {
        match self {
            Self::Magma | Self::Unknown(_) => &MAGMA,
            Self::RedPurple => &RED_PURPLE,
            Self::Viridis => &VIRIDIS,
            Self::Inferno => &INFERNO,
            Self::Plasma => &PLASMA,
            Self::Cividis => &CIVIDIS,
            Self::Grey => &GREY,
        }
    }
}

/// The colour at `t` along the map of `anchors`, at least two, 0 its low end to 1 its high end, held to them; None
/// for NaN: no colour.
///
/// # Panics
///
/// Only on a broken invariant of this function: `t` held to 0 to 1 picks an anchor below the last.
fn along(anchors: &[[u8; 3]], t: f64) -> Option<[u8; 3]> {
    if t.is_nan() {
        return None;
    }
    debug_assert!(anchors.len() >= 2, "a map has two anchors at least");
    let last = anchors.len() - 1;
    let x = t.clamp(0.0, 1.0) * last as f64;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "x is in 0 to the last anchor")]
    let i = (x.floor() as usize).min(last - 1);
    let f = x - i as f64;
    let (a, b) = anchors.iter().zip(anchors.iter().skip(1)).nth(i).expect("i is below the last anchor");
    let mut out = [0; 3];
    for ((o, lo), hi) in out.iter_mut().zip(a).zip(b) {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "between two bytes")]
        let v = (f64::from(*lo) + (f64::from(*hi) - f64::from(*lo)) * f).round() as u8;
        *o = v;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A span of 120 dB.
    const WIDE: Option<LevelSpan> = Some(LevelSpan::new(120));

    #[test]
    fn a_power_range_spans_at_most_its_db_span() {
        let r = LevelRange::of_stats(1e-20, 1e-2, WIDE).expect("a range");
        assert_eq!(r.scale, LevelScale::Decibels);
        assert!((r.hi - -20.0).abs() < 1e-9, "the top is the maximum's level: {}", r.hi);
        assert!((r.lo - (-20.0 - DB_SPAN_NO_FLOOR)).abs() < 1e-9, "the floor is held: {}", r.lo);
        let r = LevelRange::of_stats(1e-6, 1e-2, WIDE).expect("a range");
        assert!((r.lo - -60.0).abs() < 1e-9, "a minimum inside the span: {}", r.lo);
        let zeros = LevelRange::of_stats(0.0, 0.0, WIDE).expect("a range");
        assert_eq!((zeros.lo, zeros.hi), (-DB_SPAN_NO_FLOOR, 0.0));
    }

    /// A lane's span holds the range's bottom (TL-294): 90 dB leaves 16-bit rounding noise at −96 dB below a full-scale
    /// top out; a floor inside the span still starts the range.
    #[test]
    fn a_span_of_fewer_decibels_raises_the_bottom() {
        let noise = LevelRange::of_stats(10f64.powf(-9.6), 1.0, Some(LevelSpan::new(90))).expect("a range");
        assert!((noise.lo - -90.0).abs() < 1e-9, "the span holds: {}", noise.lo);
        let sixty = Some(LevelSpan::new(60));
        let bottom = |floor| LevelRange::of_levels(floor, 0.0, sixty).map(|r| r.lo);
        assert_eq!(
            (bottom(-96.0), bottom(-40.0)),
            (Some(-60.0), Some(-40.0)),
            "sixty below the top, or a floor inside it"
        );
    }

    /// Without a span the range starts at its floor however low (TL-294); only without a floor at a set span.
    #[test]
    fn a_range_without_a_span_reaches_its_floor() {
        let bottom = |floor| LevelRange::of_levels(floor, 0.0, None).map(|r| r.lo);
        assert_eq!(bottom(-250.0), Some(-250.0));
        assert_eq!(bottom(f64::INFINITY), Some(-DB_SPAN_NO_FLOOR), "no level known");
        let power = LevelRange::of_stats(1e-20, 1.0, None).expect("a range");
        assert!((power.lo - -200.0).abs() < 1e-9, "{}", power.lo);
    }

    #[test]
    fn a_level_range_spans_from_its_floor_to_its_maximum() {
        let r = LevelRange::of_levels(-95.0, -20.0, WIDE).expect("a range");
        assert_eq!((r.scale, r.lo, r.hi), (LevelScale::Levels, -95.0, -20.0));
        assert_eq!(
            LevelRange::of_levels(-3276.8, -20.0, WIDE).map(|r| r.lo),
            Some(-20.0 - DB_SPAN_NO_FLOOR),
            "the span holds"
        );
        assert_eq!(LevelRange::of_levels(f64::NEG_INFINITY, 0.0, WIDE).map(|r| r.lo), Some(-DB_SPAN_NO_FLOOR));
        assert_eq!(LevelRange::of_levels(-7.0, -7.0, WIDE).map(|r| r.lo), Some(-8.0), "one value spans a colour");
        assert_eq!(LevelRange::of_levels(-7.0, f64::NAN, WIDE), None);
        assert_eq!((LevelScale::Levels.level(-42.5), LevelScale::Levels.unit("")), (-42.5, "dB"));
    }

    #[test]
    fn values_below_zero_are_linear() {
        let r = LevelRange::of_stats(-2.0, 3.0, WIDE).expect("a range");
        assert_eq!((r.scale, r.lo, r.hi), (LevelScale::Linear, -2.0, 3.0));
        assert_eq!(LevelRange::of_stats(5.0, 5.0, WIDE).map(|r| r.lo), Some(10.0 * 5f64.log10() - 1.0));
        assert_eq!(LevelRange::of_stats(f64::NAN, 1.0, WIDE), None);
        let counts = LevelRange::of_counts(7.0).expect("a range");
        assert_eq!((counts.scale, counts.lo, counts.hi), (LevelScale::Linear, 0.0, 7.0));
        assert_eq!(LevelRange::of_counts(0.0).map(|r| (r.lo, r.hi)), Some((0.0, 1.0)), "no count spans a colour");
        assert_eq!(LevelRange::of_counts(-1.0), None);
    }

    /// Noise alone 13 dB wide goes up to 60 dB, its low end where it was (TL-368); a wider range, one the person narrowed
    /// and one without a least span stay; -5 V to a rounding step is one colour.
    #[test]
    fn a_narrow_range_goes_on_above_its_top() {
        let sixty = Some(LevelSpan::new(60));
        let noise = LevelRange::of_levels(-110.0, -97.0, WIDE).expect("a range");
        let of = |r: LevelRange| (r.lo, r.hi);
        assert_eq!(of(noise.at_least(sixty, WIDE)), (-110.0, -50.0));
        assert_eq!(of(noise.at_least(sixty, Some(LevelSpan::new(40)))), (-110.0, -70.0), "a narrower span set");
        assert_eq!(noise.at_least(None, WIDE), noise);
        let sound = LevelRange::of_levels(-110.0, -20.0, WIDE).expect("a range");
        assert_eq!(sound.at_least(sixty, WIDE), sound);
        let volts = LevelRange::of_stats(-5.000_001, -4.999_999, None).expect("a range").at_least(sixty, None);
        assert!((volts.lo - -5.0025).abs() < 1e-5 && (volts.hi - -4.9975).abs() < 1e-5, "{volts:?}");
        let swing = LevelRange::of_stats(-2.0, 3.0, None).expect("a range");
        assert_eq!(swing.at_least(sixty, None), swing);
    }

    /// A map's luma, three parts red, six green, one blue, at 21 points along it.
    fn greys(m: ColourMap) -> Vec<u32> {
        let grey = |c: [u8; 3]| u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2]);
        (0..=20).map(|k| grey(m.colour(f64::from(k) / 20.0).expect("a colour"))).collect()
    }

    #[test]
    fn the_map_runs_dark_to_bright() {
        let m = ColourMap::Magma;
        assert_eq!(m.colour(0.0), Some(MAGMA[0]));
        assert_eq!(m.colour(1.0), Some(MAGMA[8]));
        assert_eq!(m.colour(2.0), Some(MAGMA[8]));
        assert_eq!(m.colour(f64::NAN), None);
        let greys = greys(m);
        assert!(greys.is_sorted(), "lightness rises: {greys:?}");
    }

    #[test]
    fn the_light_map_runs_from_near_white_to_dark() {
        let m = ColourMap::RedPurple;
        assert_eq!((m.colour(0.0), m.colour(1.0)), (Some(RED_PURPLE[0]), Some(RED_PURPLE[8])));
        assert_eq!(m.colour(f64::NAN), None);
        // a floor a tenth up the map still reads as the white it is drawn on
        let floor = m.colour(0.1).expect("a colour");
        assert!(floor.iter().all(|c| *c >= 215), "{floor:?}");
        let greys = greys(m);
        assert!(greys.iter().rev().is_sorted(), "lightness falls: {greys:?}");
    }

    #[test]
    fn every_other_map_runs_dark_to_bright_end_to_end() {
        for m in [
            ColourMap::Viridis,
            ColourMap::Inferno,
            ColourMap::Plasma,
            ColourMap::Cividis,
            ColourMap::Grey,
        ] {
            let greys = greys(m);
            assert!(greys.is_sorted(), "{}: lightness rises: {greys:?}", m.name());
            assert_eq!(m.colour(f64::NAN), None, "{}", m.name());
        }
        assert_eq!(ColourMap::Grey.colour(0.5), Some([128, 128, 128]), "halfway is mid grey");
        assert_eq!(ColourMap::Viridis.colour(1.0), Some(VIRIDIS[9]), "the last anchor");
        let names: Vec<_> = ColourMap::ALL.iter().map(|m| m.name()).collect();
        assert_eq!(names, ["magma", "red-purple", "viridis", "inferno", "plasma", "cividis", "grey"]);
    }
}
