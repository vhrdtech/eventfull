//! The edges producer: where a series track crosses a level, or a bit changes, found and written as an events track of
//! a run of its own, each edge an instant with its direction and the part of a tick after it ([Edge]).
//!
//! - [Settings]: the level with its hysteresis, the direction, the channel, the span. A rerun with other settings is a
//!   new run.
//! - [Detector]: the arithmetic over one channel's values, no store.
//! - [Producer]: reads an input's sealed chunks through [eventfull_follow], live or after the recording, and writes
//!   the result's run through the store.
//!
//! An edge is known once the signal has gone from one side of the hysteresis band to the other. It lies where the
//! signal last crossed the level on the way, on the straight line between the two samples around it.

mod detector;
mod edge;
mod place;
mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] and [Edge] made from the source with every other crate's definition
// in-line, its SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record and its track name them
// and its file holds the bundle, so the file alone reads both back.
ww_api::source_bundle!();

pub use detector::{Crossing, Detector};
pub use edge::{EDGE_PATH, Edge, edge_type};
pub use producer::{PRODUCER, Producer};
pub use settings::{Direction, Level, Settings, SettingsError};
pub use track::{TRACK_KEY, events_def};

/// Why edges are refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges, or a level that does not go with the input's samples.
    Settings(SettingsError),
    /// The input is not a series the producer reads.
    Input(eventfull_follow::InputError),
    /// The input's samples are complex: they have no order, so nothing rises or falls.
    Complex,
    /// The result's record was not made.
    Record(eventfull_follow::RecordError),
    /// The store refused a read or a write.
    Store(eventfull_store::StoreError),
    /// An edge's item did not encode.
    Encode(shrink_wrap::Error),
    /// An edge past the input's ticks.
    Tick,
}

impl From<eventfull_store::StoreError> for Error {
    fn from(e: eventfull_store::StoreError) -> Self {
        Self::Store(e)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Settings(e) => write!(f, "settings: {e}"),
            Self::Input(e) => write!(f, "input: {e}"),
            Self::Complex => f.write_str("input: its samples are complex, and complex numbers do not rise or fall"),
            Self::Record(e) => write!(f, "record: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Encode(e) => write!(f, "an edge did not encode: {e:?}"),
            Self::Tick => f.write_str("an edge past the input's ticks"),
        }
    }
}

impl std::error::Error for Error {}
