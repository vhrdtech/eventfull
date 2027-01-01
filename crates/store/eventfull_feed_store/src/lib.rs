//! Joins a block feed to a store: [StoreSource] sends tracks of its runs, [StoreSink] writes what a feed brings into a
//! run.
//!
//! The writer of a run never waits for a feed: a source looks at what the store holds, when the store says that
//! something changed, and keeps nothing in it.

mod bank_sink;
mod banks;
mod define;
mod notes;
mod numbering;
mod numbers;
mod reader;
mod runs;
mod sink;
mod source;
mod steps;

pub use banks::LevelsRefused;
pub use numbers::{FEED_DIMENSION, FeedNumbers, Missing, StoredItem};
pub use reader::StoreReader;
pub use runs::{BeginRecording, BeginRun, OutputError, StoreOutput, StoreRecordings, StoreRuns, StoredRecording};
pub use sink::{
    ClockRefused, FeedEnd, ItemRefused, ListLimit, MODULE_CLOCKS_MAX, ORIGIN_ROWS_MAX, OUTPUT_BYTES_MAX, SinkError, StoreSink, TrackRefused,
};
pub use source::{SourceError, StoreSource, StoreTrack};
