//! What a module says while it works.

use exact_units::Ppm;
use shrink_wrap::prelude::*;

/// What a long call is doing now. It comes from the work itself, never from a thread beside it: a module that reports
/// nothing for the contract's limit of a call is taken as stuck and ended.
///
/// The host trusts none of it: it cuts a text at [REPORT_MAX](crate::REPORT_MAX), takes misleading characters out and
/// shows a few reports a second at most.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Report<'i> {
    /// What it is doing, as a few words: `Writing channel 3 of 12`.
    pub text: &'i str,
    /// How much of the whole call is done, where that is known.
    pub done: Option<Ppm<u32>>,
}
