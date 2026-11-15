//! Why writing or reading a result failed.

use std::path::PathBuf;

use eventfull_time::{ClockError, ClockKey};

/// Why writing or reading a result failed.
#[derive(Debug)]
pub enum StoreError {
    /// A file system call failed, on `path`, while doing `what`.
    Io {
        what: &'static str,
        path: PathBuf,
        error: std::io::Error,
    },
    /// The tape writer failed; the result takes no more items.
    Write(ww_tape::WriteError),
    /// Reading a tape piece failed.
    Read(Box<dyn std::error::Error + Send + Sync>),
    /// A block's records don't read.
    Block(ww_tape::BlockError),
    /// The describe set refused a record.
    Describe(ww_tape::DescribeError),
    /// A record doesn't encode or decode.
    Encode(shrink_wrap::Error),
    /// A chunk's times don't encode.
    Times(ww_tape::times::EncodeError),
    /// A chunk's times don't read.
    TimesRead(ww_tape::times::TimesError),
    /// A summary tree refused an item.
    Summary(ww_tape::SummaryError),
    /// A clock record names a clock `eventfull_time` refuses.
    Clock(ClockError),
    /// The call breaks a rule of the writer or reader.
    Refused(Refused),
}

/// A call the writer or reader refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The result's folder is there already.
    Exists,
    /// A clock with this key was added before.
    ClockTaken { key: ClockKey },
    /// No clock with this key was added.
    UnknownClock { key: ClockKey },
    /// No clock has this number.
    UnknownClockNumber { number: u32 },
    /// A map with an empty segment or one ww_tape can't hold.
    BadMap,
    /// Track number 0, or a number or identity already used.
    TrackNumberTaken { number: u32 },
    /// No events track has this number.
    UnknownTrack { number: u32 },
    /// The result holds no track with this id.
    UnknownTrackId { id: eventfull_core::TrackId },
    /// An item that breaks its track's rules: a start before the previous item's, an end before the start, a span on
    /// a track of instants, flags on a track without them.
    BadItem { track: u32, why: &'static str },
    /// More clocks, tracks or items than the format numbers.
    TooMany,
    /// A clock origin this reader doesn't know.
    UnknownOrigin,
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            StoreError::Io { what, path, error } => write!(f, "{what} {}: {error}", path.display()),
            StoreError::Write(e) => write!(f, "writing a tape piece: {e}"),
            StoreError::Read(e) => write!(f, "reading a tape piece: {e}"),
            StoreError::Block(e) => write!(f, "reading a block: {e:?}"),
            StoreError::Describe(e) => write!(f, "describe set: {e}"),
            StoreError::Encode(e) => write!(f, "encoding or decoding a record: {e:?}"),
            StoreError::Times(e) => write!(f, "encoding a chunk's times: {e}"),
            StoreError::TimesRead(e) => write!(f, "reading a chunk's times: {e}"),
            StoreError::Summary(e) => write!(f, "summary tree: {e:?}"),
            StoreError::Clock(e) => write!(f, "clock: {e}"),
            StoreError::Refused(r) => write!(f, "refused: {r:?}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io { error, .. } => Some(error),
            StoreError::Write(e) => Some(e),
            StoreError::Read(e) => Some(e.as_ref()),
            StoreError::Times(e) => Some(e),
            StoreError::TimesRead(e) => Some(e),
            StoreError::Clock(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ww_tape::WriteError> for StoreError {
    fn from(e: ww_tape::WriteError) -> Self {
        StoreError::Write(e)
    }
}

/// A file system error on `path` while doing `what`.
pub(crate) fn io(what: &'static str, path: &std::path::Path) -> impl FnOnce(std::io::Error) -> StoreError {
    let path = path.to_path_buf();
    move |error| StoreError::Io { what, path, error }
}
