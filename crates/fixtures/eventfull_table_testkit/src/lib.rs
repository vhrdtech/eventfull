//! What step and reader modules are tested with (DATA-9, DATA-10). For tests only: it panics where a test should fail.
#![forbid(unsafe_code)]
#![expect(
    clippy::indexing_slicing,
    reason = "a helper of a test indexes what it built; a wrong index is a failed test"
)]

mod curves;
mod readers;
mod refusal;
mod steps;

pub use curves::{Table, Twist, tables};
pub use readers::{Sample, check_readers, check_readers_program, read_all};
pub use refusal::{is_bad_call, is_gone, refusal};
pub use steps::{Made, check_steps, check_steps_but, check_steps_program, given_settings, run_step};
