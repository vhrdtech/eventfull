//! An honest export module, as an author writes its program.

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_export_program::run(eventfull_export_trial::trial())
}
