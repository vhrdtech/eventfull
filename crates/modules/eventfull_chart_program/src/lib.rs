//! The `main` of a chart module that is a program of its own (DATA-13).
//!
//! The charts are the same as in an app: the kit's module serves them, and this serves the module.
//!
//! ```no_run
//! # fn module() -> eventfull_chart_module::Module {
//! #     eventfull_chart_module::Module::new("org.example.points", "Points", "1.0.0", "MIT")
//! # }
//! fn main() -> std::process::ExitCode {
//!     eventfull_chart_program::run_charts(module())
//! }
//! ```
//!
//! All calls share one thread. That is enough: a job is many short calls, and a work rests between them.
#![forbid(unsafe_code)]

use std::io::Write as _;
use std::process::ExitCode;

eventfull_module::serve! {
    contract: eventfull_chart_api :: ChartModuleApi,
    terms: eventfull_chart_api::CONTRACT,
    local: "eventfull_chart_api::ChartModule",
    id: eventfull_chart_api::CHART_MODULE_API_FULL_GID,
    wire: eventfull_chart_api::CHART_MODULE_API_WIRE_VERSION,
    module: eventfull_chart_module::Module,
}

/// Runs the program: serves the charts of `module` on standard input and output until the app closes them.
///
/// With `--shape` it writes the shape file beside the program, with `--check-shape` it compares that file. Give the exit
/// code back from `main` at once.
///
/// An error goes to standard error, which the app shows to the person, and the exit code is 1.
pub fn run_charts(module: eventfull_chart_module::Module) -> ExitCode {
    match module.shape() {
        Ok(shape) => served::run(module, &shape),
        Err(error) => {
            // nobody listens: the exit code still says it
            drop(writeln!(std::io::stderr(), "the shape of the module cannot be written: {error:?}"));
            ExitCode::FAILURE
        }
    }
}
