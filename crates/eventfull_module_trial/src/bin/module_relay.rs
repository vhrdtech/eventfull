//! The app of the tests as a relay: `module_relay relay ARGS` confines itself and becomes a module.

use std::io::Write;
use std::process::ExitCode;

/// The hidden subcommand.
const COMMAND: &str = "relay";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|command| command != COMMAND) {
        return ExitCode::FAILURE;
    }
    let error = eventfull_module_host::relay_main(args);
    let mut said = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        said.push_str(": ");
        said.push_str(&error.to_string());
        cause = error.source();
    }
    // nobody listens: the exit code still says it
    drop(writeln!(std::io::stderr(), "{said}"));
    ExitCode::FAILURE
}
