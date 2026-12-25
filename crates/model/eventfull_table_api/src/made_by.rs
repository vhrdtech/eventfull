//! What made a table, so that it can be made again.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::{GroupValueOwned, ShapeOwned};
use shrink_wrap::prelude::*;

/// What made a table. The same input, module version and settings give the same table again.
///
/// The host writes it down from what it knows. A module is not asked, so none can name another.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct MadeBy<'i> {
    /// The module's id.
    pub module: &'i str,
    /// The module's version.
    pub version: &'i str,
    /// The id of the step or reader.
    pub entry: &'i str,
    /// Every settings group it was given, defaults included.
    pub settings: RefVec<'i, GroupValue<'i>>,
}

#[cfg(feature = "std")]
impl MadeByOwned {
    /// What a request for `entry` of the module of `shape`, with these `settings`, makes.
    pub fn new(shape: &ShapeOwned, entry: &str, settings: &[GroupValueOwned]) -> Self {
        Self {
            module: shape.module.clone(),
            version: shape.version.clone(),
            entry: entry.to_owned(),
            settings: settings.to_vec(),
        }
    }
}
