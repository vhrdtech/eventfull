//! The definitions of the types that a contract with a feed names.

use shrink_wrap::prelude::*;

/// The definitions of types: a `ww_self` bundle and its hash.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Bundle<'i> {
    /// The hash, as a [TypeRef](ww_tape::TypeRef) names it.
    pub hash: RefVec<'i, u8>,
    /// The bundle.
    pub bytes: RefVec<'i, u8>,
}
