//! Digital signals as lanes, without egui: what a lane of logic levels shows and where (TL-394).
//!
//! - [LogicRow]: a signal and what was read of it, in tiles on a grid of ticks. A pan reads only the tiles that come into
//!   view, and a signal still written only its last one again.
//! - [LogicLane]: rows laid out over a [TimeAxis](eventfull_view::TimeAxis), as [LogicPiece]s with a [Look] each and
//!   [LogicMark]s over them. Zoomed out, an unknown or undriven level in a column is a mark of its own: one among a million
//!   changes stays visible. The pieces of a row are bounded by its length on screen, whatever the signal holds.
//! - [ScopeStrip]: many signals as one strip that shows where something changes or is unknown.
//! - [ValueStyle]: how the value of a bus is written.
//! - [at_tick] and [neighbours]: what a signal is at a tick, and where its jumps go.
//!
//! Signals are read through [SignalRead](eventfull_signal::SignalRead) only, never a store's chunks.

mod cursor;
mod lane;
mod look;
mod row;
mod strip;
mod tile;
mod value;

pub use cursor::{Told, at_tick, neighbours};
pub use lane::{LogicLane, LogicMark, LogicPiece, LogicRowArea, LogicView, MARK_MIN_PX, ROW_GAP_PX, WIRE_ROW_MAX_PX};
pub use look::{Look, MarkKind, look_of};
pub use row::{LogicRow, LogicScratch};
pub use strip::{STRIP_CELLS_MAX, ScopeStrip, StripRun, StripView};
pub use value::{Radix, VALUE_DIGITS_MAX, ValueStyle};
