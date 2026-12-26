//! What the contracts of steps, readers and charts share: tables on the wire.
//!
//! A step module takes tables and gives tables, a reader module makes them from a file. Both describe a table alike and
//! send its rows alike, so a host stores either with the same code, and one check serves both sides of both contracts.
//!
//! - [Column] and [Condition] describe a table, close to those of `eventfull_dataset`.
//! - [Block] carries its rows as typed columns.
//! - [InputInfo] says which tables a step or a chart takes, an [Input] is one that it gets.
//! - [Note] tells the person something, with a level. [JobError] says why a module refuses.
//! - [DrawnPlaces], [DrawnRegions] and [DrawnBands] are settings a person draws in a plot.
//! - [Band] and [Mark] lie on an axis across, their numbers a [Measure] with its error.
//! - [MadeBy] names what made a table.
//!
//! What the types cannot say:
//!
//! - **A missing cell is not a value.** It is NaN among floating point numbers and marked in every other column.
//! - **Texts that a person sees** have no character that misleads. The cells of a table are data and hold any UTF-8.
//! - **The limits** are constants of this crate. `BlockCheck`, `IdleCheck` and `Tally` check them, on both sides.
//!
//! Feature `std` adds the owned types and the checks.
#![cfg_attr(not(feature = "std"), no_std)]

mod band;
#[cfg(feature = "std")]
mod band_check;
mod breach;
mod cells;
#[cfg(feature = "std")]
mod cut;
mod drawn;
#[cfg(feature = "std")]
mod drawn_check;
pub mod entry;
mod input;
#[cfg(feature = "std")]
mod input_check;
mod job;
mod limits;
mod made_by;
mod note;
#[cfg(feature = "std")]
mod rows;
mod table;
#[cfg(feature = "std")]
mod tally;
mod text;

pub use band::{Band, Mark, MarkAt, Measure};
#[cfg(feature = "std")]
pub use band::{BandOwned, MarkOwned};
pub use breach::{Breach, What, require};
pub use cells::{Block, Cells, Values};
#[cfg(feature = "std")]
pub use cells::{BlockOwned, CellsOwned, ValuesOwned};
#[cfg(feature = "std")]
pub use cut::blocks;
pub use drawn::{DrawnBand, DrawnBands, DrawnPlaces, DrawnRegions, Region};
#[cfg(feature = "std")]
pub use drawn::{DrawnBandsOwned, DrawnPlacesOwned, DrawnRegionsOwned};
pub use entry::{EntriesError, EntryPart, is_entry_id};
pub use input::{Input, InputColumn, InputInfo, KindNeeded, Need, RoleNeeded};
#[cfg(feature = "std")]
pub use input::{InputColumnOwned, InputInfoOwned, InputOwned, NeedOwned};
#[cfg(feature = "std")]
pub use input_check::{check_inputs, check_settings};
#[cfg(feature = "std")]
pub use job::JobErrorOwned;
pub use job::{JobError, JobId};
pub use limits::{
    BLOCK_BYTES_MAX, CHOICES_MAX, COLUMNS_MAX, CONDITIONS_MAX, DRAWN_MAX, ENTRIES_MAX, ENTRY_ABOUT_MAX, IDLE_STEPS_MAX, INPUTS_MAX,
    NAME_MAX, NEEDS_MAX, NOTES_MAX, PROGRESS_MIN_PPM, ROWS_MAX, SENTENCE_MAX, TABLES_MAX, TEXTS_BYTES_MAX,
};
pub use made_by::MadeBy;
#[cfg(feature = "std")]
pub use made_by::MadeByOwned;
#[cfg(feature = "std")]
pub use note::NoteOwned;
pub use note::{Note, NoteLevel, Place};
#[cfg(feature = "std")]
pub use rows::{BlockCheck, Expected, IdleCheck};
pub use table::{Column, ColumnAt, Condition, ConditionValue, Kind, Role, Stored};
#[cfg(feature = "std")]
pub use table::{ColumnOwned, ConditionOwned, ConditionValueOwned, KindOwned};
#[cfg(feature = "std")]
pub use tally::{Places, Tally, at_most};
pub use text::is_text;
#[cfg(feature = "std")]
pub use text::{name, sentence};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();
