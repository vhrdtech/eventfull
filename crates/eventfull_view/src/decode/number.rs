//! The numbers an item carries, by path (AX-2): what a histogram, a table column or a plot reads of an events track.

use exact_units::DimOwned;

use crate::series::DisplayUnit;

/// A number an item carries: a field of its type, or one a registered decoder names.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberField {
    /// The field's names from the item down, joined by dots: `energy`, `header.length`. Empty for an item that is a
    /// number itself.
    pub path: String,
    /// The symbol of its unit, empty for a plain number.
    pub symbol: String,
    /// The kind of quantity its unit is of, where known: "g" of a mass is a gram.
    pub kind: Option<DimOwned>,
}

impl NumberField {
    /// A plain number at `path`, without a unit.
    pub fn plain(path: &str) -> Self {
        Self { path: path.to_owned(), symbol: String::new(), kind: None }
    }

    /// A number at `path` in the unit `symbol`.
    pub fn with_unit(path: &str, symbol: &str) -> Self {
        Self { path: path.to_owned(), symbol: symbol.to_owned(), kind: None }
    }

    /// Its unit as a lane writes it.
    pub fn unit(&self) -> DisplayUnit<'_> {
        DisplayUnit::new(&self.symbol, self.kind.as_ref().map(DimOwned::as_dim))
    }

    /// Its name for a person: the path, or "value" for an item that is a number itself.
    pub fn name(&self) -> &str {
        if self.path.is_empty() { "value" } else { &self.path }
    }
}
