//! The base of every export (CORE-222): a [Source] gives typed columns and rows in pieces, a [Format] writes them, and
//! [export()] carries the pieces to a file. [Samples] at a rate have a door of their own: a [SampleFormat] writes their
//! blocks, and [export_samples] carries them.
//!
//! Values stay exact: an integer, a decimal, a ratio or a tick never passes through a float. What a format cannot hold
//! exactly it names before the export, as a [Loss]. A value not recorded is neither zero nor an empty cell.
//!
//! A file is written beside its target and renamed over it, so a stopped or failed export leaves no half file.

mod csv;
mod error;
mod format;
mod job;
mod loss;
mod options;
mod sample_format;
mod samples;
mod table;
mod text;
mod value;

pub use csv::{Csv, NOT_RECORDED, Tsv};
pub use error::{ExportError, SourceError};
pub use format::{Format, FormatInfo, Output, TableWriter, Uses};
pub use job::{Done, Progress, export, export_samples, export_samples_to, export_to, to_file};
pub use loss::{Loss, LossKind};
pub use options::{DECIMALS_MAX, DecimalMark, LineEnd, Options, OptionsError, Separator, TimeForm, Units};
pub use sample_format::{SampleFormat, SampleWriter, Unfit};
pub use samples::{Block, BlockError, SampleHead, SampleType, SampleValues, Samples, SamplesTable};
pub use table::{COLUMNS_MAX, Column, FACTS_MAX, Fact, Head, HeadError, PIECE_ROWS_MAX, RowError, Rows, Source, TimeBase};
pub use text::{RATIO_DIGITS, Wording, ratio_ends};
pub use value::{Kind, Value};
