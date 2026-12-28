//! Typed questions over an eventfull project or a single tape, with answers that serialise (QRY-1).
//!
//! A [Source] is a project file, one stream file, or a store a program has open. [Source::ask]
//! takes a [Question] and gives an [Answer]; [questions] lists them with their arguments for a command line or an
//! agent. Nothing here writes: a path is opened to read, without the writer's lock.
//!
//! The first questions are the facts of the file; `buckets`, `histogram`, `spectrum`, `search` and `compare` work on
//! a range of a track (QRY-2). [Source::ask_within] takes a [Budget]: less to read, and a flag that stops the question.
//!
//! The file is untrusted. Every list, text and read has a limit, and an answer says what a limit left out. Texts lose
//! their control characters before they enter an answer.

mod buckets;
mod budget;
mod check;
mod clocks;
mod compare;
mod error;
mod histogram;
mod items;
mod layers;
mod made_from;
mod moments;
mod names;
mod page;
mod pick;
mod question;
mod range;
mod read;
mod reads;
mod runs;
mod search;
mod source;
mod spectrum;
mod stats;
mod storage;
mod summary;
mod text;
mod times;
mod track;
mod type_of;

pub use buckets::{BucketRow, BucketsAnswer, BucketsArgs};
pub use budget::{Budget, ITEMS_READ_MAX, VALUES_READ_MAX};
pub use check::{CheckAnswer, CheckedKind, LackingCalls};
pub use clocks::{ClockRow, ClocksAnswer, ClocksArgs, MapRow};
pub use compare::{CompareAnswer, CompareArgs, Difference, SideRow};
pub use error::QueryError;
pub use histogram::{BinRow, CommonValue, HistogramAnswer, HistogramArgs};
pub use items::{Field, FieldValue, ItemRow, ItemsAnswer, ItemsArgs};
pub use layers::{CoverRow, HoleRow, LayerRow, LayersAnswer, LayersArgs};
pub use made_from::{InputRow, MadeFromAnswer, MadeFromArgs, Maker, SettingRow, SettingsText, StaleAnswer, StaleRow, StaleText};
pub use names::{RunName, TrackName};
pub use page::{ROWS_DEFAULT, ROWS_MAX, Rows};
pub use question::{Answer, Arg, ArgKind, ListEnd, NoArgs, Question, QuestionInfo, questions};
pub use range::Span;
pub use reads::{ReadRow, ReadStep, ReadsAnswer, reads_of_opening};
pub use runs::{ColumnRow, DataKind, DataRow, RunAnswer, RunArgs, RunRow, RunState, RunsAnswer, RunsArgs};
pub use search::{FoundRow, SearchAnswer, SearchArgs};
pub use source::Source;
pub use spectrum::{BandRow, PeakRow, SpectrumAnswer, SpectrumArgs};
pub use stats::{FieldStats, Percentile, StatsAnswer, StatsArgs};
pub use storage::{OwnerRow, PartRow, StorageAnswer, StorageArgs};
pub use summary::{Person, SummaryAnswer};
pub use track::{RunFigures, TrackAnswer, TrackArgs, TrackRow, TracksAnswer, TracksArgs};
pub use type_of::{TypeAnswer, TypeArgs, TypeRow};
