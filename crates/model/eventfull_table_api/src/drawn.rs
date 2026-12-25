//! Settings a person draws in a plot: places, regions and bands on the axis across.
//!
//! A module's settings group has a field of one of these types. Each says in which unit its numbers are, so settings kept
//! for one table are never taken for another whose axis has another unit.

use shrink_wrap::prelude::*;

/// Places on the axis across, such as the knots of a baseline.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct DrawnPlaces<'i> {
    /// The unit of the axis they were drawn on, empty for none.
    pub unit: &'i str,
    /// The places, each finite.
    pub places: RefVec<'i, f64>,
}

/// Regions of the axis across, such as what a baseline leaves out.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct DrawnRegions<'i> {
    /// The unit of the axis they were drawn on, empty for none.
    pub unit: &'i str,
    /// The regions, in any order. They may overlap.
    pub regions: RefVec<'i, Region>,
}

/// Bands on the axis across, such as those a fit starts from.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct DrawnBands<'i> {
    /// The unit of the axis they were drawn on, empty for none.
    pub unit: &'i str,
    /// The bands.
    pub bands: RefVec<'i, DrawnBand>,
}

/// A stretch of an axis with both its ends.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct Region {
    /// The lower end.
    pub from: f64,
    /// The upper end, not below the lower one.
    pub to: f64,
}

/// A band as a person draws it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq))]
pub struct DrawnBand {
    /// Where its middle is.
    pub place: f64,
    /// Its full width at half its height, above 0.
    pub width: f64,
    /// Its height in the unit of the column it was drawn on. `None`: whoever uses it finds one.
    pub height: Option<f64>,
}
