//! Why a feed does not start.

use shrink_wrap::prelude::*;
use ww_tape::TrackNum;

/// Why a module refuses to attach.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum FeedError<'i> {
    /// It is asked to go on with an output it holds nothing of: it was started anew. The caller attaches again with a new
    /// run and no positions.
    UnknownRun,
    /// It is asked to go on past what it has sent of this track.
    Ahead(TrackNum),
    /// It takes fewer tracks.
    TooManyTracks {
        /// How many it takes.
        at_most: u32,
    },
    /// The request breaks the contract, and how.
    Bad(&'i str),
    /// It refuses, and why: a sentence for the person, at most [REASON_MAX](crate::REASON_MAX) bytes.
    Refused(&'i str),
}

impl core::fmt::Display for FeedError<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownRun => f.write_str("the module holds nothing of this output: it was started anew"),
            Self::Ahead(track) => write!(f, "track {}: asked to go on past what was sent", track.get()),
            Self::TooManyTracks { at_most } => write!(f, "too many tracks: the module takes {at_most}"),
            Self::Bad(how) => write!(f, "the request breaks the contract: {how}"),
            Self::Refused(why) => f.write_str(why),
            Self::Unknown(_) => f.write_str("the module refuses for a reason that this version does not know"),
        }
    }
}

impl core::error::Error for FeedError<'_> {}

#[cfg(feature = "std")]
impl FeedErrorOwned {
    /// The error with texts fit to be shown: each one line of at most [REASON_MAX](crate::REASON_MAX) bytes, without
    /// characters that mislead. For the caller, which trusts nothing a module says.
    #[must_use]
    pub fn shown(self) -> Self {
        let shown = |text| eventfull_module_api::one_line(text, crate::REASON_MAX);
        match self {
            Self::Bad(how) => Self::Bad(shown(how)),
            Self::Refused(why) => Self::Refused(shown(why)),
            other => other,
        }
    }
}
