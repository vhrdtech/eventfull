//! The spectrogram producer: the power spectra of a real or complex series track over time, written as a grid track
//! with one fixed axis, frequency in hertz (ww_tape's grids), that a heat-map lane draws.
//!
//! - [Settings]: FFT size, window, overlap, the time step, the tiles of bins, the engine, the cells' [Precision] and
//!   the space overviews. A rerun with other settings is a new run, its record naming them and the input read.
//! - [Engine]: the arithmetic of whole time steps over contiguous samples, no store; [ExactEngine] the one with the
//!   same bits everywhere ([eventfull_dsp::ShortTime]), [RustFftEngine] the faster one with SIMD, picked by
//!   [Settings::engine] ([EngineKind]).
//! - [Stepper]: keeps the samples as they come and hands its engine the time steps they make.
//! - [Threads]: what an engine computes its batches on, kept from batch to batch: a pool of its own or a
//!   [ThreadSource] the application shares.
//! - [Producer]: reads an input as its caller's reader holds it, live up to its writer's newest samples or after the
//!   recording, and writes the result's run ([reads()] says which tracks); it lags or backfills, never holding up the recording.
//!
//! A cell is a time step's power in one bin: a mean square at full scale 1 (an integer sample over its type's
//! largest magnitude), so a full-scale sine reads 1/2 summed over its bins. [Precision::Power] keeps it as an f32;
//! the level forms keep its level in dB as an i16 in steps of 0.01, 0.1 or 1 dB, some 2 to 4 times smaller.
//! The grid's summaries hold each tile's minimum, maximum and mean over time: zoomed out in time, the maximum is the
//! max-hold, and of a power grid the mean is the averaged power, a band's power the mean of a tile times its bins. Of
//! a level grid the mean is the mean level, below the averaged power's level by up to 2.5 dB on noise.

mod engine;
mod producer;
mod settings;
mod track;

pub use engine::{Engine, ExactEngine, RustFftEngine, Samples, Stepper, ThreadSource, Threads, ThreadsError, bins, engine_of};
pub use producer::{PRODUCER, Producer, Progress, reads};
pub use settings::{EngineKind, FFT_MAX, Precision, Settings, SettingsError, TILES_ACROSS_DEFAULT, WindowKind};
pub use track::{AXIS, FrequencyAxis, TRACK_KEY, db_unit, grid_def, hz_unit, level_of};

/// Why a spectrogram is refused or stopped.
#[derive(Debug)]
pub enum Error {
    /// Settings out of their ranges.
    Settings(SettingsError),
    /// The input is not a series the producer reads.
    Input(&'static str),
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
            Self::Input(why) => write!(f, "input: {why}"),
            Self::Store(e) => write!(f, "store: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// A part of an input sample as an f32 at full scale 1: an integer over its type's largest magnitude, a float as is.
pub trait Part: Copy {
    /// The value at full scale 1, rounded to the nearest f32.
    fn unit(self) -> f32;
}

impl Part for i8 {
    fn unit(self) -> f32 {
        f32::from(self) / 128.0
    }
}

impl Part for i16 {
    fn unit(self) -> f32 {
        f32::from(self) / 32_768.0
    }
}

impl Part for i32 {
    fn unit(self) -> f32 {
        // a 32-bit sample rounded to f32's 24 bits, as the doc says
        (f64::from(self) / 2_147_483_648.0) as f32
    }
}

impl Part for f32 {
    fn unit(self) -> f32 {
        self
    }
}

impl Part for f64 {
    fn unit(self) -> f32 {
        self as f32
    }
}
