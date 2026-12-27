//! The numbers an item carries, by path (AX-2): what a histogram, a table column or a plot reads of an events track.

use crate::series::{DisplayUnit, LaneUnit};

/// A number an item carries: a field of its type, or one a registered decoder names.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberField {
    /// The field's names from the item down, joined by dots: `energy`, `header.length`. Empty for an item that is a
    /// number itself.
    pub path: String,
    /// Its unit, empty for a plain number.
    unit: LaneUnit,
}

impl NumberField {
    /// A number at `path` in `unit`.
    pub fn new(path: &str, unit: LaneUnit) -> Self {
        Self { path: path.to_owned(), unit }
    }

    /// A plain number at `path`, without a unit.
    pub fn plain(path: &str) -> Self {
        Self::new(path, LaneUnit::default())
    }

    /// A number at `path` in the unit `symbol`, of no known kind.
    pub fn with_unit(path: &str, symbol: &str) -> Self {
        Self::new(path, symbol.into())
    }

    /// The symbol of its unit, empty for a plain number.
    pub fn symbol(&self) -> &str {
        self.unit.symbol()
    }

    /// Its unit as a lane writes it.
    pub fn unit(&self) -> DisplayUnit<'_> {
        self.unit.display()
    }

    /// Its name for a person: the path, or "value" for an item that is a number itself.
    pub fn name(&self) -> &str {
        if self.path.is_empty() { "value" } else { &self.path }
    }
}
