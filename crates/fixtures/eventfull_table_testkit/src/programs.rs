//! The same checks for a module that is a program of its own. A browser starts none.

use std::path::Path;
use std::sync::Arc;

use eventfull_module_api::GroupValueOwned;
use eventfull_module_host::TokioTimer;
use eventfull_program_testkit::check_program;
use eventfull_table_client::{ReaderClient, StepClient};
use eventfull_table_host::FeedLink;
use wire_weaver::CallContext;

use crate::readers::{Sample, check};
use crate::steps::check_steps;

/// The same for a program, where each call goes through two pipes.
const PROGRAM_DAMAGES_MAX: usize = 25;

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [check_steps] over its standard input and output, and as by [check_program] with its shape file and
/// its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_steps_program(program: &Path, settings: &[GroupValueOwned]) {
    check_program::<StepClient>(program, &eventfull_step_api::CONTRACT, |client| check_steps(client, settings));
}

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [`check_readers`](crate::check_readers) and [`check_recordings`](crate::check_recordings) with fewer damaged
/// files, over its standard input and output, and as by [check_program] with its shape file and its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_readers_program(program: &Path, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check_program::<ReaderClient>(program, &eventfull_reader_api::CONTRACT, |client| {
        let attach = async |request| client.attach(&CallContext::local(), request).await;
        let link = FeedLink::new(Arc::new(TokioTimer::start()), attach);
        check(client, Some(link), files, settings, PROGRAM_DAMAGES_MAX);
    });
}
