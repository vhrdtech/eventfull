//! A module's `main`.

use std::error::Error;
use std::future::pending;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use eventfull_module_api::{Contract, ShapeOwned};
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_server::byte_stream::{PreambleFraming, listen, stdio};
use wire_weaver_server::{MakeBackend, Server};
use ww_device::LinkConfig;

use crate::{Command, check_shape_file, write_shape_file};

/// Runs a module: does what the program's arguments ask ([Command]), and gives the program's exit code. `contract`,
/// `link` and `make` come from [serve!](crate::serve), whose own `run` calls this.
///
/// An error goes to standard error with its causes, which the app shows to the person.
pub fn run(shape: &ShapeOwned, contract: &Contract, link: LinkConfig<'_>, make: impl MakeBackend) -> ExitCode {
    match try_run(shape, contract, link, make) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tell(error.as_ref());
            ExitCode::FAILURE
        }
    }
}

/// [run] with its error.
fn try_run(shape: &ShapeOwned, contract: &Contract, link: LinkConfig<'_>, make: impl MakeBackend) -> Result<(), Box<dyn Error>> {
    match Command::parse(std::env::args_os().skip(1))? {
        Command::Serve => serve(shape, contract, link, make),
        Command::WriteShape => {
            write_shape_file(&program()?, shape)?;
            Ok(())
        }
        Command::CheckShape => Ok(check_shape_file(&program()?, shape)?),
    }
}

/// This program's own file.
fn program() -> io::Result<PathBuf> {
    std::env::current_exe()
}

/// Serves on standard input and output until the app closes them.
fn serve(shape: &ShapeOwned, contract: &Contract, link: LinkConfig<'_>, make: impl MakeBackend) -> Result<(), Box<dyn Error>> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_time().build()?;
    let served = runtime.block_on(async {
        let clock = TokioClock::new();
        let name = format!("{} {}", shape.module, shape.version);
        let listener = listen(stdio(), PreambleFraming::new(&name, contract.message_max()), clock);
        Server::new(clock).serve(link, listener, make, pending::<()>()).await
    });
    // a read of standard input that never ends must not hold the program
    runtime.shutdown_background();
    match served {
        Ok(()) => Ok(()),
        Err(never) => match never {},
    }
}

/// Writes `error` and its causes to standard error.
fn tell(error: &dyn Error) {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text.push_str(": ");
        text.push_str(&next.to_string());
        cause = next.source();
    }
    // nobody listens: the exit code still says it
    drop(writeln!(io::stderr(), "{text}"));
}
