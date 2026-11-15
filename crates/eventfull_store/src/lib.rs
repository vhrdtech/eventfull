//! eventfull results on disk: a producer run written as a folder of ww_tape piece chains, read back and recovered.
//!
//! A result is a folder named by its [ResultId](eventfull_core::ResultId) ([layout]):
//!
//! ```text
//! <root>/<result id>/events/00000000.wwt    every event and span track of the result, a chain of tape pieces
//! <root>/<result id>/<track id>/00000000.wwt one series track
//! ```
//!
//! ww_tape owns every byte: this crate maps eventfull's model onto ww_tape's describe records, chunk blocks,
//! summary blocks and pieces ([describe], [write]) and reads it back through ww_tape's positional reader ([read]).
//! A piece being written is `<seq>.wwt.partial` until it is finished.

pub mod describe;
mod error;
pub mod layout;
pub mod read;
mod series;
pub mod write;

pub use describe::Described;
pub use error::{CodecError, ItemRule, Refused, StoreError};
pub use layout::ResultDir;
pub use read::{ChainReader, ChunkRef, Damage, EventItem, PieceAt, ReadMode, ResultReader, SampleRun};
pub use series::default_codec;
pub use write::{ResultFinished, ResultOptions, ResultWriter};
