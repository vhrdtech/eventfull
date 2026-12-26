//! Why a track is not read as the input of a chart.

use eventfull_core::TrackId;
use eventfull_field::FieldError;
use eventfull_follow::InputError;
use eventfull_store::StoreError;

/// Why a track is not read as the input of a chart.
#[derive(Debug)]
pub enum Error {
    /// The track is not one the read takes.
    Input(TrackId, InputError),
    /// A field the source names is not in the track's items.
    Field(String, FieldError),
    /// The store refused a read.
    Store(StoreError),
    /// No source is given, or more than [SOURCES_MAX](crate::SOURCES_MAX).
    Sources(usize),
    /// The track is on another clock than the first source's.
    OtherClock(TrackId),
    /// The items do not say whether they rise: only edges of one direction were asked for.
    NoDirection,
    /// The items are instants, and a load needs their length.
    NoLength,
    /// More partners or owners than this many.
    TooManyNames(usize),
}

impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Input(_, e) => write!(f, "input: {e}"),
            Self::Field(path, e) => write!(f, "field `{path}`: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Sources(got) => write!(f, "{got} tracks of messages, 1 to {} are read", crate::SOURCES_MAX),
            Self::OtherClock(_) => f.write_str("a track is on another clock than the first one"),
            Self::NoDirection => f.write_str("the items do not say whether they rise or fall"),
            Self::NoLength => f.write_str("the items are instants, and a load needs how long each takes"),
            Self::TooManyNames(max) => write!(f, "more than {max} partners or owners"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(_, e) => Some(e),
            Self::Field(_, e) => Some(e),
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}
