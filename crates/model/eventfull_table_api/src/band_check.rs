//! Whether bands and marks can be shown.

use crate::{BandOwned, Breach, ColumnAt, MarkAt, MarkOwned, Measure, NAME_MAX, Tally, What, require};

impl BandOwned {
    /// Whether it can be shown. `is_number` says whether a column of numbers is at a place.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, tally: &mut Tally, is_number: impl Fn(ColumnAt) -> bool) -> Result<(), Breach> {
        if !self.name.is_empty() {
            tally.text(What::Band, &self.name, NAME_MAX)?;
        }
        let there = is_number(self.across) && is_number(self.of) && self.across.table == self.of.table;
        require(there, Breach::NoPlace(What::Band))?;
        let right = [self.place, self.width, self.height, self.area].into_iter().all(Measure::is_right);
        require(right && self.width.value >= 0.0, Breach::Number(What::Band))
    }
}

impl MarkOwned {
    /// Whether it can be shown. `is_number` says whether a column of numbers is at a place.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with it.
    pub fn check(&self, tally: &mut Tally, is_number: impl Fn(ColumnAt) -> bool) -> Result<(), Breach> {
        tally.text(What::Mark, &self.name, NAME_MAX)?;
        require(is_number(self.across), Breach::NoPlace(What::Mark))?;
        let right = match self.at {
            MarkAt::Point(place) => place.is_finite(),
            MarkAt::Region(region) => region.is_right(),
            MarkAt::Unknown(_) => return Err(Breach::Newer(What::Mark)),
        };
        require(right, Breach::Number(What::Mark))
    }
}

impl Measure {
    /// Whether both numbers are finite and the error is not below 0.
    pub fn is_right(self) -> bool {
        self.value.is_finite() && self.error.is_none_or(|error| error.is_finite() && error >= 0.0)
    }
}
