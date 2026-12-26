//! The example step as a program of its own.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_steps(eventfull_example_step::module())
}
