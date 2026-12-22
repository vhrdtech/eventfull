//! `eventfull-project`: looks after eventfull project files, from the command line. The work is
//! `eventfull_store::check`'s; this parses, tells how far it is and prints.

use std::io::{IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{CommandFactory as _, Parser, Subcommand};
use eventfull_core::{Actor, ActorId};
use eventfull_store::check::{Step, Verdict, check_told};
use eventfull_store::{ProjectOptions, StoreOptions};

mod report;

const EXAMPLES: &str = "Examples:
  eventfull-project check capture.wwt          whole, damaged or can't be told, and what is lacking
  eventfull-project check --all capture.wwt    every call and object, however many
  eventfull-project check *.wwt                several projects, a verdict each

Exit codes of check:
  0  whole: the state holds every call the project ever took
  1  damaged: the state lacks calls, or differs from what the calls make
  2  can't be told: the first pieces are gone (trimmed, pruned), entries are damaged or written by a newer eventfull
  3  not checked: no such file, or no project
Of several projects the worst counts: 1, then 3, then 2.";

/// Looks after eventfull project files.
#[derive(Parser, Debug)]
#[command(name = "eventfull-project", version = vc_build::version!(), after_help = EXAMPLES)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Say whether a project's state holds every call its entries make.
    ///
    /// Only reads: takes no lock and changes no byte, also while another program writes the project.
    #[command(after_help = EXAMPLES)]
    Check {
        /// The project files, or folders of pieces
        #[arg(required = true, value_name = "PROJECT", value_hint = clap::ValueHint::AnyPath)]
        projects: Vec<PathBuf>,
        /// List every call and object, not the first 20 of each list
        #[arg(long)]
        all: bool,
    },
}

/// Told on stderr this often on a terminal.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);

/// How a project came out, the worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Whole,
    Undecidable,
    NotChecked,
    Damaged,
}

impl Outcome {
    fn code(self) -> u8 {
        match self {
            Self::Whole => 0,
            Self::Damaged => 1,
            Self::Undecidable => 2,
            Self::NotChecked => 3,
        }
    }
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(Cli::command);
    let cli = vc_ui::parse::<Cli>();
    match &cli.command {
        Command::Check { projects, all } => {
            let worst = projects.iter().map(|p| checked(p, *all)).max();
            ExitCode::from(worst.map_or(0, Outcome::code))
        }
    }
}

/// Checks the project at `path` and prints what was found.
#[expect(clippy::print_stdout, clippy::print_stderr, reason = "the binary's output and its error line")]
fn checked(path: &Path, all: bool) -> Outcome {
    // names itself as the machine, no person: nothing is written
    let actor = Actor { id: ActorId(0), session: 0 };
    let options = StoreOptions::new(ProjectOptions::new(actor, env!("CARGO_BIN_NAME")));
    let mut progress = Progress::new(path);
    let found = check_told(path, &options, &mut |step| progress.tell(step));
    progress.done();
    match found {
        Ok(c) => {
            print!("{}", report::report(path, &c, all, vc_ui::Paint::stdout()));
            match c.verdict() {
                Verdict::Whole => Outcome::Whole,
                Verdict::Damaged { .. } => Outcome::Damaged,
                Verdict::Undecidable => Outcome::Undecidable,
            }
        }
        Err(e) => {
            eprintln!("{} {}: {e}", vc_ui::Paint::stderr().err("not checked"), path.display());
            Outcome::NotChecked
        }
    }
}

/// How far a check is, on stderr: a line kept up to date on a terminal, else a line a step.
struct Progress<'a> {
    path: &'a Path,
    live: bool,
    told: Option<Instant>,
    reading: bool,
}

impl<'a> Progress<'a> {
    fn new(path: &'a Path) -> Self {
        Self {
            path,
            live: std::io::stderr().is_terminal(),
            told: None,
            reading: false,
        }
    }

    fn tell(&mut self, step: Step) {
        let text = match step {
            Step::Read { read, of } if self.live => {
                if self.told.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
                    return;
                }
                let percent = read.saturating_mul(100) / of.max(1);
                format!("reading {}: {percent} % of {}", self.path.display(), report::bytes(of))
            }
            Step::Read { of, .. } => {
                if std::mem::replace(&mut self.reading, true) {
                    return;
                }
                format!("reading {}, {}", self.path.display(), report::bytes(of))
            }
            Step::Replay => format!("comparing {}", self.path.display()),
            _ => return,
        };
        self.told = Some(Instant::now());
        // progress that can't be shown stops nothing
        let mut err = std::io::stderr().lock();
        let _shown = if self.live {
            write!(err, "\r\x1b[K{text}").and_then(|()| err.flush())
        } else {
            writeln!(err, "{text}")
        };
    }

    fn done(&self) {
        if self.live {
            let _shown = write!(std::io::stderr().lock(), "\r\x1b[K");
        }
    }
}
