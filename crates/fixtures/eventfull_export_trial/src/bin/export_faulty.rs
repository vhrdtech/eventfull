//! An export module that never answers or panics, as an author writes its program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_export_program::run(eventfull_export_trial::faulty())
}
