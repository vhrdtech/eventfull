//! Why an endpoint a backend lists is not the system's own sound card: [Remote], told beside it on [crate::Endpoint].

use core::fmt;

use shrink_wrap::prelude::*;

/// Why an endpoint is not the system's own sound card.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum Remote {
    /// Windows gives a Remote Desktop session its own Remote Audio device in place of the PC's own sound cards; a
    /// local or console session lists them.
    Session,
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session => write!(
                f,
                "this is a remote session: Windows gives it Remote Audio, not the PC's own sound cards; a local or \
                 console session lists them"
            ),
            Self::Unknown(_) => write!(f, "a reason of a newer wire revision than this build knows"),
        }
    }
}
