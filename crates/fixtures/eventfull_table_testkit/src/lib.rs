//! What step and reader modules are tested with (DATA-9, DATA-10). For tests only: it panics where a test should fail.
#![forbid(unsafe_code)]
#![expect(
    clippy::indexing_slicing,
    reason = "a helper of a test indexes what it built; a wrong index is a failed test"
)]

mod curves;
#[cfg(not(target_family = "wasm"))]
mod programs;
mod readers;
mod recorded;
mod recorded_bank;
mod refusal;
mod steps;

pub use curves::{Table, Twist, tables};
#[cfg(not(target_family = "wasm"))]
pub use programs::{check_readers_program, check_steps_program};
pub use readers::{Sample, Whole, check_readers, check_recordings, read_all, read_whole};
pub use recorded::{Recorded, RecordedItem, RecordedTrack, Stretch};
pub use recorded_bank::{RecordedBank, Step as SignalStep};
pub use refusal::{is_bad_call, is_gone, refusal};
pub use steps::{Made, check_steps, check_steps_but, given_settings, run_step};
