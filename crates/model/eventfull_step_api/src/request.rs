//! What a host asks of a step.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
use eventfull_table_api::Input;
#[cfg(feature = "std")]
use eventfull_table_api::InputOwned;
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
