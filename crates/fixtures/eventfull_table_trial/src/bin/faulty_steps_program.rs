//! Steps that break the contract, as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_steps(eventfull_table_trial::faulty_steps())
}
