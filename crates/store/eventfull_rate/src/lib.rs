//! The rate producer: the items of an events track counted per time window, written as a series track of a run of its
//! own (AX-23).
//!
//! Any events track is an input: bursts (AX-21), decoded protocol frames, GPIO edges, log lines.
//!
//! - [SettingsOwned]: the window and the step between windows' starts, an optional [FilterOwned] on a numeric field of
//!   the items, an optional span of the input. A rerun with other settings is a new run.
//! - [Counter]: the windows' counts from item starts in order, per channel, no store.
//! - [Producer]: reads the input's sealed items through the reader its caller refreshes, live or after the recording,
//!   and writes the result's run through the store.
//!
//! Window `k` spans `[k * step, k * step + window)` of the input's clock from its tick 0, so the windows of two inputs
//! on one clock line up. Its sample, at its start, is the number of items starting in it that pass the filter: a
//! `u32`, items per window. Items are counted in buckets of the window and step's greatest common divisor, those of
//! one window held at a time.

mod counter;
mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] made from the source with every other crate's definition in-line, its
// SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record names them and its file holds the
// bundle, so the file alone reads the settings back.
ww_api::source_bundle!();

pub use counter::{CountError, CountSink, Counter, Counts};
pub use eventfull_field::{FieldError, Filter, FilterError, FilterOwned, PATH_SEGMENTS_MAX};
pub use eventfull_follow::{Cause, EventsProducer, InputError};
pub use producer::{PRODUCER, Producer};
pub use settings::{BUCKETS_MAX, Settings, SettingsError, SettingsOwned, Windows};
pub use track::{TRACK_KEY, series_def};

/// Why a rate is refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges, or a window or step that is no whole number of the input's ticks.
    Settings(SettingsError),
    /// The input is not an events track the producer reads.
    Input(InputError),
    /// The filter's field is not read from the input's items.
    Field(FieldError),
    /// The result's record was not made.
    Record(eventfull_follow::RecordError),
    /// The store refused a read or a write.
    Store(eventfull_store::StoreError),
    /// The input's items are out of order, or a window's count or tick out of range.
    Count(CountError),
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
            Self::Field(e) => write!(f, "filter: {e}"),
            Self::Record(e) => write!(f, "record: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Count(e) => write!(f, "count: {e}"),
        }
    }
}

impl std::error::Error for Error {}
