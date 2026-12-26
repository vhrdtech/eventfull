//! The `main` of a pipeline module that is a program of its own (MOD-19).
//!
//! The pipelines are the same as in an app: the kit's module makes the job, and its engine runs it over the feed.
//!
//! ```no_run
//! # fn module() -> eventfull_pipeline::Module {
//! #     eventfull_pipeline::Module::new("org.example.bursts", "Bursts", "1.0.0", "MIT")
//! # }
//! fn main() -> std::process::ExitCode {
//!     eventfull_pipeline_program::run(module())
//! }
//! ```
//!
//! One program runs one job, on a thread of its own, so the app hears how it goes also while a batch is at work.
#![forbid(unsafe_code)]

mod job;
mod level;

use std::io::Write as _;
use std::process::ExitCode;

use eventfull_pipeline::Module;

use level::Service;

eventfull_module::serve! {
    contract: eventfull_pipeline_api :: PipelineModuleApi,
    terms: eventfull_pipeline_api::CONTRACT,
    local: "eventfull_pipeline_api::PipelineModule",
    id: eventfull_pipeline_api::PIPELINE_MODULE_API_FULL_GID,
    wire: eventfull_pipeline_api::PIPELINE_MODULE_API_WIRE_VERSION,
    module: crate::level::Service,
}

/// Runs the program: serves the pipelines of `module` on standard input and output until the app closes them.
///
/// With `--shape` it writes the shape file beside the program, with `--check-shape` it compares that file. Give the exit
/// code back from `main` at once.
///
/// An error goes to standard error, which the app shows to the person, and the exit code is 1.
pub fn run(module: Module) -> ExitCode {
    match module.shape() {
        Ok(shape) => served::run(Service::new(module), &shape),
        Err(error) => {
            log(&format!("the shape of the module cannot be written: {error:?}"));
            ExitCode::FAILURE
        }
    }
}

/// Says `line` on standard error, a module's log.
fn log(line: &str) {
    // nobody listens: the app sees the end of the link
    drop(writeln!(std::io::stderr(), "{line}"));
}
