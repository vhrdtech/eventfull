//! eventfull results on disk: a producer run written as a folder of ww_tape piece chains, read back and recovered.
//!
//! A result is a folder named by its [ResultId](eventfull_core::ResultId) ([layout]):
//!
//! ```text
//! <root>/<result id>/events/00000000.wwt    the shared chain: every events track and every slow series
//! <root>/<result id>/<track id>/00000000.wwt one high-rate series track
//! ```
//!
//! ww_tape owns every byte: this crate maps eventfull's model onto ww_tape's describe records, chunk blocks,
//! summary blocks and pieces ([describe], [write](mod@write)) and reads it back through ww_tape's positional reader
//! ([read](mod@read)), opening piece files only while it reads them ([sources]).
//! A piece being written is `<seq>.wwt.partial` until it is finished.

mod chain;
pub mod describe;
mod error;
mod events;
pub mod follow;
pub mod gc;
pub mod holds;
pub mod journal;
pub mod layout;
pub mod live;
pub mod livelog;
pub mod notify;
pub mod pointers;
pub mod read;
mod series;
mod series_writer;
pub mod sources;
pub mod store;
pub mod write;

pub use describe::Described;
pub use error::{BlockWriteError, CodecError, ItemRule, Refused, ResultRefused, StoreError};
pub use events::EventsWriter;
pub use follow::ResultFollower;
pub use gc::{GcReport, Kept};
pub use holds::Hold;
pub use journal::JournalRead;
pub use layout::ResultDir;
pub use live::{ChunkCache, ChunkList, ChunkLoc, LiveResult, LiveTrack, OpenChunk, PieceLoc, ResultSnapshot, TrackSnapshot};
pub use livelog::{LiveClock, LiveLog, LogReader};
pub use pointers::Aborted;
pub use read::{ChainReader, ChunkRef, Damage, EventItem, ItemsRead, PieceAt, ReadMode, ResultReader, SampleRun, SamplesRead};
pub use series::default_codec;
pub use series_writer::SeriesWriter;
pub use sources::{OPEN_FILES_MAX, OpenFiles, PieceBytes, PieceFiles, PieceSources};
pub use store::{Change, FollowOthers, HeldResult, Store, StoreOptions, StoreRoots, StoreSnapshot, StoreWriter, Subscription};
pub use write::{ResultFinished, ResultOptions, ResultWriter, SeriesChain};
