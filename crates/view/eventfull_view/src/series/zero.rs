//! Where zero lies in each lane of a series lane (TL-308): the place of its line, or the side of the lane's range it
//! is past.

use super::scale::ValueMap;

/// Where zero lies against a lane's value range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zero {
    /// In the range, its bounds included: the point across.
    At(f64),
    /// Under the range: past the lane's edge of low values.
    Under,
    /// Over the range: past the edge of high values.
    Over,
}

impl Zero {
    /// Where zero lies on `map`.
    pub(super) fn on(map: &ValueMap) -> Self {
        // zero lies at 0 as either scale spaces values
        let (lo, hi) = map.spaced_bounds();
        if lo > 0.0 {
            Self::Under
        } else if hi < 0.0 {
            Self::Over
        } else {
            Self::At(map.across(0.0))
        }
    }
}
