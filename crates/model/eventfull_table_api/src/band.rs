//! What lies on an axis across: bands and marks, and numbers with their errors.

use shrink_wrap::prelude::*;

use crate::{ColumnAt, Region};

/// A band of a curve: a peak with its width.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Band<'i> {
    /// The column across it lies on.
    pub across: ColumnAt,
    /// The column it is a band of, in the same table.
    pub of: ColumnAt,
    /// Its name where it has one: `G`. Else empty.
    pub name: &'i str,
    /// Where its middle is, in the unit of the column across.
    pub place: Measure,
    /// Its full width at half its height, in the same unit.
    pub width: Measure,
    /// Its height in the unit of the column it is of.
    pub height: Measure,
    /// Its area, in the product of both units.
    pub area: Measure,
}

/// A number with its error.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Measure {
    /// The number, finite.
    pub value: f64,
    /// One standard deviation, not below 0. `None`: there is none, as for a number the person fixed.
    pub error: Option<f64>,
}

/// A point or a region on an axis across: a spike, a stretch without data.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Mark<'i> {
    /// The column across it lies on.
    pub across: ColumnAt,
    /// What it is, for a legend.
    pub name: &'i str,
    /// Where it is, in the unit of that column.
    pub at: MarkAt,
}

/// Where a mark is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum MarkAt {
    /// At a place.
    Point(f64),
    /// From a place to another.
    Region(Region),
}
