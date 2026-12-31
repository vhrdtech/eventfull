//! A lane's filter (TL-387): what matches is drawn as it is, the rest dimmed.
//!
//! The result is made outside the lane, on a worker's thread, by whatever knows the filter's language. It takes one of
//! two forms, by what the lane shows:
//! - [ItemMatches]: the items that match, by run, track and ordinal, for events, spans, states, packets and icons of
//!   events.
//! - [SpanMatches]: the stretches of time that match, on the run's own clock of the track, for sampled series, heat
//!   maps, pictures and icons of a sampled value.
//!
//! A builder takes pieces in any order, the visible window first, and gives snapshots: immutable, shared, cheap to
//! clone. A [LaneFilter] holds one per run, since a lane's layers may be several runs, and is lent to the lane.
//!
//! What a lane draws of a mark, a group, a bar or a column is its [Verdict]: [Match](Verdict::Match) if any item in it
//! matches, else [NotJudged](Verdict::NotJudged) if any is not judged, else [NoMatch](Verdict::NoMatch). It is exact,
//! read from counts over the whole range and never from a sample, so one match in a hundred million items shows.
//!
//! # How long a result stays right
//!
//! - A sealed item never changes and keeps its ordinal while its run exists: after a trim, a prune, an undo or redo of
//!   the run's put, and when the run is resumed. Items a trim dropped are no longer shown, so a lane neither counts
//!   them nor stops at them.
//! - An open item keeps its ordinal once it is final ([stable_items](eventfull_store::TrackSnapshot::stable_items)): a
//!   judge stops there.
//! - Another run, also one that replaces an older one, has a result of its own; without one it is not judged yet.
//! - A state track's items are numbered by tick: a put at an earlier tick than the newest, or a trim, moves the later
//!   numbers. So its result keeps where its first and last item start ([ItemMatchesBuilder::judge_states]). Where they no
//!   longer do, the lane draws the run as not judged and says so ([MatchCount::Items]): the host judges it again. A result
//!   without them is refused ([FilterRefused::NeedsStarts]). A put at the tick of an item judged replaces nothing: it is
//!   an item after it, not judged yet, and moves the later ones.
//! - Clips and other items a person edits belong to no run and take no filter ([FilterRefused::NotFilterable]).
//!
//! A filter is not saved in the [Layout](crate::Layout): the app keeps its text and judges again.

mod bits;
mod items;
mod lane;
mod next;
mod shading;
mod spans;

use std::sync::Arc;

use eventfull_core::RunId;

pub use items::{BLOCKS_MAX, ItemMatches, ItemMatchesBuilder, PIECE_ITEMS_MAX};
pub use lane::{FilterState, ItemPart, LaneParts, MATCH_MIN_PX, MatchCount, Numbering, Shade, TimePart};
pub use next::{MatchEnds, NextMatch, NoMatch, Unjudged, item_matches, stretch_matches};
pub use shading::{ROW_MATCHES_MAX, Shading};
pub use spans::{SPANS_MAX, SpanMatches, SpanMatchesBuilder};

/// The most runs a [LaneFilter] holds a result for.
pub const RUNS_MAX: usize = 4096;

/// What a filter says of a mark, a group, a bar, a column or any range of items or time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict {
    /// Something in it matches.
    Match,
    /// All of it was judged, and nothing matches.
    NoMatch,
    /// Nothing in it matches so far, and some of it is not judged yet.
    NotJudged,
}

impl Verdict {
    /// The verdict of two ranges together.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Match, _) | (_, Self::Match) => Self::Match,
            (Self::NotJudged, _) | (_, Self::NotJudged) => Self::NotJudged,
            (Self::NoMatch, Self::NoMatch) => Self::NoMatch,
        }
    }
}

/// How many items of a range match, were judged, and did not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tally {
    /// Items that match.
    pub matches: u64,
    /// Items judged, those that match and those that did not read among them.
    pub judged: u64,
    /// Items whose field did not read: judged, and no match.
    pub unread: u64,
}

impl Tally {
    /// Takes in the items of `other`.
    pub fn add(&mut self, other: Self) {
        self.matches += other.matches;
        self.judged += other.judged;
        self.unread += other.unread;
    }
}

/// Why a builder refused a piece; it took in nothing of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JudgeError {
    /// A match, or an item that did not read, lies outside what the piece judges.
    Outside,
    /// The piece is longer than [PIECE_ITEMS_MAX]: cut it.
    PieceTooLong {
        /// Its items.
        items: u64,
    },
    /// The result would hold judged items in more than [BLOCKS_MAX] blocks.
    TooManyItems,
    /// The result would hold more than [SPANS_MAX] stretches.
    TooManySpans,
    /// A state track numbers the items judged before otherwise now: judge it again with a new builder.
    Renumbered,
}

impl core::fmt::Display for JudgeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Outside => f.write_str("a match lies outside what the piece judges"),
            Self::PieceTooLong { items } => write!(f, "a piece of {items} items, at most {PIECE_ITEMS_MAX}"),
            Self::TooManyItems => write!(f, "judged items in more than {BLOCKS_MAX} blocks"),
            Self::TooManySpans => write!(f, "more than {SPANS_MAX} stretches"),
            Self::Renumbered => f.write_str("the track's items were numbered anew: judge it again"),
        }
    }
}

impl std::error::Error for JudgeError {}

/// A run's result, in one of the two forms.
#[derive(Debug, Clone, PartialEq)]
pub enum Matches {
    /// Which items match.
    Items(ItemMatches),
    /// Which stretches of time match.
    Spans(SpanMatches),
}

impl From<ItemMatches> for Matches {
    fn from(m: ItemMatches) -> Self {
        Self::Items(m)
    }
}

impl From<SpanMatches> for Matches {
    fn from(m: SpanMatches) -> Self {
        Self::Spans(m)
    }
}

/// Why a [LaneFilter] is not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneFilterError {
    /// More than [RUNS_MAX] runs.
    TooManyRuns,
    /// Two results for one run.
    Twice(RunId),
}

impl core::fmt::Display for LaneFilterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooManyRuns => write!(f, "results for more than {RUNS_MAX} runs"),
            Self::Twice(run) => write!(f, "two results for run {run:?}"),
        }
    }
}

impl std::error::Error for LaneFilterError {}

/// The filter of one lane: a result for each run its track is shown from. A run without one is not judged yet.
///
/// A clone shares the results. Two are equal when they hold the same snapshots of the same runs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneFilter {
    /// By run.
    runs: Arc<[(RunId, Matches)]>,
}

impl LaneFilter {
    /// The filter of a track shown from one run.
    pub fn of(run: RunId, matches: impl Into<Matches>) -> Self {
        Self { runs: Arc::new([(run, matches.into())]) }
    }

    /// The filter of a track shown from several runs. Without any, nothing is judged yet.
    ///
    /// # Errors
    ///
    /// More than [RUNS_MAX] runs, or two results for one.
    pub fn new(runs: impl IntoIterator<Item = (RunId, Matches)>) -> Result<Self, LaneFilterError> {
        let mut runs: Vec<_> = runs.into_iter().take(RUNS_MAX + 1).collect();
        if runs.len() > RUNS_MAX {
            return Err(LaneFilterError::TooManyRuns);
        }
        runs.sort_by_key(|(r, _)| *r);
        for two in runs.windows(2) {
            if let [(a, _), (b, _)] = two
                && a == b
            {
                return Err(LaneFilterError::Twice(*a));
            }
        }
        Ok(Self { runs: runs.into() })
    }

    /// The result of run `run`; None for one not judged yet.
    pub fn run(&self, run: RunId) -> Option<&Matches> {
        let at = self.runs.binary_search_by_key(&run, |(r, _)| *r).ok()?;
        self.runs.get(at).map(|(_, m)| m)
    }

    /// The results, by run.
    pub fn runs(&self) -> &[(RunId, Matches)] {
        &self.runs
    }
}

/// Why a lane takes no filter, or not this one: it is drawn as without a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterRefused {
    /// The lane shows items: it takes [ItemMatches], and a run's result names stretches of time.
    NeedsItems,
    /// The lane shows a sampled value: it takes [SpanMatches], and a run's result names items.
    NeedsSpans,
    /// The lane shows states, numbered by tick, and a run's result does not say where its items start
    /// ([ItemMatchesBuilder::judge_states]).
    NeedsStarts,
    /// The lane shows a sampled value drawn over another lane in the same place: dimming it would dim that lane too.
    DrawnOver,
    /// The lane takes no filter: it shows clips, or it could not be read.
    NotFilterable,
}

impl core::fmt::Display for FilterRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NeedsItems => "This lane shows items: its filter names items, not stretches of time",
            Self::NeedsSpans => "This lane shows a value over time: its filter names stretches of time, not items",
            Self::NeedsStarts => "This lane shows states: its filter must say where the items it judged start",
            Self::DrawnOver => "This lane is drawn over another: in a lane of its own it takes a filter",
            Self::NotFilterable => "This lane takes no filter",
        })
    }
}

impl std::error::Error for FilterRefused {}
