//! The app's side of steps and readers (DATA-9, DATA-10).
//!
//! A module of either contract, in the app or a program of its own, is called the same way, and none is trusted: each
//! answer is checked before anything of it is used, and what comes out has a limit.
//!
//! - [Stepper] runs a step: rows in by a [RowSource], rows out to a [RowSink].
//! - [Opening] and [Reading] read a file: bytes in by a [ByteSource], what the file holds, then the rows of the parts
//!   and the recordings that are wanted. Rows go to a [RowSink], recordings to a [RecordingSink], over one [FeedLink] for
//!   each module.
//!
//! The calls are async, as the contracts are. A module in the app computes inside the call, so block on them on a thread of
//! the job's own, never on the one that draws.
#![forbid(unsafe_code)]

mod error;
mod link;
mod read;
mod recordings;
mod room;
mod run;
mod storing;
mod turns;

pub use error::{OwnError, RunError};
pub use eventfull_reader_api::{BeginError, JobEnd, NoRecordings, NoWriter, RecordingSink};
pub use link::FeedLink;
pub use read::{Event, Opening, Reading, recognise};
pub use room::RESULT_BYTES_MAX;
pub use run::{RowSource, Stepper};
pub use turns::TURN;

use core::ops::ControlFlow;

use eventfull_table_api::BlockOwned;
use exact_units::Ppm;

/// How far a run got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Rows the module took, over all tables.
    pub rows_in: u64,
    /// Rows it gave.
    pub rows_out: u64,
    /// Items and samples it gave, over all recordings.
    pub items_out: u64,
    /// How much of its work is done, as the module last said it.
    pub done: Option<Ppm<u32>>,
}

/// What a run tells its progress to: it answers whether to go on.
pub type Pace<'a> = &'a dyn Fn(Progress) -> ControlFlow<()>;

/// Where the rows of a result go: checked blocks, table after table.
pub trait RowSink {
    /// Takes the next rows.
    ///
    /// # Errors
    ///
    /// Whatever keeps it from taking them. The run ends with it.
    fn block(&mut self, block: BlockOwned) -> Result<(), OwnError>;
}

impl<F: FnMut(BlockOwned) -> Result<(), OwnError>> RowSink for F {
    fn block(&mut self, block: BlockOwned) -> Result<(), OwnError> {
        self(block)
    }
}

/// Where the bytes of a file come from.
pub trait ByteSource {
    /// The `len` bytes at `at`, which lie within the size that was named.
    ///
    /// # Errors
    ///
    /// They were not read, such as of a file that got shorter meanwhile.
    fn bytes(&mut self, at: u64, len: u32) -> Result<Vec<u8>, OwnError>;
}

impl ByteSource for &[u8] {
    fn bytes(&mut self, at: u64, len: u32) -> Result<Vec<u8>, OwnError> {
        let from = usize::try_from(at)?;
        let end = from.checked_add(len as usize).ok_or("past the end of the file")?;
        Ok(self.get(from..end).ok_or("past the end of the file")?.to_vec())
    }
}
