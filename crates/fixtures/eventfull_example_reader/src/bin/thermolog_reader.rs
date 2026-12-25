//! The example reader as a program of its own.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_readers(eventfull_example_reader::module())
}
