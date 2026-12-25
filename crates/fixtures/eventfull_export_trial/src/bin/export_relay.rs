//! The app of the tests as a relay: `export_relay relay ARGS` confines itself and becomes a module.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_program_testkit::relay()
}
