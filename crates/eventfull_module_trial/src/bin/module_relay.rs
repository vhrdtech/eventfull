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
    // nobody listens: the exit code still says it
    drop(writeln!(std::io::stderr(), "{error}"));
    ExitCode::FAILURE
}
