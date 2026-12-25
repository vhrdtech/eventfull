//! What an author writes.

use eventfull_module_kit::{Result, Work};
use eventfull_reader_api::{FileHeadOwned, FoundOwned, PartOwned, ReaderInfoOwned, RequestOwned, RestOwned, Sure};

use crate::Desk;

/// What makes tables of the files of one format.
pub trait Reader: Send + Sync + 'static {
    /// Whose files it reads, how they are known and which settings it reads.
    fn info(&self) -> ReaderInfoOwned;

    /// Whether `file` is of its format, with the reason as a sentence. None where it does not know the file. A file that only
    /// looks as if, such as one of a newer version, is [Sure::No] with a reason that helps.
    fn recognise(&self, file: &FileHeadOwned) -> Option<(Sure, String)>;

    /// The work on one file: it asks `desk` for bytes, [says what the file holds](Desk::choose) once, gives the rows of the
    /// parts the person wants, and ends with what only the rows could show.
    ///
    /// The bytes come from a stranger. Every length and offset in them is checked before use, and a damaged file is an
    /// [unfit](crate::unfit), never a panic. What the reader meets and does not give is named as left out.
    ///
    /// It never waits for anything but its desk: no timer, no thread, no file of its own. Between two waits it computes for
    /// a tenth of a second at most, then [rests](Desk::rest), so that the app can show how far it is and stop it.
    fn read(&self, request: RequestOwned, desk: Desk) -> Work<Result<RestOwned>>;
}

/// What a file holds that has a single `part`, with nothing to note and nothing left out.
pub fn only(part: PartOwned) -> FoundOwned {
    FoundOwned { parts: vec![part], notes: Vec::new(), left_out: Vec::new() }
}
