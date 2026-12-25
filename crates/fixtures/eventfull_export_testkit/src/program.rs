//! The test every module passes that is a program of its own.

use std::path::Path;

use eventfull_export_client::ExportClient;
use eventfull_export_module::api::CONTRACT;

use crate::check_module;

/// Checks that the module `program` keeps the contract.
///
/// It writes a shape file an app accepts, says the same when it runs, passes [check_module] over its standard input and
/// output, and ends when its input closes.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`. It runs from a copy and without the confinement an app
/// gives it.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_program(program: &Path) {
    eventfull_program_testkit::check_program::<ExportClient>(program, &CONTRACT, |client| check_module(client));
}
