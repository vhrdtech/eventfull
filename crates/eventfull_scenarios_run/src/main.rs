//! `eventfull-scenarios-run`: eventfull's scenarios headless, timed, with a report; no window, no egui.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use clap::{CommandFactory as _, Parser};
use clap_complete::engine::ArgValueCompleter;
use eventfull_scenarios as _;
use eventfull_scenarios_args::{OptionsArgs, chosen, complete_scenario};
use ww_tape_bench::{Bench, Common};

const EXAMPLES: &str = "Examples:
  eventfull-scenarios-run list                            the scenarios
  eventfull-scenarios-run                                 every scenario at test size, printed
  eventfull-scenarios-run crash-recovery --size bench     one scenario at its measured size
  eventfull-scenarios-run --size bench --json report.json every scenario, the report written as JSON";

/// eventfull's scenarios headless: each scenario's steps in order, timed, printed as tables, with a JSON report.
/// `eventfull-scenarios` runs the same scenarios in a window.
#[derive(Parser, Debug)]
#[command(name = "eventfull-scenarios-run", version = vc_build::version!(), after_help = EXAMPLES, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    /// The scenarios to run, in this order: every one when none is named.
    #[arg(add = ArgValueCompleter::new(complete_scenario))]
    scenarios: Vec<String>,
    #[command(flatten)]
    options: OptionsArgs,
    /// Write the report as JSON to FILE as well: the build, the machine, the settings, every table.
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
    json: Option<PathBuf>,
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

#[derive(clap::Subcommand, Debug)]
enum Cmd {
    /// The scenarios, with what each shows.
    #[command(after_long_help = "Examples:\n  eventfull-scenarios-run list")]
    List,
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(Cli::command);
    let cli = vc_ui::parse::<Cli>();
    let result = match cli.command {
        Some(Cmd::List) => {
            list();
            Ok(true)
        }
        None => run(&cli),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            #[expect(clippy::print_stderr, reason = "the binary's one error line")]
            {
                eprintln!("eventfull-scenarios-run: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

#[expect(clippy::print_stdout, reason = "the binary's output")]
fn list() {
    for e in eventfull_scenario::entries() {
        println!("{:<18} {}", e.name, e.title);
    }
}

/// Runs the scenarios `cli` names, printing each table; false when one failed.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn run(cli: &Cli) -> anyhow::Result<bool> {
    let chosen = chosen(&cli.scenarios)?;
    let names: Vec<&str> = chosen.iter().map(|e| e.name).collect();
    let options = cli.options.options();
    let settings = vec![
        ("size", options.size.to_string()),
        ("seed", options.seed.to_string()),
        ("scenarios", names.join(" ")),
    ];
    let common = Common { color: cli.color, json: cli.json.clone() };
    let mut bench = Bench::start("eventfull-scenarios", vc_build::build_info!(), &common, settings)?;
    println!("{}", bench.header());
    let mut passed = true;
    for entry in chosen {
        let mut measures = ["steps", "metrics", "checks"].map(|t| bench.table(&format!("{}.{t}", entry.name), "", &[]));
        let run = eventfull_scenario::run(entry, &options).with_context(|| format!("scenario {}", entry.name))?;
        for (m, table) in measures.iter_mut().zip(run.tables()) {
            // The load average before the run stays; the table's rows are the run's.
            let before = m.table.load_before;
            m.table = table;
            m.table.load_before = before;
        }
        for m in measures {
            println!("{}", bench.push(m));
        }
        for f in run.failures() {
            println!("failed: {}: {f}", entry.name);
            passed = false;
        }
    }
    bench.finish()?;
    Ok(passed)
}

#[cfg(test)]
mod choices_tests {
    use clap::CommandFactory as _;
    use std::path::{Path, PathBuf};

    #[test]
    fn usage_errors_list_the_choices() {
        // CARGO_BIN_EXE_* is set for integration tests only, which also make cargo build the binary
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
            || {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .find(|dir| dir.join("Cargo.lock").is_file())
                    .expect("the workspace root")
                    .join("target")
            },
            PathBuf::from,
        );
        let bin = target.join("debug").join("eventfull-scenarios-run");
        vc_test::missing_choices_listed(&bin, &super::Cli::command());
    }
}
