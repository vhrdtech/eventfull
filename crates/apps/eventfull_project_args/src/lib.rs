//! The command-line arguments of `ef`, one type per command.
//!
//! A command that asks a question of one project or tape is an [Asks]: it names the file and builds the question. The
//! binary registers the commands and prints the answers.

use std::num::NonZeroU32;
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
    /// The clock of --from, --to and the times shown: its name, or the first digits of its key [default: the track's own]
    #[arg(long, value_name = "CLOCK", add = ArgValueCompleter::new(complete::clock))]
    pub clock: Option<String>,
}

/// A field of the items, or a channel of the samples.
#[derive(clap::Args, Debug, Clone)]
pub struct FieldPick {
    /// The field or channel, as `items` names it; also "(length)" and "(interval)" of items
    #[arg(long, value_name = "FIELD")]
    pub field: Option<String>,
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
    /// Count, rate, least, most, mean, RMS, deviation and percentiles of each field or channel over a range.
    StatsCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] range: RangeArgs,
    }
}
command! {
    /// The shape of a range: count, least, most, mean and RMS in equal buckets of time.
    BucketsCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] field: FieldPick,
        #[command(flatten)] range: RangeArgs,
        /// How many buckets, 1000 at most
        #[arg(long, value_name = "N", default_value_t = 50)] buckets: u32,
    }
}
command! {
    /// How often each value comes: bins of numbers, and the most common values.
    HistogramCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] field: FieldPick,
        #[command(flatten)] range: RangeArgs,
        /// The most bins, 512 at most
        #[arg(long, value_name = "N", default_value_t = 20)] bins: u32,
        /// Bins of one ratio instead of one width
        #[arg(long)] log: bool,
    }
}
command! {
    /// The spectrum of a range of samples: its strongest peaks, its noise floor, its level by band.
    SpectrumCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] field: FieldPick,
        #[command(flatten)] range: RangeArgs,
        /// Samples of a frame, a power of two [default: as fits the range]
        #[arg(long, value_name = "N")] fft: Option<u32>,
        /// The most peaks, 100 at most
        #[arg(long, value_name = "N", default_value_t = 10)] peaks: u32,
        /// The most bands, 1000 at most
        #[arg(long, value_name = "N", default_value_t = 20)] bands: u32,
    }
}
command! {
    /// The items, or stretches of samples, above or below a level, equal to a value or with a text.
    SearchCommand {
        #[command(flatten)] pick: TrackPick,
        #[command(flatten)] field: FieldPick,
        #[command(flatten)] range: RangeArgs,
        /// Values above this
        #[arg(long, value_name = "NUMBER", allow_hyphen_values = true)] above: Option<f64>,
        /// Values below this
        #[arg(long, value_name = "NUMBER", allow_hyphen_values = true)] below: Option<f64>,
        /// This value: a number, 0x1f, true, or a whole text
        #[arg(long, value_name = "VALUE", allow_hyphen_values = true)] equals: Option<String>,
        /// Texts with this in them, in either case
        #[arg(long, value_name = "TEXT")] contains: Option<String>,
        /// Only the first of the items that match one after another
        #[arg(long)] edges: bool,
        /// The least time between two rows, 5ms: matches nearer to each other are one row
        #[arg(long, value_name = "TIME")] gap: Option<String>,
        #[command(flatten)] page: PageArgs,
    }
}
command! {
    /// Two tracks, takes or ranges side by side: what is equal, what one lacks, how far they are apart.
    CompareCommand {
        #[command(flatten)] pick: TrackPick,
        /// The other track [default: the same one]
        #[arg(add = ArgValueCompleter::new(complete::track))] other: Option<String>,
        /// Only this run of the other
        #[arg(long, value_name = "RUN", add = ArgValueCompleter::new(complete::run))] other_run: Option<String>,
        #[command(flatten)] field: FieldPick,
        /// The field or channel of the other [default: the same name]
        #[arg(long, value_name = "FIELD")] other_field: Option<String>,
        #[command(flatten)] range: RangeArgs,
        /// The time of the other, on its own clock, that is put on the start of the range
        #[arg(long, value_name = "TIME", allow_hyphen_values = true)] other_from: Option<String>,
        /// Put the start of the other on the start of the range
        #[arg(long)] align: bool,
        /// Added to the times of the other: -20ms
        #[arg(long, value_name = "LENGTH", allow_hyphen_values = true)] shift: Option<String>,
        /// How far apart two that belong together may be: 50us [default: 1ms for items, half a step for samples]
        #[arg(long, value_name = "LENGTH")] tolerance: Option<String>,
    }
}

/// Say whether a project's state holds every call its entries make.
///
/// Reads every block of the project file, and says where recorded data is damaged. Opening a project does not.
/// It also lists items that a run logged and an older eventfull lost when it recovered the run. It finds them by the records
/// of the run's log: where a trim or a compact removed these, it can't tell.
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

/// What an opening of a project reads: blocks and bytes by step, and what they hold.
///
/// The steps are those of a program that opens it: the project, the list of all its tracks, then one run with its tracks.
/// Each counts what no step before has read. Few blocks matter on a hard disk and over a network.
/// Only reads: takes no lock and changes no byte, also while another program writes the project.
#[derive(clap::Args, Debug, Clone)]
pub struct ReadsCommand {
    /// The project file
    #[arg(value_name = "PROJECT", value_hint = clap::ValueHint::FilePath)]
    pub project: PathBuf,
    /// The run to open last, by the first digits of its id [default: the one begun last]
    #[arg(long, value_name = "RUN", add = ArgValueCompleter::new(complete::run))]
    pub run: Option<String>,
    /// The size of a block in KiB: what the disk or the link gives at once
    #[arg(long, value_name = "KIB", default_value_t = NonZeroU32::new(256).expect("256 is not zero"))]
    pub block: NonZeroU32,
    /// List everything read, not the first 20 rows of each step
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
