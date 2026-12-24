//! Joins a block feed to a store: [StoreSource] sends tracks of its runs, [StoreSink] writes what a feed brings into a
//! run.
//!
//! The writer of a run never waits for a feed: a source looks at what the store holds, when the store says that
//! something changed, and keeps nothing in it.

mod define;
mod numbers;
mod reader;
mod sink;
mod source;
mod steps;

pub use numbers::{FEED_DIMENSION, FeedNumbers, Missing, StoredItem};
pub use reader::StoreReader;
pub use sink::{FeedEnd, SinkError, StoreSink};
pub use source::{SourceError, StoreSource, StoreTrack};
