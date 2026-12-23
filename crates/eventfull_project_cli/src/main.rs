//! `eventfull-project`: what a project file or a tape holds, from the command line, and for agents over MCP. The work is
//! `eventfull_query`'s; this parses, asks and prints.

use std::process::ExitCode;

use clap::{CommandFactory as _, Parser};
use vc_ui::Exit;

mod ask;
mod check;
mod mcp;
mod registry;
mod render;
mod report;

const EXAMPLES: &str = "Examples:
  eventfull-project summary capture.wwt                     what it is
  eventfull-project tracks capture.wwt --name rx            the tracks with rx in their name
  eventfull-project made-from capture.wwt                   every stale result, and why
  eventfull-project items capture.wwt rx.level --from 1.5s  its samples from 1.5 s on
  eventfull-project summary capture.wwt --json              the same answer for a program
  eventfull-project mcp ~/captures                          the same questions for an agent

Tracks go by name or by the first digits of their id, runs by the first digits of theirs.
Every command only reads: it takes no lock and changes no byte, also while another program writes the file.";

/// Shows what eventfull project files and tapes hold.
#[derive(Parser, Debug)]
#[command(name = "eventfull-project", version = vc_build::version!(), after_help = EXAMPLES)]
struct Cli {
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

fn cli() -> clap::Command {
    registry::root(Cli::command())
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(cli);
    // applies --color too
    let matches = vc_ui::matches(cli);
    match registry::run(&matches) {
        Ok(code) => ExitCode::from(code),
        Err(e) => vc_ui::finish("eventfull-project", Err::<Exit, _>(e), |_| None).into(),
    }
}
