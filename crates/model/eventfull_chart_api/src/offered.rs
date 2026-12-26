//! What an app offers a module to draw from and to point at.

use eventfull_table_api::Stored;

use crate::On;

/// Everything outside of a drawing that it may name, by its place here. The default offers nothing and allows nothing.
///
/// Every place in a drawing counts in the lists it was read against. Each thing has a key, which the app chooses and a
/// module never sees: at a click the app offers what there is by then, in any order, and the thing is found by its key.
/// A key is never given to another thing. A table whose rows mean something
/// else is another table with a key of its own: one that was sorted anew, that lost a row before its last, or whose columns
/// stand in another order. So is a property with another unit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Offered<'a> {
    /// Tables whose columns and rows a drawing may use.
    pub tables: &'a [OfferedTable<'a>],
    /// The keys of the tracks of the timeline that a click may show.
    pub tracks: &'a [u64],
    /// The properties of devices that a click may set.
    pub properties: &'a [Property<'a>],
    /// Whether a person allowed this module to set properties from this chart. `false` unless somebody said so.
    pub may_set: bool,
    /// The panes of the app's chart, for an [Overlay](crate::Overlay).
    pub grounds: &'a [Ground<'a>],
}

/// A table an app offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferedTable<'a> {
    /// Its key.
    pub key: u64,
    /// Its rows, as many as it had when it was offered.
    pub rows: u32,
    /// Its columns. `None`: one that has no numbers.
    pub columns: &'a [Option<Stored>],
}

/// A property of a device, with what it takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Property<'a> {
    /// Its key.
    pub key: u64,
    /// Its unit.
    pub unit: &'a str,
    /// The least value.
    pub min: f64,
    /// The most.
    pub max: f64,
}

/// A pane of a chart that the app draws.
#[derive(Debug, Clone, PartialEq)]
pub struct Ground<'a> {
    /// Its plane, with its units and scales.
    pub on: On<'a>,
    /// Whether it has a scale of colours. Then a layer over it has none.
    pub has_colours: bool,
}
