//! What the producers over a series track share: the input's facts ([SeriesInput]), its sealed samples followed at
//! full scale ([Follower] into a [Sink]) and the record of the result's run ([record]). A producer over an events track
//! takes its input's facts ([EventsInput]) and the record too, and a host runs each through [EventsProducer].
//! A run carries the definition of every type its tracks name: [carry] passes on an input's, [carry_units] gives those
//! of the units a producer names itself.
//!
//! An events track's late items ([LateInput]) are part of the input: read in place where it is closed, else copied or counted.
//!
//! A producer reads only sealed chunks, through the reader its caller refreshes, at its own pace: a recording never
//! waits on it. Live, it lags by what [Progress::lag] says; after the recording it reads on to the end. Each stretch of
//! the input (a time grid, contiguous samples) restarts the sink, and so do samples lost inside a stretch.

mod definitions;
mod follower;
mod grid;
mod input;
mod late;
mod producer;
mod record;
mod values;

pub use definitions::{Units, carry, carry_units, db_unit, hz_unit, named_types, undefined_types};
pub use follower::{Follower, Progress, Sink, within};
pub use grid::leaf_shift;
pub use input::{EventsInput, InputError, SeriesInput};
pub use late::{InputReads, LateInput};
pub use producer::{Cause, EventsProducer};
pub use record::{COMMIT, ProducerCrate, RecordError, crate_version, record};
pub use values::{ValueBufs, pairs};

/// Bytes a result track's label given in a producer's settings holds at most.
pub const LABEL_LEN_MAX: usize = 64;

/// Whether `label` fits a result track's label given in a producer's settings: 1 to [LABEL_LEN_MAX] bytes.
pub fn label_in_range(label: &str) -> bool {
    (1..=LABEL_LEN_MAX).contains(&label.len())
}
