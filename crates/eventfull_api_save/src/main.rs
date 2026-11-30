//! `eventfull-api-save`: saves and checks the API snapshots of the wire_weaver crates in the directories it is given.
//!
//! eventfull_core's `own_snapshot!()` needs the current version's snapshot to compile, so after a version bump a test
//! inside it cannot save one. This binary depends on no eventfull crate and builds either way.

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "Usage: eventfull-api-save CRATE_DIR...

Checks each crate against its `api_snapshots/`, in the order given. With WW_API_SAVE=1 it saves the snapshot of the
crate's current version first. Name a crate after the crates whose types its bundle names.

Example, as `just api-save` runs it:
  WW_API_SAVE=1 cargo run -p eventfull_api_save -- crates/eventfull_time crates/eventfull_core crates/eventfull_view";

fn main() -> ExitCode {
    let dirs: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if dirs.iter().any(|d| d.as_os_str() == "-h" || d.as_os_str() == "--help") {
        #[expect(clippy::print_stdout, reason = "the help asked for")]
        {
            println!("{USAGE}");
        }
        return ExitCode::SUCCESS;
    }
    if dirs.is_empty() {
        #[expect(clippy::print_stderr, reason = "the binary's usage error")]
        {
            eprintln!("eventfull-api-save: no crate directory given\n\n{USAGE}");
        }
        return ExitCode::FAILURE;
    }
    for dir in dirs {
        // Panics with what is wrong and what to do about it, which ends the run with a failure status.
        wire_weaver_evolution::Check::new(dir).require_current(true).assert();
    }
    ExitCode::SUCCESS
}
