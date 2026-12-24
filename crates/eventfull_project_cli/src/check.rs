//! `check`: whether a project's state holds every call.

use std::io::{IsTerminal as _, Write as _};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::ArgMatches;
use eventfull_core::{Actor, ActorId};
use eventfull_project_args::CheckCommand;
use eventfull_query::CheckAnswer;
use eventfull_store::check::{Step, Verdict, check_told};
use eventfull_store::{ProjectOptions, StoreOptions};
use serde_json::json;
use vc_ui::Paint;

use crate::registry::{Failed, Registered, parsed};
use crate::report;

const HELP: &str = "Examples:
  eventfull-project check capture.wwt          whole, damaged or can't be told, and what is lacking
  eventfull-project check --all capture.wwt    every call and object, however many
  eventfull-project check *.wwt                several projects, a verdict each

Exit codes:
  0  whole: the state holds every call the project ever took
  1  damaged: the state lacks calls, or differs from what the calls make
  2  can't be told: the first pieces are gone (trimmed, pruned), entries are damaged or written by a newer eventfull
  3  not checked: no such file, or no project
Of several projects the worst counts: 1, then 3, then 2.

This is the check of the whole project file; stream files beside it are not read. Opening a project reads no recorded data, so damage in it shows there only when
it is read; here it is told as \"recorded data is damaged\". It changes no exit code: no call is missing.";

inventory::submit! {
    Registered {
        order: 17,
        command: || <CheckCommand as clap::Args>::augment_args(clap::Command::new("check").after_help(HELP)),
        run,
    }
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

fn run(matches: &ArgMatches) -> Result<u8, Failed> {
    let args: CheckCommand = parsed(matches)?;
    let mut worst = Outcome::Whole;
    for project in &args.projects {
        worst = worst.max(checked(project, &args)?);
    }
    Ok(worst.code())
}

/// Checks the project at `path` and prints what was found.
fn checked(path: &Path, args: &CheckCommand) -> Result<Outcome, Failed> {
    // names itself as the machine, no person: nothing is written
    let actor = Actor { id: ActorId(0), session: 0 };
    let options = StoreOptions::new(ProjectOptions::new(actor, env!("CARGO_BIN_NAME")));
    let mut progress = Progress::new(path);
    let found = check_told(path, &options, &mut |step| progress.tell(step));
    progress.done();
    let mut out = std::io::stdout().lock();
    let project = path.display().to_string();
    match found {
        Ok(c) => {
            if args.write.json {
                writeln!(out, "{}", json!({ "project": project, "check": CheckAnswer::from(&c) }))?;
            } else {
                write!(out, "{}", report::report(path, &c, args.all, Paint::stdout()))?;
            }
            Ok(match c.verdict() {
                Verdict::Whole => Outcome::Whole,
                Verdict::Damaged { .. } => Outcome::Damaged,
                Verdict::Undecidable => Outcome::Undecidable,
            })
        }
        Err(e) => {
            if args.write.json {
                writeln!(out, "{}", json!({ "project": project, "error": e.to_string() }))?;
            }
            let why = e.to_string();
            let said = vc_ui::escape(&why);
            let mut err = std::io::stderr().lock();
            writeln!(err, "{} {project}: {said}", Paint::stderr().err("not checked"))?;
            Ok(Outcome::NotChecked)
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
