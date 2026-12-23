//! The command-line arguments of `eventfull-project`, one type per command.
//!
//! A command that asks a question of one project or tape is an [Asks]: it names the file and builds the question. The
//! binary registers the commands and prints the answers.

use std::path::{Path, PathBuf};

use clap_complete::ArgValueCompleter;

mod asks;
mod complete;

pub use asks::Asks;

/// The file asked.
#[derive(clap::Args, Debug, Clone)]
pub struct FileArgs {
    /// The project file, or the file of one track of one run
    #[arg(value_name = "PROJECT", value_hint = clap::ValueHint::FilePath)]
    pub project: PathBuf,
}

/// How an answer is written.
#[derive(clap::Args, Debug, Clone, Copy)]
pub struct WriteArgs {
    /// Write the answer as JSON, an object a line
    #[arg(long)]
    pub json: bool,
}

/// How much of a list is given.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct PageArgs {
    /// The most rows, 1000 at most
    #[arg(long, value_name = "N", default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=i64::from(eventfull_query::ROWS_MAX)))]
    pub limit: u32,
    /// Every row there is
    #[arg(long, conflicts_with = "limit")]
    pub all: bool,
    /// Go on after an earlier answer, which names the cursor
    #[arg(long, value_name = "CURSOR")]
    pub cursor: Option<String>,
}

/// A track, and maybe one run of it.
#[derive(clap::Args, Debug, Clone)]
pub struct TrackPick {
    /// The track: its name, or the first digits of its id
    #[arg(add = ArgValueCompleter::new(complete::track))]
    pub track: String,
    #[command(flatten)]
    pub run: RunPick,
}

/// One run of what is asked.
#[derive(clap::Args, Debug, Clone)]
pub struct RunPick {
    /// Only this run, by the first digits of its id
    #[arg(long, value_name = "RUN", add = ArgValueCompleter::new(complete::run))]
    pub run: Option<String>,
}

/// A stretch of time.
#[derive(clap::Args, Debug, Clone)]
pub struct RangeArgs {
    /// Where to start: a tick (1200), 1.5s, 20ms, 0:01:30, +2s after the track's start, or a UTC date
    #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
    pub from: Option<String>,
    /// Where to end, not in the range; written as --from
    #[arg(long, value_name = "TIME", allow_hyphen_values = true)]
    pub to: Option<String>,
}

macro_rules! command {
    ($(#[$doc:meta])* $name:ident { $($(#[$field:meta])* $var:ident: $ty:ty,)* }) => {
        $(#[$doc])*
        #[derive(clap::Args, Debug, Clone)]
        pub struct $name {
            #[command(flatten)]
            pub file: FileArgs,
            $($(#[$field])* pub $var: $ty,)*
            #[command(flatten)]
            pub write: WriteArgs,
        }
    };
}

command! {
    /// What a project or tape is: runs, tracks, clocks, size, format, who wrote it.
    SummaryCommand {}
}
command! {
    /// The tracks: kind, item type, unit, rate, count, span, runs.
    TracksCommand {
        /// Only tracks with this in their name
        #[arg(long, value_name = "TEXT")] name: Option<String>,
        #[command(flatten)] run: RunPick,
        #[command(flatten)] page: PageArgs,
    }
}
command! {
    /// One track in full: definition, clock, and what each of its runs holds.
    TrackCommand { #[command(flatten)] pick: TrackPick, }
}
command! {
    /// The type of a track's items, as a tree and as the file records it.
    TypeCommand {
        #[command(flatten)] pick: TrackPick,
        /// Write this entry of the recorded type as it is kept, not the tree
        #[arg(long, value_name = "ENTRY")] record: Option<u32>,
    }
}
command! {
    /// The runs: who wrote them, their state, their tracks.
    RunsCommand { #[command(flatten)] page: PageArgs, }
}
command! {
    /// One run in full: record, state, notes, settings, tracks.
    RunCommand {
        /// The run, by the first digits of its id
        #[arg(add = ArgValueCompleter::new(complete::run))] run: String,
    }
}
command! {
    /// What a result was made from, whether it is stale and why; without a track every stale result.
    MadeFromCommand {
        /// The result: its name, or the first digits of its id; without it every stale result of the project
        #[arg(add = ArgValueCompleter::new(complete::track))] track: Option<String>,
        #[command(flatten)] run: RunPick,
        #[command(flatten)] page: PageArgs,
    }
}
command! {
    /// The runs a track is shown from, which one owns each stretch, and its holes.
    LayersCommand {
        /// The track: its name, or the first digits of its id
        #[arg(add = ArgValueCompleter::new(complete::track))] track: String,
        #[command(flatten)] range: RangeArgs,
        #[command(flatten)] page: PageArgs,
    }
}
command! {
    /// The clocks, and the maps between them with their error.
    ClocksCommand { #[command(flatten)] page: PageArgs, }
}
command! {
    /// What a track's bytes are used for: columns, codecs, summary levels.
    StorageCommand {
        #[command(flatten)] pick: TrackPick,
        /// All the runs the track is shown from, not only the newest
        #[arg(long, conflicts_with = "run")] every_run: bool,
    }
}
command! {
    /// The items or samples that start in a range, decoded.
    ItemsCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] range: RangeArgs,
        #[command(flatten)] page: PageArgs,
    }
}
command! {
    /// Count, least, most, mean and percentiles of each field or channel over a range.
    StatsCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] range: RangeArgs,
    }
}

/// Say whether a project's state holds every call its entries make.
///
/// Only reads: takes no lock and changes no byte, also while another program writes the project.
#[derive(clap::Args, Debug, Clone)]
pub struct CheckCommand {
    /// The project files
    #[arg(required = true, value_name = "PROJECT", value_hint = clap::ValueHint::AnyPath)]
    pub projects: Vec<PathBuf>,
    /// List every call and object, not the first 20 of each list
    #[arg(long)]
    pub all: bool,
    #[command(flatten)]
    pub write: WriteArgs,
}

/// Answer an agent's questions over MCP on stdin and stdout.
///
/// Only the projects and folders named here can be asked. Nothing is ever written to them.
#[derive(clap::Args, Debug, Clone)]
pub struct McpCommand {
    /// The project files an agent may ask, and folders whose projects it may
    #[arg(required = true, value_name = "PATH", value_hint = clap::ValueHint::AnyPath)]
    pub paths: Vec<PathBuf>,
}

impl FileArgs {
    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.project
    }
}
