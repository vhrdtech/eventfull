//! A module that breaks the contract, as a program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_call_trial::run_hostile()
}
