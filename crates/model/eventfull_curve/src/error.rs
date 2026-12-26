//! Why a curve or a setting is refused, or a step can't answer.

use core::fmt;

/// Why a curve or a setting is refused, or a step can't answer.
///
/// Its text is for a person: `x does not rise at row 12`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum CurveError {
    /// x and y, or y and its noise, do not hold the same number of cells.
    Lengths {
        /// The cells of x.
        x: usize,
        /// The cells of the other.
        other: usize,
    },
    /// A cell that must be a finite number is not, in x, or infinite in y. A missing cell of y is NaN.
    NotFinite {
        /// The row, 0 the first.
        row: usize,
    },
    /// x is not greater than in the row before.
    NotRising {
        /// The row, 0 the first.
        row: usize,
    },
    /// A scan is over other places than the first.
    OtherPlaces {
        /// The scan, 0 the first.
        scan: usize,
        /// The first row that differs, 0 the first.
        row: usize,
    },
    /// More of something than the crate's named limit.
    TooMany {
        /// What there is too much of: `points`.
        what: &'static str,
        /// How many there are.
        has: usize,
        /// The most allowed.
        max: usize,
    },
    /// Too few points, bands or periods for the step.
    TooFew {
        /// What there is too little of: `points in the region`.
        what: &'static str,
        /// How many there are.
        has: usize,
        /// The least needed.
        needs: usize,
    },
    /// A setting outside its range.
    Setting {
        /// The setting's name: `stiffness`.
        name: &'static str,
        /// What was given.
        value: f64,
        /// What it must be: `more than 0`.
        must: &'static str,
    },
    /// The curve can't be divided by this: it is 0, negative or not finite.
    Divisor(f64),
    /// The equations of the step have no single answer: the points do not determine it.
    Undetermined(&'static str),
}

impl fmt::Display for CurveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lengths { x, other } => write!(f, "x has {x} cells, the other column {other}"),
            Self::NotFinite { row } => write!(f, "row {row} holds a number that is not finite"),
            Self::NotRising { row } => write!(f, "x does not rise at row {row}"),
            Self::OtherPlaces { scan, row } => write!(f, "scan {scan} has another x than scan 0 at row {row}"),
            Self::TooMany { what, has, max } => write!(f, "{has} {what}, at most {max} are taken"),
            Self::TooFew { what, has, needs } => write!(f, "{has} {what}, at least {needs} are needed"),
            Self::Setting { name, value, must } => write!(f, "{name} is {value}, it must be {must}"),
            Self::Divisor(value) => write!(f, "a curve can't be divided by {value}"),
            Self::Undetermined(what) => write!(f, "the points do not determine {what}"),
        }
    }
}

impl core::error::Error for CurveError {}

/// `value` where `ok`, else the setting refused.
pub(crate) fn setting(name: &'static str, value: f64, ok: bool, must: &'static str) -> Result<f64, CurveError> {
    if ok {
        Ok(value)
    } else {
        Err(CurveError::Setting { name, value, must })
    }
}

/// `value` where it is a number more than 0, else the setting refused.
pub(crate) fn positive(name: &'static str, value: f64) -> Result<f64, CurveError> {
    setting(name, value, value.is_finite() && value > 0.0, "more than 0")
}

/// `has` where it is at least `needs`, else the step refused.
pub(crate) fn at_least(what: &'static str, has: usize, needs: usize) -> Result<usize, CurveError> {
    if has < needs {
        Err(CurveError::TooFew { what, has, needs })
    } else {
        Ok(has)
    }
}

/// `has` where it is at most `max`, else the step refused.
pub(crate) fn at_most(what: &'static str, has: usize, max: usize) -> Result<usize, CurveError> {
    if has > max {
        Err(CurveError::TooMany { what, has, max })
    } else {
        Ok(has)
    }
}
