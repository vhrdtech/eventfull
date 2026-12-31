//! The honest module as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_call_program::run_calls(eventfull_call_trial::honest())
}
