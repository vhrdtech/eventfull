//! The `main` of a step or reader module that is a program of its own (DATA-9, DATA-10).
//!
//! The steps and readers are the same as in an app: the kit's module serves them, and this serves the module.
//!
//! ```no_run
//! # fn module() -> eventfull_step_module::Module {
//! #     eventfull_step_module::Module::new("org.example.floor", "Floor", "1.0.0", "MIT")
//! # }
//! fn main() -> std::process::ExitCode {
//!     eventfull_table_program::run_steps(module())
//! }
//! ```
//!
//! All calls share one thread. That is enough: a job is many short calls, and a work rests between them.
#![forbid(unsafe_code)]

mod service;

use std::error::Error;
use std::io::{Read, Write};
use std::process::ExitCode;

pub use eventfull_module::ServeError;
use eventfull_module_api::ShapeOwned;

/// Serves steps.
mod steps {
    eventfull_module::serve! {
        contract: eventfull_step_api :: StepModuleApi,
        terms: eventfull_step_api::CONTRACT,
        local: "eventfull_step_api::StepModule",
        id: eventfull_step_api::STEP_MODULE_API_FULL_GID,
        wire: eventfull_step_api::STEP_MODULE_API_WIRE_VERSION,
        module: eventfull_step_module::Module,
    }

    pub(crate) use served::run;
}

/// Serves readers, whose recordings go through the feed.
mod readers {
    eventfull_module::serve! {
        contract: eventfull_reader_api :: ReaderModuleApi,
        terms: eventfull_reader_api::CONTRACT,
        local: "eventfull_reader_api::ReaderModule",
        id: eventfull_reader_api::READER_MODULE_API_FULL_GID,
        wire: eventfull_reader_api::READER_MODULE_API_WIRE_VERSION,
        module: crate::service::Service,
    }

    pub(crate) use served::{parts, run};
}

/// Runs the program: serves the steps of `module` on standard input and output until the app closes them.
///
/// With `--shape` it writes the shape file beside the program, with `--check-shape` it compares that file. Give the exit
/// code back from `main` at once.
///
/// An error goes to standard error, which the app shows to the person, and the exit code is 1.
pub fn run_steps(module: eventfull_step_module::Module) -> ExitCode {
    let shape = module.shape();
    run(shape, |shape| steps::run(module, shape))
}

/// Runs the program with the readers of `module`, as [run_steps] does with steps.
pub fn run_readers(module: eventfull_reader_module::Module) -> ExitCode {
    let shape = module.shape();
    run(shape, |shape| readers::run(service::Service::new(module), shape))
}

/// Serves the readers of `module` over `input` and `output` until the app closes the input.
///
/// It is for an app that starts its own program as a module and confines it itself (`ReaderProgram::over` of `eventfull_table_client`).
/// `ready` is called once all threads are there and before the first byte is read, for the program's limit of memory.
///
/// It is what [run_readers] does, without its arguments, its standard streams and its exit code. It opens no socket and no
/// signal, so the program may confine itself before. [serve_over](eventfull_module::serve_over) has the rest: its threads and its end.
///
/// # Errors
///
/// No app opened the link, a call panicked, `ready` failed, or no thread or runtime could start.
pub fn serve_readers_over(
    module: eventfull_reader_module::Module,
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    ready: impl FnOnce() -> Result<(), Box<dyn Error + Send + Sync>>,
) -> Result<(), ServeError> {
    let shape = module.shape().map_err(ServeError::Shape)?;
    let (link, make) = readers::parts(service::Service::new(module));
    eventfull_module::serve_over(&shape, &eventfull_reader_api::CONTRACT, link, make, input, output, ready)
}

fn run(shape: Result<ShapeOwned, shrink_wrap::Error>, serve: impl FnOnce(&ShapeOwned) -> ExitCode) -> ExitCode {
    match shape {
        Ok(shape) => serve(&shape),
        Err(error) => {
            // nobody listens: the exit code still says it
            drop(writeln!(std::io::stderr(), "the shape of the module cannot be written: {error:?}"));
            ExitCode::FAILURE
        }
    }
}
