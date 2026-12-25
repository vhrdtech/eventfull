//! The filter: a numeric field of a track's items by its path, and the range it passes in.

use shrink_wrap::prelude::*;

use crate::field::Reading;

/// Segments of a filter's field path at most.
pub const PATH_SEGMENTS_MAX: usize = 16;

/// A numeric field of a track's items and the range it passes in: a burst's peak above a level.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Filter<'i> {
    /// The field's path from the item's type, its names joined by dots: `peak`, `header.length`, `frame.id.Standard`
    /// (a variant of an enum, see [Field::new](crate::Field::new)). A field of a quantity type (`exact_units::Fixed`) is
    /// read in its unit without a prefix, a peak at full scale as a ratio.
    pub field: &'i str,
    /// An item passes only when its field is over this; None: no lower bound.
    pub above: Option<f64>,
    /// An item passes only when its field is under this; None: no upper bound.
    pub below: Option<f64>,
}

/// Why a filter is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterError {
    /// The filter has neither bound, a bound is not a finite number, or `below` is not over `above`.
    Bounds,
    /// The filter's path is empty, has an empty name or more than [PATH_SEGMENTS_MAX] names.
    Path,
}

impl core::fmt::Display for FilterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Bounds => "its bounds: none, not finite, or the upper not over the lower",
            Self::Path => "its field path: empty, an empty name or more than 16 names",
        })
    }
}

impl std::error::Error for FilterError {}

/// Whether `path` names 1 to [PATH_SEGMENTS_MAX] fields, none of them empty.
pub fn path_in_range(path: &str) -> bool {
    let names = path.split('.');
    names.clone().count() <= PATH_SEGMENTS_MAX && names.clone().all(|n| !n.is_empty())
}

impl FilterOwned {
    /// Refused when the bounds or the path are out of their ranges.
    pub fn check(&self) -> Result<(), FilterError> {
        let bounds = [self.above, self.below];
        if bounds.iter().all(Option::is_none) || bounds.iter().flatten().any(|b| !b.is_finite()) {
            return Err(FilterError::Bounds);
        }
        if let (Some(above), Some(below)) = (self.above, self.below)
            && below <= above
        {
            return Err(FilterError::Bounds);
        }
        if !path_in_range(&self.field) {
            return Err(FilterError::Path);
        }
        Ok(())
    }

    /// The names of the field's path, from the item's type.
    pub fn path(&self) -> core::str::Split<'_, char> {
        self.field.split('.')
    }

    /// Whether `value` is in the filter's range: over `above` and under `below`, each where set.
    pub fn passes(&self, value: f64) -> bool {
        self.above.is_none_or(|a| value > a) && self.below.is_none_or(|b| value < b)
    }

    /// Whether an item of `reading` passes: its field is a number in the range. An item without the field does not
    /// pass; None for one that did not read.
    pub fn passes_reading(&self, reading: Reading) -> Option<bool> {
        match reading {
            Reading::Number(x) => Some(self.passes(x)),
            Reading::Absent => Some(false),
            Reading::Unread => None,
        }
    }
}
