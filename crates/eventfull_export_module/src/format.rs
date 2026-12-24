//! What an author writes: a format and its writer.

use core::fmt::Display;

use eventfull_export_api::{BlockOwned, ExportErrorOwned, FormatInfoOwned, LossOwned, Place, RequestOwned, VerdictOwned};

use crate::Files;

/// A result with the contract's error.
pub type Result<T> = core::result::Result<T, ExportErrorOwned>;

/// A file format.
pub trait Format: Send + Sync + 'static {
    /// What it is and which tracks it takes. The same answer each time.
    fn info(&self) -> FormatInfoOwned;

    /// What the files would not keep, and which files there are.
    ///
    /// The kit has checked the request: every track is of a kind [info](Format::info) takes, and no more than it takes.
    ///
    /// # Errors
    ///
    /// Why the format does not take this, or which setting it cannot use.
    fn check(&self, request: &RequestOwned) -> Result<VerdictOwned>;

    /// Starts to write a request that [check](Format::check) has just taken, into the files it named.
    ///
    /// # Errors
    ///
    /// Whatever stops it.
    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>>;
}

/// An export being written. Dropped before its end, it leaves nothing behind.
pub trait Writer: Send {
    /// Writes the next block. The kit has checked it: it is of its track's shape, tracks come in the request's order, and
    /// no more rows come than the request said.
    ///
    /// # Errors
    ///
    /// Whatever stops it. The export has ended then.
    fn block(&mut self, block: BlockOwned) -> Result<()>;

    /// Writes the end, or the next part of a long one: it is called again until it gives [End::Done].
    ///
    /// # Errors
    ///
    /// Whatever stops it. The export has ended then.
    fn end(&mut self) -> Result<End>;
}

/// How far the end of an export is.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// More of it follows.
    More {
        /// How much of the end is done, where known.
        done_permille: Option<u16>,
    },
    /// The files are whole.
    Done {
        /// The losses that only the data could show.
        losses: Vec<LossOwned>,
    },
}

/// An export stopped by `cause`, such as an error of a library or of an [OutFile](crate::OutFile).
pub fn failed(cause: impl Display) -> ExportErrorOwned {
    ExportErrorOwned::Failed { reason: cause.to_string() }
}

/// A request the format does not take because of what is at `place`; `reason` is a sentence that names a way out.
pub fn unfit(place: Place, reason: impl Into<String>) -> ExportErrorOwned {
    ExportErrorOwned::Unfit { place, reason: reason.into() }
}

/// A limit of the format met while writing; `reason` is a sentence.
pub fn too_large(reason: impl Into<String>) -> ExportErrorOwned {
    ExportErrorOwned::TooLarge { reason: reason.into() }
}

/// A block that is not what the request said; `reason` is a sentence.
pub fn bad_block(reason: impl Into<String>) -> ExportErrorOwned {
    ExportErrorOwned::BadBlock { reason: reason.into() }
}
