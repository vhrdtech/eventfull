//! What the card at a mark says, and what a click on a mark does.

use shrink_wrap::prelude::*;

use crate::Data;

/// One line of the card at a mark.
///
/// Each layer has its own; a value belongs to each row of its mark. Bars have a row each, cells one for each cell in the
/// order of their values. A region, a rule and contours are one row each.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Field<'i> {
    /// What it is.
    pub name: &'i str,
    /// Its value for each row.
    pub values: FieldValues<'i>,
}

/// The values of a card's line.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum FieldValues<'i> {
    /// Numbers with a unit. The app writes them. NaN: there is none.
    Number {
        /// The unit. Empty: none.
        unit: &'i str,
        /// The numbers.
        values: Data,
    },
    /// One of some texts.
    Text {
        /// The texts.
        texts: RefVec<'i, &'i str>,
        /// The place of each row's text among them.
        which: Data,
    },
}

/// What a click on a mark does. All of it is a place in what the app offered, never a name, an address or a command.
///
/// A click shows, selects, filters or copies. [Click::Set] is refused unless a person allowed it for this chart and this
/// module, and the app asks again at the click.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Click<'i> {
    /// Shows a track of the timeline.
    Show {
        /// Which one.
        track: Track,
        /// The tick each row is of, on the track's own clock. `None`: the track as it stands.
        at: Option<Data>,
    },
    /// Selects a row of an offered table.
    Select {
        /// The table.
        table: u16,
        /// Which row of it each mark is of.
        rows: Data,
    },
    /// Filters an offered table to a stretch of one of its columns.
    Filter {
        /// The table.
        table: u16,
        /// The column of numbers.
        column: u16,
        /// The lower end for each mark.
        from: Data,
        /// The upper end, not below the lower one. NaN in either: a click does nothing.
        to: Data,
    },
    /// Copies the value of a line of the layer's card.
    Copy {
        /// Its place in [Layer::card](crate::Layer::card).
        field: u16,
    },
    /// Sets one property of one device, both named by the app. Only where [Offered::may_set](crate::Offered::may_set), and
    /// never in an [Overlay](crate::Overlay).
    Set {
        /// The property, as the app offered it.
        property: u16,
        /// The unit the values are in, which must be that of the property.
        unit: &'i str,
        /// The value for each mark, within the bounds of the property.
        values: Data,
    },
}

/// A track of the timeline, by its place among those the app offered.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Track {
    /// The same for all rows.
    Same(u32),
    /// Each row its own.
    Each(Data),
}

/// What a click on one mark does, with every place looked up. The app does it, and says so before.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Deed {
    /// Shows a track.
    Show {
        /// Its key.
        track: u64,
        /// The tick on its clock; `None`: as it stands.
        at: Option<i64>,
    },
    /// Selects a row.
    Select {
        /// The table's key.
        table: u64,
        /// The row.
        row: u32,
    },
    /// Filters a table.
    Filter {
        /// The table's key.
        table: u64,
        /// The column.
        column: u16,
        /// From where to where.
        within: eventfull_table_api::Region,
    },
    /// Copies a line of the card.
    Copy {
        /// Its place in the card.
        field: u16,
    },
    /// Sets a property.
    Set {
        /// Its key.
        property: u64,
        /// The value, in the unit of the property and within its bounds.
        value: f64,
    },
}

/// The card at a mark: what the module says about it, and what a click will do.
///
/// The lines are a module's words. The app writes the click itself, from [Card::click], where no line of the module can
/// stand: a line may say anything.
#[cfg(feature = "std")]
#[derive(Debug, Clone, PartialEq)]
pub struct Card<'a> {
    /// The lines of the module.
    pub lines: Vec<Reading<'a>>,
    /// What a click does now; `Ok(None)`: nothing. An error is shown too: the click does nothing for that reason.
    pub click: Result<Option<Deed>, crate::Why>,
}

/// One line of a card with its value.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Reading<'a> {
    /// A number.
    Number {
        /// What it is.
        name: &'a str,
        /// The unit.
        unit: &'a str,
        /// The number; NaN: there is none.
        value: f64,
    },
    /// A text.
    Text {
        /// What it is.
        name: &'a str,
        /// The text.
        text: &'a str,
    },
}
