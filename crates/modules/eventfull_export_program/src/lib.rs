//! The `main` of an export module that is a program of its own (CORE-230).
//!
//! The formats are the same as in an app: a [Module] serves them, and [run] serves the module.
//!
//! ```no_run
//! # fn module() -> eventfull_export_module::Module {
//! #     eventfull_export_module::Module::new("tech.vhrd.ticks", "Ticks", "1.0.0", "MIT")
//! # }
//! fn main() -> std::process::ExitCode {
//!     eventfull_export_program::run(module())
//! }
//! ```
//!
//! All calls share one thread. That is enough: an export is many short calls. A block is small, and an end that takes long
//! is written in parts, with [End::More](eventfull_export_module::End::More) between them. Each part has the limit of one
//! call, and tells the person how far it is. A [BlockFormat](eventfull_export_module::BlockFormat) works within the calls that
//! take its bytes.
#![forbid(unsafe_code)]

mod over_link;

use std::io::Write as _;
use std::process::ExitCode;

use eventfull_export_module::Module;

eventfull_module::serve! {
    contract: eventfull_export_api :: ExportModuleApi,
    terms: eventfull_export_api::CONTRACT,
    local: "eventfull_export_api::ExportModule",
    id: eventfull_export_api::EXPORT_MODULE_API_FULL_GID,
    wire: eventfull_export_api::EXPORT_MODULE_API_WIRE_VERSION,
    module: crate::over_link::Linked,
}

/// Runs the program: serves `module` on standard input and output until the app closes them.
///
/// With `--shape` it writes the shape file beside the program, with `--check-shape` it compares that file. Give the exit
/// code back from `main` at once.
///
/// An error goes to standard error, which the app shows to the person, and the exit code is 1.
pub fn run(module: Module) -> ExitCode {
    match module.shape() {
        Ok(shape) => served::run(over_link::Linked::new(module), &shape),
        Err(error) => {
            // nobody listens: the exit code still says it
            drop(writeln!(std::io::stderr(), "the shape of the module cannot be written: {error:?}"));
            ExitCode::FAILURE
        }
    }
}
