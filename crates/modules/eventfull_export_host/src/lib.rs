//! The app's side of every export (CORE-222, CORE-230): a [Source] gives a track in blocks, a module of the contract
//! [eventfull_export_api] turns them into bytes, and an [Exporter] carries both and writes the files.
//!
//! What a format cannot keep exactly it names in [Exporter::check], before anything is written. A file is written beside
//! its target and renamed over it, so a stopped or failed export leaves no half file. Only the files named by
//! [Exporter::replacing] are written over.
//!
//! A format whose files are as large as the recording takes its samples as recorded blocks (MOD-24): a [BlockSource] brings
//! them, and [`Exporter::over_blocks`] carries them past the calls.
//!
//! The calls are async, as the contract is. A module in the app answers at once; block on them on a thread of the export's
//! own.

mod answer;
mod blocks;
mod disk;
mod error;
mod file;
mod grid;
mod job;
mod keep;
mod mark;
mod preview;
mod recorded;
mod rows;
mod samples;
mod source;

/// The contract's types.
pub use eventfull_export_api as api;
/// A cell of a row.
pub use eventfull_export_module::Cell;

pub use blocks::{held, split_off};
pub use error::{ExportError, Left, SourceError};
pub use file::{Output, targets, to_file};
pub use grid::{GridError, GridTable};
pub use job::{Done, Exporter, Order, Pace, Progress};
pub use keep::is_there;
pub use preview::PREVIEW_BYTES_MAX;
pub use recorded::{BlockExporter, BlockModule, BlockSource, Blocks, Feeding, FeedingItems, Recording};
pub use rows::{PIECE_ROWS_MAX, ROW_BYTES_MAX, RowError, Rows};
pub use samples::{SamplesError, SamplesTable};
pub use source::Source;
