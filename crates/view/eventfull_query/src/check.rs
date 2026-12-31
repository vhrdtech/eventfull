//! A project's state against its calls, as `ef check` tells it.

use eventfull_store::check::{CallAt, Check, LostWhy, ObjectKind, Verdict};
use serde::Serialize;

use crate::error::QueryError;
use crate::source::{Source, read_options};
use crate::text;

/// The most rows of each list; how many there are is told beside it.
const LISTED_MAX: usize = 100;

/// The answer to the question `check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckAnswer {
    /// `whole`, `damaged` or `undecidable`.
    pub verdict: &'static str,
    /// Whether a damaged project's file still holds every call.
    pub repairable: bool,
    /// The calls the state lacks.
    pub calls_lacking: u64,
    /// The calls the file holds.
    pub calls: u64,
    /// The pieces of the file.
    pub pieces: u64,
    /// Calls no index lists: older programs pass over them.
    pub calls_unlisted: u64,
    /// Places with damaged recorded data, where no call is missing: found in every track of the project file,
    /// read before or not, not in the stream files beside it. The verdict is about the calls alone.
    pub damaged_data: u64,
    /// Indexes of the file that do not read, no data lost with them. A compact writes them again.
    pub damaged_indexes: u64,
    /// Items that runs logged and no read shows, though their records are in the file: an eventfull of 0.80.0 or later,
    /// before the fix, recovered the run without them. Nothing repairs it, and the verdict is not about it. A file that no
    /// longer holds the log's records, after a trim say, tells nothing of them. The first of them.
    pub lost_items: Vec<LostTrackItems>,
    /// How many such losses there are, a track of a run each time.
    pub lost_items_count: u64,
    /// Runs of an older build whose clock, or a map from it, was defined differently again by a run it shares the clock
    /// with: their times may be wrong. The first of them.
    pub clocks_redefined: Vec<String>,
    /// How many such runs there are.
    pub clocks_redefined_count: u64,
    /// How many objects of each kind the calls make and the states hold.
    pub kinds: Vec<CheckedKind>,
    /// The calls a state lacks, by run.
    pub lacking: Vec<LackingCalls>,
    /// How many objects differ from what the calls make them.
    pub differing: u64,
    /// Calls a person must decide about, the first of them.
    pub conflicts: Vec<String>,
    /// How many such calls there are.
    pub conflicts_count: u64,
    /// Why the check can not say the project is whole.
    pub undecided: Vec<String>,
    /// How many times the project was compacted.
    pub compacts: u64,
}

/// Logged items of one track of a run that no read shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LostTrackItems {
    /// The run.
    pub run: String,
    /// The track's id, as 16 hex digits.
    pub track: String,
    /// How many items.
    pub items: u64,
    /// The earliest and the latest start among them, in ticks of the track's clock.
    pub first: i64,
    pub last: i64,
    /// The first and the last of their numbers, which other items have now. None where the items are in no chunk and more
    /// than a reader keeps.
    pub numbers: Option<(u64, u64)>,
    /// How many of the items under these numbers show twice.
    pub twice: u64,
}

/// The objects of one kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckedKind {
    /// The kind: `run`, `put`, `item`.
    pub kind: &'static str,
    /// How many the calls make.
    pub from_calls: u64,
    /// How many the state in the file holds; none where the file holds no state.
    pub in_file: Option<u64>,
    /// How many the state holds that an open reads; none where the open is refused.
    pub when_opened: Option<u64>,
}

/// The calls a state lacks on one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LackingCalls {
    /// The run's id; none for the project itself.
    pub run: Option<String>,
    /// How many.
    pub count: u64,
    /// Whether `calls` are those lacking, not only what they may be.
    pub known: bool,
    /// The calls, the first of them.
    pub calls: Vec<String>,
}

pub(crate) fn answer(source: &Source) -> Result<CheckAnswer, QueryError> {
    let question = "check";
    if source.is_tape() {
        return Err(QueryError::NeedsProject { question });
    }
    let path = source.path().ok_or(QueryError::NeedsFile { question })?;
    Ok(CheckAnswer::from(&eventfull_store::check::check(&path, &read_options("eventfull_query"))?))
}

impl From<&Check> for CheckAnswer {
    fn from(check: &Check) -> Self {
        let (verdict, repairable, calls_lacking) = match check.verdict() {
            Verdict::Whole => ("whole", false, 0),
            Verdict::Damaged { calls, repairable } => ("damaged", repairable, calls),
            Verdict::Undecidable => ("undecidable", false, 0),
        };
        let kinds = check.objects.iter().map(|o| CheckedKind {
            kind: kind(o.kind),
            from_calls: o.made,
            in_file: o.in_file,
            when_opened: o.when_opened,
        });
        let lacking = check.lacks.iter().take(LISTED_MAX).map(|l| LackingCalls {
            run: l.run.map(|r| eventfull_store::layout::run_name(&r)),
            count: l.calls(),
            known: l.known(),
            calls: l.among.iter().take(LISTED_MAX).map(call).collect(),
        });
        let conflicts = check.conflicts.iter().take(LISTED_MAX);
        let redefined = check.clocks_redefined.iter().take(LISTED_MAX);
        Self {
            verdict,
            repairable,
            calls_lacking,
            calls: check.entries,
            pieces: check.pieces as u64,
            calls_unlisted: check.unlisted,
            damaged_data: check.damaged_data,
            damaged_indexes: check.damaged_indexes,
            lost_items: check.lost_items.iter().take(LISTED_MAX).map(LostTrackItems::of).collect(),
            lost_items_count: check.lost_items.len() as u64,
            clocks_redefined: redefined.map(eventfull_store::layout::run_name).collect(),
            clocks_redefined_count: check.clocks_redefined.len() as u64,
            kinds: kinds.collect(),
            lacking: lacking.collect(),
            differing: check.differs.len() as u64,
            conflicts: conflicts.map(|c| format!("{}: {}", call(&c.call), text::line(&c.why))).collect(),
            conflicts_count: check.conflicts.len() as u64,
            undecided: check.undecided.iter().take(LISTED_MAX).map(|u| text::line(&u.to_string())).collect(),
            compacts: check.compacts.len() as u64,
        }
    }
}

impl LostTrackItems {
    fn of(l: &eventfull_store::check::LostItems) -> Self {
        let (numbers, twice) = match &l.why {
            LostWhy::NumbersReused { numbers, twice } => (Some((numbers.start, numbers.end.saturating_sub(1))), *twice),
            _ => (None, 0),
        };
        Self {
            run: eventfull_store::layout::run_name(&l.run),
            track: format!("{:016x}", l.track.0),
            items: l.items,
            first: l.first.0,
            last: l.last.0,
            numbers,
            twice,
        }
    }
}

fn call(c: &CallAt) -> String {
    format!(
        "{} at {}, call {}",
        text::name(&c.call),
        eventfull_export::utc_of_wall(c.wall),
        c.place.unwrap_or(c.entry)
    )
}

fn kind(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Run => "run",
        ObjectKind::Put => "put",
        ObjectKind::Cut => "cut",
        ObjectKind::Item => "item",
        ObjectKind::Segment => "clock-segment",
        ObjectKind::Pin => "pin",
        ObjectKind::File => "file",
        ObjectKind::Actor => "actor",
        ObjectKind::Reference => "reference",
        ObjectKind::Copy => "copy",
        ObjectKind::Attachment => "attachment",
        ObjectKind::Path => "path",
        ObjectKind::KeepRule => "keep-rule",
        ObjectKind::KeptStretch => "kept-stretch",
        ObjectKind::Hole => "dropped",
        _ => "other",
    }
}
