//! The module that breaks the contract, as a program.
#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_pipeline_trial::hostile::run()
}
