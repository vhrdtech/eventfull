//! The questions, their arguments and their answers.

use serde::{Deserialize, Serialize};

use crate::buckets::{BucketsAnswer, BucketsArgs};
use crate::check::CheckAnswer;
use crate::clocks::{ClocksAnswer, ClocksArgs};
use crate::compare::{CompareAnswer, CompareArgs};
use crate::histogram::{HistogramAnswer, HistogramArgs};
use crate::items::{ItemsAnswer, ItemsArgs};
use crate::layers::{LayersAnswer, LayersArgs};
use crate::made_from::{MadeFromAnswer, MadeFromArgs, StaleAnswer};
use crate::page::Rows;
use crate::runs::{RunAnswer, RunArgs, RunsAnswer, RunsArgs};
use crate::search::{SearchAnswer, SearchArgs};
use crate::spectrum::{SpectrumAnswer, SpectrumArgs};
use crate::stats::{StatsAnswer, StatsArgs};
use crate::storage::{StorageAnswer, StorageArgs};
use crate::summary::SummaryAnswer;
use crate::track::{TrackAnswer, TrackArgs, TracksAnswer, TracksArgs};
use crate::type_of::{TypeAnswer, TypeArgs};

/// A question with its arguments: `{"question": "tracks", "limit": 10}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "question", rename_all = "kebab-case")]
pub enum Question {
    /// What the project or tape is.
    Summary(NoArgs),
    /// Its tracks.
    Tracks(TracksArgs),
    /// One track in full.
    Track(TrackArgs),
    /// The type of a track's items.
    Type(TypeArgs),
    /// Its runs.
    Runs(RunsArgs),
    /// One run in full.
    Run(RunArgs),
    /// What a result was made from and whether it is stale.
    MadeFrom(MadeFromArgs),
    /// The runs a track is shown from, and where.
    Layers(LayersArgs),
    /// The clocks and the maps between them.
    Clocks(ClocksArgs),
    /// What a track's bytes are used for.
    Storage(StorageArgs),
    /// The items or samples of a range.
    Items(ItemsArgs),
    /// Statistics of a range.
    Stats(StatsArgs),
    /// The shape of a range, in equal buckets of time.
    Buckets(BucketsArgs),
    /// How often each value comes.
    Histogram(HistogramArgs),
    /// The strongest frequencies of a range.
    Spectrum(SpectrumArgs),
    /// Items or samples found by what they hold.
    Search(SearchArgs),
    /// Two ranges, takes or tracks side by side.
    Compare(CompareArgs),
    /// Whether the project's state holds every call, and whether its recorded data is damaged: every block is read.
    Check(NoArgs),
}

/// The arguments of a question that takes none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

/// The answer to a [Question], named by its `answer` field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "answer", rename_all = "kebab-case")]
pub enum Answer {
    /// To [Question::Summary].
    Summary(SummaryAnswer),
    /// To [Question::Tracks].
    Tracks(TracksAnswer),
    /// To [Question::Track].
    Track(Box<TrackAnswer>),
    /// To [Question::Type].
    Type(TypeAnswer),
    /// To [Question::Runs].
    Runs(RunsAnswer),
    /// To [Question::Run].
    Run(RunAnswer),
    /// To [Question::MadeFrom] of a track or run.
    MadeFrom(MadeFromAnswer),
    /// To [Question::MadeFrom] of a whole project: what is stale.
    Stale(StaleAnswer),
    /// To [Question::Layers].
    Layers(LayersAnswer),
    /// To [Question::Clocks].
    Clocks(ClocksAnswer),
    /// To [Question::Storage].
    Storage(StorageAnswer),
    /// To [Question::Items].
    Items(ItemsAnswer),
    /// To [Question::Stats].
    Stats(StatsAnswer),
    /// To [Question::Buckets].
    Buckets(BucketsAnswer),
    /// To [Question::Histogram].
    Histogram(HistogramAnswer),
    /// To [Question::Spectrum].
    Spectrum(SpectrumAnswer),
    /// To [Question::Search].
    Search(SearchAnswer),
    /// To [Question::Compare].
    Compare(Box<CompareAnswer>),
    /// To [Question::Check].
    Check(CheckAnswer),
}

/// What an argument takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArgKind {
    /// A track: its name, or the first digits of its id.
    Track,
    /// A run: the first digits of its id.
    Run,
    /// A clock: its name, or the first digits of its key.
    Clock,
    /// A time or a tick.
    Time,
    /// A whole number.
    Number,
    /// Any number.
    Real,
    /// A text.
    Text,
    /// True or false.
    Flag,
}

/// An argument of a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Arg {
    /// Its name.
    pub name: &'static str,
    /// What it takes.
    pub kind: ArgKind,
    /// Whether the question needs it.
    pub required: bool,
    /// What it says.
    pub about: &'static str,
}

/// A question as a list shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QuestionInfo {
    /// Its name, as in `question`.
    pub name: &'static str,
    /// What it answers.
    pub about: &'static str,
    /// Whether it needs a project: a single tape does not answer it.
    pub project_only: bool,
    /// Its arguments.
    pub args: &'static [Arg],
}

const fn arg(name: &'static str, kind: ArgKind, about: &'static str) -> Arg {
    Arg { name, kind, required: false, about }
}

const fn needed(name: &'static str, kind: ArgKind, about: &'static str) -> Arg {
    Arg { name, kind, required: true, about }
}

const TRACK: Arg = needed("track", ArgKind::Track, "The track: its name, or the first digits of its id");
const RUN: Arg = arg(
    "run",
    ArgKind::Run,
    "Only this run of it, by the first digits of its id; without it the track as it is shown",
);
const CLOCK: Arg = arg(
    "clock",
    ArgKind::Clock,
    "The clock \"from\", \"to\" and the answer's times are on: its name, or the first digits of its key; the answer names the one used",
);
const FIELD: Arg = arg(
    "field",
    ArgKind::Text,
    "The field of the items or the channel of the samples, by its name in \"items\"; also (length) and (interval) of items",
);
const FROM: Arg = arg(
    "from",
    ArgKind::Time,
    "Where the range starts: a tick (1200), 1.5s, 20ms, 0:01:30, +2s after the track's start, or a UTC date",
);
const TO: Arg = arg("to", ArgKind::Time, "Where the range ends, not in it; written as \"from\"");
const LIMIT: Arg = arg("limit", ArgKind::Number, "The most rows of the answer, 50 unless given, 1000 at most");
const CURSOR: Arg = arg("cursor", ArgKind::Text, "Where to go on: \"next\" of the answer before");

const fn info(name: &'static str, about: &'static str, args: &'static [Arg]) -> QuestionInfo {
    QuestionInfo { name, about, project_only: false, args }
}

/// Every question, in the order a person would ask them.
pub const fn questions() -> &'static [QuestionInfo] {
    const ALL: &[QuestionInfo] = &[
        info("summary", "What the project or tape is: runs, tracks, clocks, size, format, who wrote it", &[]),
        info(
            "tracks",
            "The tracks: kind, item type, unit, rate, count, span, runs",
            &[
                arg("name", ArgKind::Text, "Only tracks with this in their name"),
                arg("run", ArgKind::Run, "Only tracks of this run, also those not shown"),
                LIMIT,
                CURSOR,
            ],
        ),
        info("track", "One track in full: its definition, clock, and what each of its runs holds", &[TRACK, RUN]),
        info(
            "type",
            "The type of a track's items as a tree, and as the file records it",
            &[
                TRACK,
                RUN,
                arg(
                    "record",
                    ArgKind::Number,
                    "Also this entry of the recorded type, as it is kept: \"entry\" of the answer is the type's own",
                ),
            ],
        ),
        info("runs", "The runs: who wrote them, their state, their tracks", &[LIMIT, CURSOR]),
        info(
            "run",
            "One run in full: record, state, notes, settings, tracks",
            &[needed("run", ArgKind::Run, "The run: the first digits of its id")],
        ),
        info(
            "made-from",
            "What a result was made from, its settings, whether it is stale and why; without a track every stale result",
            &[
                arg(
                    "track",
                    ArgKind::Track,
                    "The result: its name, or the first digits of its id; without it every stale result of the project",
                ),
                RUN,
                LIMIT,
                CURSOR,
            ],
        ),
        QuestionInfo {
            name: "layers",
            about: "The runs a track is shown from, which one owns each stretch, and its holes",
            project_only: true,
            args: &[TRACK, FROM, TO, CLOCK, LIMIT, CURSOR],
        },
        info("clocks", "The clocks, and the maps between them with their error", &[LIMIT, CURSOR]),
        info(
            "storage",
            "What a track's bytes are used for: columns, codecs, summary levels",
            &[
                TRACK,
                RUN,
                arg("every_run", ArgKind::Flag, "All the runs the track is shown from, not only the newest"),
            ],
        ),
        info(
            "items",
            "The items or samples that start in a range, decoded",
            &[TRACK, RUN, FROM, TO, CLOCK, LIMIT, CURSOR],
        ),
        info(
            "stats",
            "Count, rate, least, most, mean, RMS, deviation and percentiles of each field or channel over a range",
            &[TRACK, RUN, FROM, TO, CLOCK],
        ),
        info(
            "buckets",
            "The shape of a range: count, least, most, mean and RMS in equal buckets of time",
            &[
                TRACK,
                RUN,
                FIELD,
                FROM,
                TO,
                CLOCK,
                arg("buckets", ArgKind::Number, "How many buckets, 50 unless given, 1000 at most"),
            ],
        ),
        info(
            "histogram",
            "How often each value comes: bins of numbers, and the most common values",
            &[
                TRACK,
                RUN,
                FIELD,
                FROM,
                TO,
                CLOCK,
                arg("bins", ArgKind::Number, "The most bins, 20 unless given, 512 at most"),
                arg("log", ArgKind::Flag, "Bins of one ratio instead of one width"),
            ],
        ),
        info(
            "spectrum",
            "The spectrum of a range of samples: its strongest peaks, its noise floor and its level by band",
            &[
                TRACK,
                RUN,
                FIELD,
                FROM,
                TO,
                CLOCK,
                arg("fft", ArgKind::Number, "Samples of a frame, a power of two; as fits the range unless given"),
                arg("peaks", ArgKind::Number, "The most peaks, 10 unless given, 100 at most"),
                arg("bands", ArgKind::Number, "The most bands, 50 unless given, 1000 at most"),
            ],
        ),
        info(
            "search",
            "The items, or the stretches of samples, above or below a level, equal to a value or with a text",
            &[
                TRACK,
                RUN,
                FIELD,
                FROM,
                TO,
                CLOCK,
                arg("above", ArgKind::Real, "Values above this"),
                arg("below", ArgKind::Real, "Values below this"),
                arg("equals", ArgKind::Text, "This value: a number, 0x1f, true, or a whole text"),
                arg("contains", ArgKind::Text, "Texts with this in them, in either case"),
                arg("edges", ArgKind::Flag, "Only the first of the items that match one after another"),
                arg("gap", ArgKind::Text, "The least time between two rows, 5ms: matches nearer to each other are one"),
                LIMIT,
                CURSOR,
            ],
        ),
        info(
            "compare",
            "Two tracks, takes or ranges side by side: what is equal, what one lacks, how far they are apart",
            &[
                TRACK,
                RUN,
                FIELD,
                FROM,
                TO,
                CLOCK,
                arg("other", ArgKind::Track, "The other track; the same one unless given"),
                arg("other_run", ArgKind::Run, "Only this run of the other"),
                arg("other_field", ArgKind::Text, "The field or channel of the other; the same name unless given"),
                arg("other_from", ArgKind::Time, "The time of the other that is put on the start of the range"),
                arg("align", ArgKind::Flag, "Put the start of the other on the start of the range"),
                arg("shift", ArgKind::Text, "Added to the times of the other: -20ms"),
                arg(
                    "tolerance",
                    ArgKind::Text,
                    "How far apart two that belong together may be: 50us; 1ms for items, half a step for samples unless given",
                ),
            ],
        ),
        QuestionInfo {
            name: "check",
            about: "Whether the project's state holds every call its file took, and where recorded data is damaged; reads the whole file",
            project_only: true,
            args: &[],
        },
    ];
    ALL
}

/// Where the list of an answer goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListEnd<'a> {
    /// Rows the answer has.
    pub rows: usize,
    /// Rows after them; none where they are not counted.
    pub left: Option<u64>,
    /// The cursor to ask the next page with; none at the end.
    pub next: Option<&'a str>,
}

impl Answer {
    /// Where the answer's list goes on; none for an answer that comes whole.
    pub fn list_end(&self) -> Option<ListEnd<'_>> {
        fn of<T>(rows: &Rows<T>) -> ListEnd<'_> {
            ListEnd {
                rows: rows.rows.len(),
                left: rows.left,
                next: rows.next.as_deref(),
            }
        }
        Some(match self {
            Self::Tracks(a) => of(&a.tracks),
            Self::Runs(a) => of(&a.runs),
            Self::MadeFrom(a) => of(&a.inputs),
            Self::Stale(a) => of(&a.stale),
            Self::Layers(a) => of(&a.coverage),
            Self::Clocks(a) => of(&a.clocks),
            Self::Items(a) => of(&a.items),
            Self::Search(a) => of(&a.found),
            Self::Summary(_)
            | Self::Track(_)
            | Self::Type(_)
            | Self::Run(_)
            | Self::Storage(_)
            | Self::Stats(_)
            | Self::Buckets(_)
            | Self::Histogram(_)
            | Self::Spectrum(_)
            | Self::Compare(_)
            | Self::Check(_) => {
                return None;
            }
        })
    }
}
