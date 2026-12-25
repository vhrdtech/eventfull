//! What a host asks of a step.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
use eventfull_table_api::{Column, Condition};
#[cfg(feature = "std")]
use eventfull_table_api::{ColumnOwned, ConditionOwned};
use shrink_wrap::prelude::*;

/// A step to run: its tables and settings. Their rows follow in blocks.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Request<'i> {
    /// The id of the step.
    pub step: &'i str,
    /// The tables, those of the step's first input first.
    pub tables: RefVec<'i, Input<'i>>,
    /// The values of every settings group the step names, each once.
    pub settings: RefVec<'i, GroupValue<'i>>,
}

/// A table that goes in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Input<'i> {
    /// Which input of the step it is: its place in the step's list.
    pub input: u16,
    /// Its name.
    pub name: &'i str,
    /// The columns picked for the step's needs, those of the first need first. The table may have more.
    pub columns: RefVec<'i, InputColumn<'i>>,
    /// The conditions it was made under, all of them: a step may need one, such as a laser's line.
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
