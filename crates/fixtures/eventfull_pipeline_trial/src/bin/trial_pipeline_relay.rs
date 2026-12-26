//! The tests' app as a relay: it confines itself and becomes the module.
#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_program_testkit::relay()
}
