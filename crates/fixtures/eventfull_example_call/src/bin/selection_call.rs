//! The example call as a program of its own.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_call_program::run_calls(eventfull_example_call::module())
}
