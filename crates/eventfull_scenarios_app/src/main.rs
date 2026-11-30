//! `eventfull-scenarios`: eventfull's scenarios in a window, or headless with a report.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context as _;
use clap::builder::TypedValueParser as _;
use clap::{CommandFactory as _, Parser};
use clap_complete::engine::ArgValueCompleter;
use eventfull_gallery::{Gallery, Settings};
use eventfull_scenario::{Options, ScenarioEntry, Size, entries, find};
use eventfull_scenarios_ui::{PAGE, Start, start_with};
use ww_tape_bench::{Bench, Common};

const RUN_EXAMPLES: &str = "Examples:
  eventfull-scenarios run crash-recovery                  the window, running crash-recovery
  eventfull-scenarios run --headless                      every scenario at test size, printed
  eventfull-scenarios run --headless --size bench --json report.json";

const EXAMPLES: &str = "Examples:
  eventfull-scenarios                                     the window
  eventfull-scenarios list                                the scenarios
  eventfull-scenarios run crash-recovery                  the window, running crash-recovery
  eventfull-scenarios run --headless                      every scenario at test size, printed
  eventfull-scenarios run --headless --size bench --json report.json";

/// eventfull's demo, benchmark and end-to-end tests: each scenario is a story in steps, run in a window over the
/// timeline widget or headless, timed, with a report.
#[derive(Parser, Debug)]
#[command(name = "eventfull-scenarios", version = vc_build::version!(), after_help = EXAMPLES)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

#[derive(clap::Subcommand, Debug)]
enum Cmd {
    /// The scenarios, with what each shows.
    #[command(after_long_help = "Examples:\n  eventfull-scenarios list")]
    List,
    /// Run scenarios: in the window, or headless with a report.
    #[command(after_long_help = RUN_EXAMPLES)]
    Run(RunArgs),
}

#[derive(clap::Args, Debug)]
struct RunArgs {
    /// The scenarios to run: every one when none is named (headless), the first named (window).
    #[arg(add = ArgValueCompleter::new(complete_scenario))]
    scenarios: Vec<String>,
    /// Run without a window: every step in order, timed, printed as tables.
    #[arg(long)]
    headless: bool,
    /// How much each scenario does: test (quick), bench (measured) or full (the story's real size).
    #[arg(long, default_value = "test", value_parser = clap::builder::PossibleValuesParser::new(["test", "bench", "full"]).try_map(|s| s.parse::<Size>()))]
    size: Size,
    /// The seed everything is written from.
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Where the scratch folders go (the system's temporary folder when not given); big sizes want a disk.
    #[arg(long, value_name = "DIR", value_hint = clap::ValueHint::DirPath)]
    scratch: Option<PathBuf>,
    /// Write the report as JSON to FILE as well: the build, the machine, the settings, every table.
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
    json: Option<PathBuf>,
}

/// Scenario names with their titles, for the shell's completion.
fn complete_scenario(typed: &std::ffi::OsStr) -> Vec<clap_complete::CompletionCandidate> {
    let typed = typed.to_string_lossy();
    entries()
        .into_iter()
        .filter(|e| vc_complete::starts(e.name, &typed))
        .map(|e| vc_complete::cand(e.name, e.title))
        .collect()
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(Cli::command);
    let cli = Cli::parse();
    let result = match cli.command {
        None => window(None).map(|()| true),
        Some(Cmd::List) => {
            list();
            Ok(true)
        }
        Some(Cmd::Run(args)) if args.headless => headless(&args, cli.color),
        Some(Cmd::Run(args)) => window(Some(&args)).map(|()| true),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            #[expect(clippy::print_stderr, reason = "the binary's one error line")]
            {
                eprintln!("eventfull-scenarios: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

#[expect(clippy::print_stdout, reason = "the binary's output")]
fn list() {
    for e in entries() {
        println!("{:<18} {}", e.name, e.title);
    }
}

/// The scenarios `names` asks for: every one when empty.
fn chosen(names: &[String]) -> anyhow::Result<Vec<&'static ScenarioEntry>> {
    if names.is_empty() {
        return Ok(entries());
    }
    names
        .iter()
        .map(|n| find(n).with_context(|| format!("no scenario {n:?}; `eventfull-scenarios list` names them")))
        .collect()
}

/// Runs `args`' scenarios headless, printing each table; false when one failed.
#[expect(clippy::print_stdout, reason = "the binary's output")]
fn headless(args: &RunArgs, color: vc_ui::ColorFlag) -> anyhow::Result<bool> {
    let chosen = chosen(&args.scenarios)?;
    let names: Vec<&str> = chosen.iter().map(|e| e.name).collect();
    let settings = vec![
        ("size", args.size.to_string()),
        ("seed", args.seed.to_string()),
        ("scenarios", names.join(" ")),
    ];
    let mut bench = Bench::start("eventfull-scenarios", vc_build::build_info!(), &Common { color, json: args.json.clone() }, settings)?;
    println!("{}", bench.header());
    let options = Options { seed: args.seed, size: args.size, scratch: args.scratch.clone() };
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

/// The window: the gallery's frame, on the Scenarios page when `args` names a run.
fn window(args: Option<&RunArgs>) -> anyhow::Result<()> {
    let start = match args {
        Some(a) => Some(Start {
            scenario: chosen(&a.scenarios)?.first().map(|e| e.name.to_owned()).unwrap_or_default(),
            options: Options { seed: a.seed, size: a.size, scratch: a.scratch.clone() },
            run_all: !a.scenarios.is_empty(),
        }),
        None => None,
    };
    if let Some(s) = start.clone() {
        start_with(s);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("eventfull scenarios")
            .with_app_id("eventfull-scenarios")
            .with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    // spirit-level: allow(egui-shared-theme) the scenarios show eventfull_timeline's own theme, as the gallery does
    eframe::run_native(
        "eventfull-scenarios",
        options,
        Box::new(move |cc| {
            let mut settings = Settings::restore(cc.storage);
            if start.is_some() || settings.page.is_empty() {
                PAGE.clone_into(&mut settings.page);
            }
            Ok(Box::new(App { gallery: Gallery::new(settings, cc.wgpu_render_state.clone()) }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("the window: {e}"))
}

/// The gallery's frame in eframe, its settings kept between runs.
struct App {
    gallery: Gallery,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.gallery.ui(ui, frame.info().cpu_usage);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, self.gallery.settings());
    }

    fn on_exit(&mut self) {
        self.gallery.close();
    }
}
