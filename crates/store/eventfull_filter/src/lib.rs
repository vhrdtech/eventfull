//! The filter producer: the items of an events track whose field passes a filter, copied into an events track of a
//! run of its own (AX-33).
//!
//! Any events track whose items have a numeric field is an input: decoded protocol frames (`frame.id.Standard` of a
//! CAN frame), bursts (`peak`), log lines.
//!
//! - [SettingsOwned]: the [FilterOwned] on a numeric field of the items, an optional span of the input, the result's
//!   instance. A rerun with other settings is a new run.
//! - [Producer]: reads the input's sealed items through the reader its caller refreshes, live or after the recording,
//!   and writes those that pass through the store.
//!
//! - [Judge]: which items pass, without a run: what a lane is dimmed by (TL-387).
//!
//! An item passes when its field holds a number in the filter's range. An item of an enum variant the path does not
//! name holds no such field and does not pass; one whose payload does not decode is counted ([Producer::unread]). The
//! result's items keep the input's start, end, flags and payload, so its track has the input's item type and kind.

mod judge;
mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] made from the source with every other crate's definition in-line, its
// SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record names them and its file holds the
// bundle, so the file alone reads the settings back.
ww_api::source_bundle!();

pub use eventfull_field::{FieldError, Filter, FilterError, FilterOwned, PATH_SEGMENTS_MAX};
pub use eventfull_follow::{Cause, EventsProducer, InputError};
pub use judge::{Judge, STEP_ITEMS_MAX, Step};
pub use producer::{PRODUCER, Producer};
pub use settings::{Settings, SettingsError, SettingsOwned};
pub use track::{TRACK_KEY, events_def};

/// Why a filter is refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges.
    Settings(SettingsError),
    /// The input is not an events track the producer reads.
    Input(InputError),
    /// The filter's field is not read from the input's items.
    Field(FieldError),
    /// The result's record was not made.
    Record(eventfull_follow::RecordError),
    /// The result of a [Judge] took no more.
    Judge(eventfull_matches::JudgeError),
    /// The store refused a read or a write.
    Store(eventfull_store::StoreError),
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
            Self::Judge(e) => write!(f, "result: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
        }
    }
}

impl std::error::Error for Error {}
