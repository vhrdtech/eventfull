//! Export modules as programs, started as an app starts them: what they write, and what happens to one that never answers.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]

mod blocks;
mod faulty;
mod program;

use eventfull_export_client::ExportProgram;
use eventfull_program_testkit::Bench;

/// The honest module's program.
const TRIAL: &str = env!("CARGO_BIN_EXE_export_trial");
/// The program whose formats never answer or panic.
const FAULTY: &str = env!("CARGO_BIN_EXE_export_faulty");
/// The app's own program as a relay, with the command `relay`.
const RELAY: &str = env!("CARGO_BIN_EXE_export_relay");

/// `program` started as an app starts it.
fn started(program: &str) -> Bench<ExportProgram> {
    Bench::new(program, RELAY, ExportProgram::start)
}
