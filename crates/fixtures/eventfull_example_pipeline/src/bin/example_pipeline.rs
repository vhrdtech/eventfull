//! The example pipelines as a program of their own.
#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_pipeline_program::run(eventfull_example_pipeline::module())
}
