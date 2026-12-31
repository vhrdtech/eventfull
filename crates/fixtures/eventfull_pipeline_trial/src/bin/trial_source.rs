//! The trial sources as a program.
#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_pipeline_program::run(eventfull_pipeline_trial::source::module())
}
