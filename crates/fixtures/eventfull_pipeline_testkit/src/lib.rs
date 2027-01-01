//! What pipeline modules are tested with (MOD-22). For tests only: it panics where a test should fail.
#![forbid(unsafe_code)]

mod check;
mod contract;
mod gaps;
mod held;
mod tape;

pub use check::{
    Outcome, Program, STOPS_MAX, check_pipeline, in_program, in_turns, in_turns_with, job, linked, linked_after, time_in, time_linked,
};
pub use contract::{ModuleFault, check_module, module_fault};
pub use held::{Held, HeldItem, HeldLevel, HeldSample, held};
pub use tape::{Recording, Tape, output, stored};
