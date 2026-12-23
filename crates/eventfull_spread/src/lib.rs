//! The spread of a whole track (AX-37): how often which values come in a field of an events track, a channel of a
//! series or the cells of a grid.
//!
//! - [Spread]: least, middle, 95 %, most and mean of what was counted, its bins on a linear and a log scale, and what
//!   holds no number, counted apart.
//! - [Detail]: the same numbers along time in at most [COLUMNS_MAX] columns, and what else a picture of the track needs:
//!   the lengths of items, the largest sample, a grid's mean and most along each axis.
//! - [Counter]: counts a track in pieces of a bounded size, up to what the track holds now; called again on a run being
//!   written, it goes on where it was. [What] says which fields or channels.
//! - [Job]: a [Counter] on a thread of its own: progress, what is counted so far, cancel, a live run followed.
//!
//! One read is enough: bins find their own range, a power of two wide and at most [BINS_MAX], and depend on the values
//! alone. A producer of counts over time, with bins set beforehand and saved as a track, is `eventfull_histogram`.
//!
//! # What a counted number is
//!
//! A field counts as it is stored. A sample or a cell counts as the number stored less its element's zero, and 1
//! stands for [Counter::worth] of the track's unit: where the scale changes on the way, later numbers are brought to
//! that of the definition. An integer past 2^53 is rounded to the nearest `f64`.
//!
//! # What is read
//!
//! Every value is, but a stretch of a series whose summaries say that all its samples are one number: it counts from
//! the summary, and damage in the samples under it goes unseen. Other summaries hold no answer to how values spread.

mod bins;
mod cells;
mod columns;
mod counter;
mod detail;
mod fields;
mod job;
mod quantiles;
mod samples;
mod spread;

pub use bins::BINS_MAX;
pub use columns::{COLUMNS_MAX, Columns, Fold, Mean, Starts, Stat};
pub use counter::{Counter, Error, Lanes, Open, Progress, SPREADS_MAX, What};
pub use detail::{AROUND, Along, Cells, Detail, Items, Largest, PLACES_MAX, ROWS_MAX, Samples};
pub use job::{Job, Report, State, Target, Wake};
pub use spread::{Bin, Near, Scale, Spread};
