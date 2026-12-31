//! Which items, or which stretches of time, of a track match a filter: a result judged in pieces, in any order, and
//! asked over any range (TL-387).
//!
//! - [ItemMatches] names items by their ordinal in a run's track, [SpanMatches] stretches of its clock.
//! - A builder on a worker's thread takes the pieces and gives snapshots: immutable, shared, cheap to clone. A new piece
//!   costs by its own length and leaves every snapshot as it was.
//! - What is asked of a range is its [Verdict], its count, and the next match on either side. It is exact, read from
//!   counts over the whole range and never from a sample.
//!
//! What a result is made from and what is drawn by it are other crates' (`eventfull_filter`, `eventfull_view`).

#![no_std]

extern crate alloc;

mod bits;
mod items;
mod spans;

pub use items::{BLOCKS_MAX, ItemMatches, ItemMatchesBuilder, PIECE_ITEMS_MAX};
pub use spans::{SPANS_MAX, SpanMatches, SpanMatchesBuilder};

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

impl core::error::Error for JudgeError {}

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
