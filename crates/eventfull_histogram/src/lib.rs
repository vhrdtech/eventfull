//! The field histogram producer: the items of an events track counted per bin of a numeric field and per time window,
//! written as a grid track of a run of its own (AX-34).
//!
//! A heat map of the result shows which values come how often over time: the IDs of CAN frames (`frame.id.Standard`),
//! the peaks of bursts (`peak`).
//!
//! - [SettingsOwned]: the window and the step between windows' starts, the field's path, the bins along it, an
//!   optional span of the input, the result's instance. A rerun with other settings is a new run.
//! - [Producer]: reads the input's sealed items through the reader its caller refreshes, live or after the recording,
//!   and writes the result's run through the store.
//!
//! The windows are a rate's ([eventfull_rate::Counter], a channel per bin): window `k` spans
//! `[k * step, k * step + window)` of the input's clock from its tick 0, so the windows of a rate and a histogram of
//! one input line up. An item whose field lies outside the bins is not counted ([Producer::outside]); one of an enum
//! variant the path does not name holds no such field and is not counted either; one whose payload does not decode is
//! counted apart ([Producer::unread]).

mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] made from the source with every other crate's definition in-line, its
// SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record names them and its file holds the
// bundle, so the file alone reads the settings back.
ww_api::source_bundle!();

pub use eventfull_field::{FieldError, PATH_SEGMENTS_MAX};
pub use eventfull_follow::{Cause, EventsProducer, InputError};
pub use eventfull_rate::CountError;
pub use producer::{PRODUCER, Producer};
pub use settings::{BINS_MAX, COUNTS_HELD_MAX, Settings, SettingsError, SettingsOwned, TILE_BINS_DEFAULT};
pub use track::{TRACK_KEY, grid_def};

/// Why a histogram is refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges, or a window or step that is no whole number of the input's ticks.
    Settings(SettingsError),
    /// The input is not an events track the producer reads.
    Input(InputError),
    /// The field is not read from the input's items.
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

impl From<CountError> for Error {
    fn from(e: CountError) -> Self {
        Self::Count(e)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Settings(e) => write!(f, "settings: {e}"),
            Self::Input(e) => write!(f, "input: {e}"),
            Self::Field(e) => write!(f, "field: {e}"),
            Self::Record(e) => write!(f, "record: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Count(e) => write!(f, "count: {e}"),
        }
    }
}

impl std::error::Error for Error {}
