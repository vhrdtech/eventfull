//! The program that serves the MDF 4 format to an app (CORE-233).

use std::process::ExitCode;

fn main() -> ExitCode {
    eventfull_export_program::run(eventfull_export_mf4::module())
}
