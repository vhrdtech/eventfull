//! The commands that ask one question of one file.

use std::io::{IsTerminal as _, Write as _};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use clap::ArgMatches;
use eventfull_project_args::{
    Asks, ClocksCommand, ItemsCommand, LayersCommand, MadeFromCommand, RunCommand, RunsCommand, StatsCommand, StorageCommand,
    SummaryCommand, TrackCommand, TracksCommand, TypeCommand,
};
use eventfull_query::{Answer, ROWS_MAX, Source};
use vc_ui::Paint;

use crate::registry::{Failed, Registered, parsed};
use crate::render::Page;

/// An answer that takes longer than this is told on a terminal.
const TOLD_AFTER: Duration = Duration::from_secs(2);

macro_rules! asking {
    ($($order:literal $command:ty: $help:literal,)*) => {
        $(inventory::submit! {
            Registered {
                order: $order,
                command: || <$command as clap::Args>::augment_args(
                    clap::Command::new(<$command as Asks>::NAME).after_help(concat!("Examples:\n", $help))
                ),
                run: run::<$command>,
            }
        })*
    };
}

asking! {
    0 SummaryCommand: "  eventfull-project summary capture.wwt",
    1 TracksCommand: "  eventfull-project tracks capture.wwt\n  eventfull-project tracks capture.wwt --name rx --all\n  eventfull-project tracks capture.wwt --run 1f0a22c4    also those not shown",
    2 TrackCommand: "  eventfull-project track capture.wwt rx.level",
    3 TypeCommand: "  eventfull-project type capture.wwt can.frames\n  eventfull-project type capture.wwt can.frames --record 0    an entry as the file keeps it",
    4 RunsCommand: "  eventfull-project runs capture.wwt",
    5 RunCommand: "  eventfull-project run capture.wwt 1f0a22c4",
    6 MadeFromCommand: "  eventfull-project made-from capture.wwt                  every stale result, and why\n  eventfull-project made-from capture.wwt rx.spectrogram   one result: inputs, settings, stale or not",
    7 LayersCommand: "  eventfull-project layers capture.wwt rx.level --from 1s --to 2s",
    8 ClocksCommand: "  eventfull-project clocks capture.wwt",
    9 StorageCommand: "  eventfull-project storage capture.wwt rx.level --every-run",
    10 ItemsCommand: "  eventfull-project items capture.wwt rx.level --from 1.5s --limit 10\n  eventfull-project items capture.wwt rx.level --all --json",
    11 StatsCommand: "  eventfull-project stats capture.wwt rx.level --from 1s --to 2s",
}

fn run<C: Asks>(matches: &ArgMatches) -> Result<u8, Failed> {
    let args: C = parsed(matches)?;
    let page = args.page();
    let all = page.is_some_and(|p| p.all);
    let limit = page.map(|p| if all { ROWS_MAX } else { p.limit });
    let mut cursor = page.and_then(|p| p.cursor.clone());
    let source = told(args.path(), || Source::open(args.path(), env!("CARGO_BIN_NAME"))).map_err(Failed::Asked)?;
    let mut shown = Page::new(Paint::stdout());
    loop {
        let answer = told(args.path(), || source.ask(&args.question(limit, cursor.take()))).map_err(Failed::Asked)?;
        let mut out = std::io::stdout().lock();
        if args.json() {
            writeln!(out, "{}", serde_json::to_string(&answer).map_err(Failed::Json)?)?;
        } else {
            write!(out, "{}", shown.text(&answer))?;
        }
        cursor = next(&answer);
        if !all || cursor.is_none() {
            if let (false, Some(end)) = (args.json(), answer.list_end())
                && let Some(next) = end.next
            {
                let more = end.left.map_or_else(|| "more".to_owned(), |n| format!("{n} more"));
                writeln!(out, "{}", Paint::stdout().dim(&format!("{more}: --all, or --cursor {next}")))?;
            }
            return Ok(0);
        }
    }
}

fn next(answer: &Answer) -> Option<String> {
    answer.list_end()?.next.map(str::to_owned)
}

/// What `work` gives; a terminal is told that `path` is read when it takes long.
fn told<T>(path: &Path, work: impl FnOnce() -> T) -> T {
    let _waiting = std::io::stderr().is_terminal().then(|| Waiting::new(path));
    work()
}

/// Tells on stderr that a file is still read, until it is dropped.
struct Waiting {
    done: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Waiting {
    fn new(path: &Path) -> Self {
        let (done, wait) = channel::<()>();
        let text = format!("reading {}", path.display());
        let thread = std::thread::spawn(move || {
            if wait.recv_timeout(TOLD_AFTER) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                // progress that can't be shown stops nothing
                let mut err = std::io::stderr();
                let _shown = write!(err, "{text}").and_then(|()| err.flush());
                let _ended = wait.recv();
                let _cleared = write!(err, "\r\x1b[K");
            }
        });
        Self { done: Some(done), thread: Some(thread) }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        drop(self.done.take());
        if let Some(thread) = self.thread.take() {
            let _ended = thread.join();
        }
    }
}
