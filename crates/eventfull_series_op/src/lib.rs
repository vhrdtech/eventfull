//! The series operator: a series track made from series tracks, as a run of its own (AX-35).
//!
//! Its first operation, [Op::Channel], takes one channel of a series of several: a sound's left channel, one value of
//! an ADC's or a CSV import's N. The samples are copied in their own type, whatever it is (integers of any width and
//! sign, floats, bits, an offset zero), so the result reads as the input's channel did.
//!
//! - [SettingsOwned]: the [Op], an optional span of the input, the result's instance and label. A rerun with other
//!   settings is a new run.
//! - [Producer]: reads the inputs' samples through the readers its caller refreshes, live or after the recording, and
//!   writes the result through the store. A reader given its writer's open frames
//!   ([Store::refresh_held](eventfull_store::Store::refresh_held)) has them read before they seal.
//!
//! The input's stretches carry over: a gap or a restart starts a stretch of the result at the same tick, a scale
//! change changes the result's scale, and samples lost inside a stretch start a new one after them. A result's stretch
//! starts on the tick of its first sample; with a period of whole ticks, or from the first sample of an input stretch,
//! every tick is the input's. Else a span or a loss that starts a stretch mid-grid rounds the result's ticks to within
//! one tick of the input's.
//!
//! An operation over several tracks takes a list of inputs: [Producer::begin] and [Producer::catch_up] take one
//! input and reader per track, and [Op::inputs] says how many an operation takes. Sum and product of tracks join as
//! variants of [Op] over two or more inputs on one clock and period, their samples walked in step.

mod input;
mod op;
mod producer;
mod settings;
mod track;

// SOURCE_BUNDLE, the API bundle of [Settings] made from the source with every other crate's definition in-line, its
// SOURCE_API_HASH and the wire version it declares (SOURCE_WIRE): a run's record names them and its file holds the
// bundle, so the file alone reads the settings back.
ww_api::source_bundle!();

pub use eventfull_follow::{InputError, Progress};
pub use input::Source;
pub use op::Op;
pub use producer::{PRODUCER, Producer};
pub use settings::{Settings, SettingsError, SettingsOwned};
pub use track::{TRACK_KEY, series_def};

/// Why a series operation is refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges.
    Settings(SettingsError),
    /// Another number of inputs than the operation takes.
    Inputs {
        /// The inputs the operation takes.
        takes: usize,
        /// The inputs given.
        given: usize,
    },
    /// An input is not a series the operation reads.
    Input(InputError),
    /// An input sample's tick does not fit 64 bits.
    Tick {
        /// The input sample.
        sample: u64,
    },
    /// The result's record was not made.
    Record(eventfull_follow::RecordError),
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
            Self::Inputs { takes, given } => write!(f, "the operation takes {takes} inputs, {given} given"),
            Self::Input(e) => write!(f, "input: {e}"),
            Self::Tick { sample } => write!(f, "input sample {sample}'s tick past 64 bits"),
            Self::Record(e) => write!(f, "record: {e}"),
            Self::Store(e) => write!(f, "store: {e}"),
        }
    }
}

impl std::error::Error for Error {}
