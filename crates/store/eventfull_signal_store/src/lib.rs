//! Digital signals of an eventfull store (CORE-274): [RunSignals] gives each [SeriesSignal], the channels of a series of bits behind
//! [SignalRead](eventfull_signal::SignalRead).
//!
//! A sample says what level each channel has at its tick, and the level holds up to the next sample of the same grid.
//! So a change lies at the first sample that differs, and its true place up to one period earlier
//! ([SignalInfo::early](eventfull_signal::SignalInfo::early)). Between two grids, where samples are lost, where a chunk
//! does not read and where a memory bound dropped data, the signal is not known: a gap from the tick behind the last
//! sample before to the first sample after. In a run
//! still written, what follows a damaged chunk that no index lists yet is not read: the signal is known up to that chunk,
//! and the stretch counts as lost once samples not sealed yet follow it.
//!
//! Bits are looked at 64 at a time where they lie in the chunks. A sample without a change costs a 64th of that look.

mod samples;
mod signal;
mod stretches;
mod words;

pub use signal::{OpenError, RunSignals, SeriesSignal};
