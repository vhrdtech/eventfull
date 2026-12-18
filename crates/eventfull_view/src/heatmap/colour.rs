//! A heat-map lane's levels and colours: the range of a grid's values from its statistics, in decibels for a power,
//! and the colour of each level along it.

/// Decibels a power level range spans at most below its top: a floor of zeros or of rounding noise doesn't stretch it.
pub const DB_SPAN_MAX: f64 = 120.0;

/// How values become levels: a power in decibels, levels in decibels as they are, or the values themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LevelScale {
    /// 10·log10 of the value: a power, never negative.
    #[default]
    Decibels,
    /// The value as it is, a level in decibels: a grid of levels, a spectrogram's compact form.
    Levels,
    /// The value as it is: a grid with values below zero.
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
        Self { scale: LevelScale::Decibels, lo: -DB_SPAN_MAX, hi: 0.0 }
    }
}

impl LevelRange {
    /// The range of a grid whose values run from `min` to `max`: in decibels where none is below zero, from the
    /// level of the maximum down to that of the minimum but at most [DB_SPAN_MAX]; else linear over them. None
    /// without a finite value.
    pub fn of_stats(min: f64, max: f64) -> Option<Self> {
        if !(min.is_finite() && max.is_finite()) || min > max {
            return None;
        }
        let (scale, lo, hi) = if min >= 0.0 {
            let hi = LevelScale::Decibels.level(max);
            // a grid of zeros has no level: the span below a level of 0 dB
            let hi = if hi.is_finite() { hi } else { 0.0 };
            let lo = LevelScale::Decibels.level(min);
            (
                LevelScale::Decibels,
                if lo.is_finite() {
                    lo.max(hi - DB_SPAN_MAX)
                } else {
                    hi - DB_SPAN_MAX
                },
                hi,
            )
        } else {
            (LevelScale::Linear, min, max)
        };
        // a grid of one value still spans a colour
        let lo = if lo < hi { lo } else { hi - 1.0 };
        Some(Self { scale, lo, hi })
    }

    /// The range of a grid of levels in decibels up to `max`: down to `floor` but at most [DB_SPAN_MAX], down the
    /// span from `max` without a finite floor. None without a finite maximum.
    pub fn of_levels(floor: f64, max: f64) -> Option<Self> {
        if !max.is_finite() {
            return None;
        }
        let lo = if floor.is_finite() {
            floor.max(max - DB_SPAN_MAX)
        } else {
            max - DB_SPAN_MAX
        };
        // a grid of one value still spans a colour
        let lo = if lo < max { lo } else { max - 1.0 };
        Some(Self { scale: LevelScale::Levels, lo, hi: max })
    }

    /// The range over `self` and `other`, in `self`'s scale: from the lower low end to the higher high end, a span of
    /// decibels at most [DB_SPAN_MAX] (TL-255).
    #[must_use]
    pub fn hull(self, other: Self) -> Self {
        let hi = self.hi.max(other.hi);
        let lo = self.lo.min(other.lo);
        let lo = match self.scale {
            LevelScale::Linear => lo,
            LevelScale::Decibels | LevelScale::Levels => lo.max(hi - DB_SPAN_MAX),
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

/// The colour map's anchors, evenly spaced from its low end to its high end: the magma map's (public domain, CC0),
/// dark to bright, its lightness rising throughout so a level reads the same in grey.
const ANCHORS: [[u8; 3]; 9] = [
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
const LIGHT_ANCHORS: [[u8; 3]; 9] = [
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

/// Which colours a heat map draws its levels with, their lightness changing one way throughout.
///
/// Its low end lies near the background it is drawn on, so a quiet stretch reads as background and a loud one stands
/// out. The theme picks one by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColourMap {
    /// The magma map, black through purple and orange to pale yellow: for a dark background.
    #[default]
    Magma,
    /// The RdPu map, white through pink to deep purple: for a light background.
    RedPurple,
}

impl ColourMap {
    /// The colour at `t` along the map, 0 its low end to 1 its high end, held to them; None for NaN: no colour.
    pub fn colour(self, t: f64) -> Option<[u8; 3]> {
        match self {
            Self::Magma => along(&ANCHORS, t),
            Self::RedPurple => along(&LIGHT_ANCHORS, t),
        }
    }
}

/// The colour at `t` along the map of `anchors`, 0 its low end to 1 its high end, held to them; None for NaN: no
/// colour.
///
/// # Panics
///
/// Only on a broken invariant of this function: `t` held to 0 to 1 picks an anchor below the last.
fn along(anchors: &[[u8; 3]; 9], t: f64) -> Option<[u8; 3]> {
    if t.is_nan() {
        return None;
    }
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

    #[test]
    fn a_power_range_spans_at_most_its_db_span() {
        let r = LevelRange::of_stats(1e-20, 1e-2).expect("a range");
        assert_eq!(r.scale, LevelScale::Decibels);
        assert!((r.hi - -20.0).abs() < 1e-9, "the top is the maximum's level: {}", r.hi);
        assert!((r.lo - (-20.0 - DB_SPAN_MAX)).abs() < 1e-9, "the floor is held: {}", r.lo);
        let r = LevelRange::of_stats(1e-6, 1e-2).expect("a range");
        assert!((r.lo - -60.0).abs() < 1e-9, "a minimum inside the span: {}", r.lo);
        let zeros = LevelRange::of_stats(0.0, 0.0).expect("a range");
        assert_eq!((zeros.lo, zeros.hi), (-DB_SPAN_MAX, 0.0));
    }

    #[test]
    fn a_level_range_spans_from_its_floor_to_its_maximum() {
        let r = LevelRange::of_levels(-95.0, -20.0).expect("a range");
        assert_eq!((r.scale, r.lo, r.hi), (LevelScale::Levels, -95.0, -20.0));
        assert_eq!(LevelRange::of_levels(-3276.8, -20.0).map(|r| r.lo), Some(-20.0 - DB_SPAN_MAX), "the span holds");
        assert_eq!(LevelRange::of_levels(f64::NEG_INFINITY, 0.0).map(|r| r.lo), Some(-DB_SPAN_MAX));
        assert_eq!(LevelRange::of_levels(-7.0, -7.0).map(|r| r.lo), Some(-8.0), "one value spans a colour");
        assert_eq!(LevelRange::of_levels(-7.0, f64::NAN), None);
        assert_eq!((LevelScale::Levels.level(-42.5), LevelScale::Levels.unit("")), (-42.5, "dB"));
    }

    #[test]
    fn values_below_zero_are_linear() {
        let r = LevelRange::of_stats(-2.0, 3.0).expect("a range");
        assert_eq!((r.scale, r.lo, r.hi), (LevelScale::Linear, -2.0, 3.0));
        assert_eq!(LevelRange::of_stats(5.0, 5.0).map(|r| r.lo), Some(10.0 * 5f64.log10() - 1.0));
        assert_eq!(LevelRange::of_stats(f64::NAN, 1.0), None);
    }

    /// A map's luma, three parts red, six green, one blue, at 21 points along it.
    fn greys(m: ColourMap) -> Vec<u32> {
        let grey = |c: [u8; 3]| u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2]);
        (0..=20).map(|k| grey(m.colour(f64::from(k) / 20.0).expect("a colour"))).collect()
    }

    #[test]
    fn the_map_runs_dark_to_bright() {
        let m = ColourMap::Magma;
        assert_eq!(m.colour(0.0), Some(ANCHORS[0]));
        assert_eq!(m.colour(1.0), Some(ANCHORS[8]));
        assert_eq!(m.colour(2.0), Some(ANCHORS[8]));
        assert_eq!(m.colour(f64::NAN), None);
        let greys = greys(m);
        assert!(greys.is_sorted(), "lightness rises: {greys:?}");
    }

    #[test]
    fn the_light_map_runs_from_near_white_to_dark() {
        let m = ColourMap::RedPurple;
        assert_eq!((m.colour(0.0), m.colour(1.0)), (Some(LIGHT_ANCHORS[0]), Some(LIGHT_ANCHORS[8])));
        assert_eq!(m.colour(f64::NAN), None);
        // a floor a tenth up the map still reads as the white it is drawn on
        let floor = m.colour(0.1).expect("a colour");
        assert!(floor.iter().all(|c| *c >= 215), "{floor:?}");
        let greys = greys(m);
        assert!(greys.iter().rev().is_sorted(), "lightness falls: {greys:?}");
    }
}
