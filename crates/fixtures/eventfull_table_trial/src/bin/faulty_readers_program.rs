//! Readers that break the contract, as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_readers(eventfull_table_trial::faulty_readers())
}
