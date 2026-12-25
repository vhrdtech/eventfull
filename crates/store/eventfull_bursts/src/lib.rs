//! The burst detector: bursts of a series track (cracks, clicks, hits) found and written as an events track of a run
//! of its own, each burst a span with its peak, energy, rise time and spectral centroid ([eventfull_core::Burst]).
//!
//! - [Settings]: the envelope's and the background's time constants, the level and ratio criteria with their
//!   hysteresis, the minimum gap, the longest burst, the centroid's frames. A rerun with other settings is a new run.
//! - [Detector]: the arithmetic over one channel's values, no store.
//! - [Producer]: reads an input's sealed chunks through [eventfull_follow], live or after the recording, and writes
//!   the result's run through the store.
//!
//! The envelope is the short-term mean square of the channel, the background its long-term mean square. A burst
//! starts where every criterion set holds its `on`: the envelope's level over full scale (an energy threshold) and the
//! envelope over the background (the short-term to long-term average ratio). It ends where one falls under its `off`
//! and stays there for the minimum gap, so one crack is one burst.

mod detector;
mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] made from the source with every other crate's definition in-line, its
// SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record names them and its file holds the
// bundle, so the file alone reads the settings back.
ww_api::source_bundle!();

pub use detector::{Detector, Found, Value};
pub use producer::{PRODUCER, Producer};
pub use settings::{Db, FFT_MAX, Hysteresis, SampleRate, Settings, SettingsError};
pub use track::{TRACK_KEY, events_def};

/// Why bursts are refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges, or times out of range at the input's rate.
    Settings(SettingsError),
    /// The input's rate is no finite number of hertz.
    Rate(exact_units::OutOfRange<exact_units::units::Hertz, exact_units::prefix::One, f64, exact_units::Unbounded>),
    /// The input is not a series the producer reads.
    Input(eventfull_follow::InputError),
    /// The result's record was not made.
    Record(eventfull_follow::RecordError),
    /// The store refused a read or a write.
    Store(eventfull_store::StoreError),
    /// A burst's item did not encode.
    Encode(shrink_wrap::Error),
    /// A burst past the input's ticks.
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
            Self::Rate(e) => write!(f, "the input's rate: {e:?}"),
            Self::Input(e) => write!(f, "input: {e}"),
            Self::Record(e) => write!(f, "record: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Encode(e) => write!(f, "a burst did not encode: {e:?}"),
            Self::Tick => f.write_str("a burst past the input's ticks"),
        }
    }
}

impl std::error::Error for Error {}
