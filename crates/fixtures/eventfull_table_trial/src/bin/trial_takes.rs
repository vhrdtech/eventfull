//! An honest reader of recordings, as an author writes its program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_table_program::run_readers(eventfull_table_trial::takes())
}
