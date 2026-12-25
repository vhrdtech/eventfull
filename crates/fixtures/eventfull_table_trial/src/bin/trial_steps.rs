//! Honest steps, as an author writes their program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_steps(eventfull_table_trial::steps())
}
