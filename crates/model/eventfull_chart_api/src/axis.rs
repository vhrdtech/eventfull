//! Axes and their scales.

use eventfull_table_api::Region;
use shrink_wrap::prelude::*;

/// An axis of a pane.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum AxisOf<'i> {
    /// Its own.
    Own(Axis<'i>),
    /// The same as in the pane before, moved and zoomed together.
    Before,
}

/// What an axis shows and how.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Axis<'i> {
    /// What it is of. Empty: no title.
    pub title: &'i str,
    /// The unit of its numbers: `Hz`, `V/√Hz`. Empty: none.
    pub unit: &'i str,
    /// Where a number lies.
    pub scale: Scale,
    /// What it shows.
    pub range: Shown,
    /// Whether it runs down, or to the left.
    pub reversed: bool,
    /// Another number for the same places: energy beside wavelength.
    pub second: Option<Second<'i>>,
    /// The names of the places 0, 1, 2 and on, with [Scale::Names]; none with another scale.
    pub names: RefVec<'i, &'i str>,
    /// Stretches that are drawn as a narrow band, in order and apart. Only with [Scale::Linear] and [Scale::Time].
    pub folds: RefVec<'i, Region>,
}

/// Where a number lies on its axis.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Scale {
    /// Equal steps are equally long.
    Linear,
    /// Equal ratios are equally long.
    Log,
    /// The numbers are decibels.
    Decibel(DecibelOf),
    /// The numbers are angles.
    Angle(AngleUnit),
    /// The numbers are seconds.
    Time(TimeOrigin),
    /// By the square root: counts.
    SquareRoot,
    /// By one over the number.
    Reciprocal,
    /// Shares from 0 to 1, by a distribution that is a straight line.
    Probability(Distribution),
    /// A name at each whole number.
    Names,
}

/// What decibels are of.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum DecibelOf {
    /// A level, without a second number.
    Level,
    /// A ratio of powers.
    Power,
    /// A ratio of amplitudes.
    Amplitude,
}

/// What angles are in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum AngleUnit {
    /// Degrees, 360 in a turn.
    Degrees,
    /// Radians.
    Radians,
    /// Turns.
    Turns,
}

/// Where seconds are counted from.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum TimeOrigin {
    /// A start: the axis has seconds, minutes and hours.
    Start,
    /// A moment: the axis has times of day and dates.
    Calendar {
        /// The moment of second 0, in seconds since 1970 in UTC.
        epoch: i64,
    },
}

/// A distribution that is a straight line on its scale.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Distribution {
    /// The normal distribution.
    Normal,
    /// The Weibull distribution.
    Weibull,
}

/// What an axis shows at first.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Shown {
    /// All that its layers reach.
    Fit,
    /// From one number to a higher one.
    Fixed(Region),
}

/// Another number for the same places.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Second<'i> {
    /// What it is of. Empty: no title.
    pub title: &'i str,
    /// Its unit. Empty: none.
    pub unit: &'i str,
    /// How it follows from the first.
    pub relation: Relation,
}

/// How a second number `w` follows from the first, `v`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Relation {
    /// `w = factor · v + plus`.
    Linear {
        /// Not 0.
        factor: f64,
        /// `w` where `v` is 0.
        plus: f64,
    },
    /// `w = over / (v + shift) + plus`.
    Reciprocal {
        /// Not 0.
        over: f64,
        /// What is added to `v`.
        shift: f64,
        /// What is added to the quotient.
        plus: f64,
    },
}
