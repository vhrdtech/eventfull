//! The settings of a pipeline without any.

use eventfull_module_kit::Group;
use shrink_wrap::prelude::*;

/// The settings of a pipeline that has none.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, Default, PartialEq, Eq))]
pub struct NoSettings {}

impl Group for NoSettings {
    const ID: &'static str = "";
    const LABEL: &'static str = "";
    const MODEL: &'static [u8] = &[];
}
