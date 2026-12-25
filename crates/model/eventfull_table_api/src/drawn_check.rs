//! Drawn settings against the axis they are used on.

use crate::breach::require;
use crate::{Breach, DRAWN_MAX, DrawnBandsOwned, DrawnPlacesOwned, DrawnRegionsOwned, Region, What, at_most};

impl DrawnPlacesOwned {
    /// Whether they can be used on an axis in `unit`.
    ///
    /// # Errors
    ///
    /// Too many, drawn on an axis in another unit, or not finite.
    pub fn check(&self, unit: &str) -> Result<(), Breach> {
        fits(What::Mark, self.places.len(), &self.unit, unit)?;
        require(self.places.iter().all(|place| place.is_finite()), Breach::Number(What::Mark))
    }
}

impl DrawnRegionsOwned {
    /// Whether they can be used on an axis in `unit`.
    ///
    /// # Errors
    ///
    /// Too many, drawn on an axis in another unit, not finite, or turned round.
    pub fn check(&self, unit: &str) -> Result<(), Breach> {
        fits(What::Mark, self.regions.len(), &self.unit, unit)?;
        require(self.regions.iter().all(|region| region.is_right()), Breach::Number(What::Mark))
    }

    /// Whether `place` lies in one of them. An end belongs to its region.
    pub fn hold(&self, place: f64) -> bool {
        self.regions.iter().any(|region| region.from <= place && place <= region.to)
    }
}

impl DrawnBandsOwned {
    /// Whether they can be used on an axis in `unit`.
    ///
    /// # Errors
    ///
    /// Too many, drawn on an axis in another unit, not finite, or without a width.
    pub fn check(&self, unit: &str) -> Result<(), Breach> {
        fits(What::Band, self.bands.len(), &self.unit, unit)?;
        let right = self.bands.iter().all(|band| {
            let height = band.height.is_none_or(f64::is_finite);
            band.place.is_finite() && band.width.is_finite() && band.width > 0.0 && height
        });
        require(right, Breach::Number(What::Band))
    }
}

impl Region {
    /// Whether both ends are finite and in order.
    pub const fn is_right(self) -> bool {
        self.from.is_finite() && self.to.is_finite() && self.from <= self.to
    }
}

/// None at all go with every axis: nobody has drawn yet.
fn fits(what: What, len: usize, drawn: &str, unit: &str) -> Result<(), Breach> {
    at_most(what, len, DRAWN_MAX)?;
    require(len == 0 || drawn == unit, Breach::Unfit(What::Unit))
}
