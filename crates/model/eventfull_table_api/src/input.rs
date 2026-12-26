//! The tables that go into a module: which ones it takes, and those it gets.

use shrink_wrap::prelude::*;

use crate::{Column, Condition};
#[cfg(feature = "std")]
use crate::{ColumnOwned, ConditionOwned};

/// A table a step or a chart takes: the one it works on, a reference, a bare substrate.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct InputInfo<'i> {
    /// What it is, for the dialog that picks it.
    pub label: &'i str,
    /// The fewest tables of this kind: 0 where it works without.
    pub tables_min: u16,
    /// The most tables of this kind.
    pub tables_max: u16,
    /// The columns it needs of each such table. It gets no other.
    pub needs: RefVec<'i, Need<'i>>,
}

/// Columns that are needed of a table.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Need<'i> {
    /// What they are to it: `Across`, `Counts`.
    pub label: &'i str,
    /// What their cells must be.
    pub kind: KindNeeded,
    /// The role of the columns an app proposes. The person may pick others: a role is often missing or wrong.
    pub role: RoleNeeded,
    /// The fewest columns.
    pub columns_min: u16,
    /// The most columns.
    pub columns_max: u16,
}

/// What the cells of a needed column must be.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum KindNeeded {
    /// Numbers. They come as `F64`, whatever they are stored in.
    Number,
    /// Moments of the calendar.
    Date,
    /// Texts or choices.
    Text,
}

/// The role of the columns an app proposes for a need.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum RoleNeeded {
    /// Any.
    Any,
    /// What was set: the axis across.
    Independent,
    /// What was measured.
    Measured,
    /// How far another may be off.
    ErrorOf,
    /// Names of rows.
    Label,
}

/// A table that goes into a step or a chart.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Input<'i> {
    /// Which input it is: its place in the list of the step or the chart.
    pub input: u16,
    /// Its name.
    pub name: &'i str,
    /// The columns picked for the needs, those of the first need first. The table may have more.
    pub columns: RefVec<'i, InputColumn<'i>>,
    /// The conditions it was made under, all of them: one may matter, such as a laser's line.
    pub conditions: RefVec<'i, Condition<'i>>,
    /// How many rows come.
    pub rows: u64,
}

/// A column that goes in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct InputColumn<'i> {
    /// Which need it is for: its place in the input's list.
    pub need: u16,
    /// What it is. Numbers are always `F64`.
    pub column: Column<'i>,
}
