//! Digital signals: one interface for every reader of logic, whatever holds the levels.
//!
//! A signal is 1 to 65,535 wires over one time, each at one of two, four or nine [levels](Level). A decoder, a lane or
//! an export reads it through [SignalRead] and need not know whether samples, changes or several joined signals are
//! behind it.
//!
//! ```
//! use eventfull_signal::{Alphabet, Levels, MemorySignal, Repeats, SignalInfo, SignalRead, Step};
//! use eventfull_time::{ClockKey, Tick, TickSpan, Ticks};
//! use exact_units::Count;
//!
//! let info = SignalInfo { width: Count::new(2), alphabet: Alphabet::Two, clock: ClockKey(1), early: Ticks(0) };
//! let mut bus = MemorySignal::new(info)?;
//! bus.start(Tick(0), Levels::of_bits(&[0b01]))?;
//! bus.change(Tick(10), Levels::of_bits(&[0b11]))?;
//! bus.end(Tick(20))?;
//!
//! let range = TickSpan::new(Tick(5), Tick(20)).expect("in order");
//! let mut steps = bus.changes(range, Repeats::Last)?;
//! assert_eq!(steps.next()?, Step::Start { at: Tick(5), level: Some(Levels::of_bits(&[0b01])) });
//! let Step::Changes(changes) = steps.next()? else { panic!("a change") };
//! assert_eq!((changes.ticks, changes.value), (&[10][..], &[0b11][..]));
//! assert_eq!(steps.next()?, Step::End(Tick(20)));
//! # Ok::<(), Box<dyn core::error::Error>>(())
//! ```
//!
//! # What there is
//!
//! | Item | What it is |
//! |---|---|
//! | [SignalRead], [SignalCursor] | the interface, and what an implementer promises |
//! | [Step], [Changes], [Levels] | what a read gives |
//! | [pick] | some wires of a signal as a signal of their own |
//! | [joined], [joined_mapped] | several signals as one, on one clock or through clock maps |
//! | [MemorySignal] | a signal held in memory |
//! | [Facts], [Steps] | what a store writes to become a signal |
//!
//! # Gaps
//!
//! Where a signal is not known there is a gap, a step of its own. A change is only ever told between two known levels, so
//! no edge is guessed where a gap may have hidden one: the level behind a gap comes as [Step::Gap]'s `then`.
//!
//! no_std with alloc; no I/O, no threads.

#![no_std]

extern crate alloc;

mod bits;
mod columns;
mod counts;
mod facts;
mod joined;
mod level;
mod mapped;
mod memory;
mod next;
mod picked;
mod planes;
mod read;
mod search;
mod window;

use eventfull_time::Tick;

pub use columns::{Column, ColumnsBuf, ColumnsFill, by_changes as columns_by_changes};
pub use counts::Wire;
pub use facts::{Fact, FactBuf, Facts, Steps, known_part};
pub use joined::{JoinError, joined, joined_mapped};
pub use level::{Alphabet, Level, LevelSet};
pub use memory::{MemoryError, MemorySignal};
pub use picked::{PickError, pick};
pub use planes::{Changes, ChangesBuf, Levels, LevelsBuf, Strength};
pub use read::{
    At, Cause, Edge, GapCause, ReadError, Repeats, SIGNAL_WIDTH_MAX, SignalCursor, SignalInfo, SignalRead, Step, column_bounds,
};
pub use search::{next_change as next_change_by_changes, prev_change as prev_change_by_changes};

/// The first tick there is.
const FIRST: Tick = Tick(i64::MIN);

/// The last tick there is; no signal is known at it.
const LAST: Tick = Tick(i64::MAX);
