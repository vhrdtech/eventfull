//! What the producers over a series track share: the input's facts ([SeriesInput]), its samples followed at
//! full scale ([Follower] into a [Sink]) and the record of the result's run ([record]). A producer over an events track
//! takes its input's facts ([EventsInput]) and the record too, and a host runs each through [EventsProducer].
//!
//! A producer reads what the reader its caller refreshes holds, at its own pace: a recording never waits on it. That
//! is the sealed chunks, and the samples a series' writer in this process still holds when the reader was given them. Live, it lags by what [Progress::lag] says; after the recording it reads on to the end. Each stretch of
//! the input (a time grid, contiguous samples) restarts the sink, and so do samples lost inside a stretch.

mod follower;
mod grid;
mod input;
mod producer;
mod record;

pub use follower::{Follower, Progress, Sink, within};
pub use grid::leaf_shift;
pub use input::{EventsInput, InputError, SeriesInput};
pub use producer::{Cause, EventsProducer};
pub use record::{RecordError, producer_crate, record};

/// Bytes a result track's label given in a producer's settings holds at most.
pub const LABEL_LEN_MAX: usize = 64;

/// Whether `label` fits a result track's label given in a producer's settings: 1 to [LABEL_LEN_MAX] bytes.
pub fn label_in_range(label: &str) -> bool {
    (1..=LABEL_LEN_MAX).contains(&label.len())
}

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
