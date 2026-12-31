//! What the app hands over to a source.

use shrink_wrap::prelude::*;

/// News of something that the app opened for a source.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct OpenedPart<'i> {
    /// Its place in [SourceInfo::opens](crate::SourceInfo::opens).
    pub opens: u16,
    /// What happened.
    pub news: Opened<'i>,
}

/// What happened to something that the app opened: first [Open](Self::Open), then bytes and losses, last [End](Self::End).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum Opened<'i> {
    /// It is open. Until here it may take long, such as for a password.
    Open,
    /// Its next bytes, 1 to [OPENED_BYTES_MAX](crate::OPENED_BYTES_MAX). They may be cut anywhere.
    Bytes(RefVec<'i, u8>),
    /// Something was lost before the next byte: the app or the system could not keep up.
    Lost {
        /// How many items of what is captured, such as packets. None where nobody counted them.
        items: Option<u64>,
    },
    /// It is over. Nothing follows.
    End {
        /// Why, where it did not end by itself, as a sentence.
        error: Option<&'i str>,
    },
}
