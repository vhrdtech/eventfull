//! The `main` of a module that is called from a menu and is a program of its own (MOD-31).
//!
//! ```no_run
//! # fn module() -> eventfull_call_module::Module {
//! #     eventfull_call_module::Module::new("org.example.columns", "Columns", "1.0.0", "MIT")
//! # }
//! fn main() -> std::process::ExitCode {
//!     eventfull_call_program::run_calls(module())
//! }
//! ```
#![forbid(unsafe_code)]

use std::io::Write as _;
use std::process::ExitCode;

eventfull_module::serve! {
    contract: eventfull_call_api :: CallModuleApi,
    terms: eventfull_call_api::CONTRACT,
    local: "eventfull_call_api::CallModule",
    id: eventfull_call_api::CALL_MODULE_API_FULL_GID,
    wire: eventfull_call_api::CALL_MODULE_API_WIRE_VERSION,
    module: eventfull_call_module::Module,
}

/// Runs the program: serves the calls of `module` on standard input and output until the app closes them.
///
/// With `--shape` it writes the shape file beside the program, with `--check-shape` it compares that file. Give the exit
/// code back from `main` at once.
///
/// An error goes to standard error, which the app shows to the person, and the exit code is 1. A module that no app would take is
/// one, such as a menu entry that runs a call without a function.
pub fn run_calls(module: eventfull_call_module::Module) -> ExitCode {
    match module.shape() {
        Ok(shape) => served::run(module, &shape),
        Err(fault) => {
            // nobody listens: the exit code still says it
            drop(writeln!(std::io::stderr(), "no app would take this module: {fault}"));
            ExitCode::FAILURE
        }
    }
}
