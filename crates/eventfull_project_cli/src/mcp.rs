//! `mcp`: the questions for an agent, on stdin and stdout.

use clap::ArgMatches;
use eventfull_project_args::McpCommand;
use eventfull_query_mcp::{Allowed, Face};

use crate::registry::{Failed, Registered, parsed};

const HELP: &str = "Examples:
  eventfull-project mcp ~/captures               every project in the folder
  eventfull-project mcp capture.wwt other.wwt    these two and no others

An agent's program starts it, for example: claude mcp add eventfull -- eventfull-project mcp ~/captures";

inventory::submit! {
    Registered {
        order: 13,
        command: || <McpCommand as clap::Args>::augment_args(clap::Command::new("mcp").after_help(HELP)),
        run,
    }
}

fn run(matches: &ArgMatches) -> Result<u8, Failed> {
    let args: McpCommand = parsed(matches)?;
    let allowed = Allowed::new(&args.paths, env!("CARGO_BIN_NAME")).map_err(Failed::Paths)?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let served = runtime.block_on(Face::new(allowed).serve(tokio::io::stdin(), tokio::io::stdout()));
    // a read of stdin may still wait: it is not waited for
    runtime.shutdown_background();
    served.map_err(Failed::Served).map(|()| 0)
}
