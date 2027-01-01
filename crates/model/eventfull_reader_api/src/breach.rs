//! How the other side broke the contract of readers.

use core::fmt;

use eventfull_table_api::Breach;
#[cfg(feature = "std")]
use eventfull_table_api::JobErrorOwned;
use eventfull_time::Tick;
use ww_tape::{ClockNum, ItemNum, TrackNum};

use crate::Ask;

/// How the other side broke the contract. No variant holds a text of the other side, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadBreach {
    /// In what every contract of tables has.
    Table(Breach),
    /// The module asks for no bytes, for more than [ASK_BYTES_MAX](crate::ASK_BYTES_MAX), or past the end of the file.
    Ask {
        /// What it asks for.
        ask: Ask,
        /// The bytes of the file.
        size: u64,
    },
    /// The module reads the file over and over, see [PASSES_MAX](crate::PASSES_MAX).
    AskedTooMuch {
        /// The most it may ask for in all.
        max: u64,
    },
    /// The host gives other bytes than those asked for.
    Given {
        /// How many it gives.
        given: u64,
        /// How many were asked for.
        asked: u64,
    },
    /// The name of the file is none, or has a folder in it.
    FileName,
    /// In the recordings and their feed.
    Feed(FeedBreach),
}

/// How the other side broke the contract with a recording or its feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FeedBreach {
    /// The module opens a recording that is not the next one that the host wants.
    NotDue {
        /// Its place in the file.
        recording: u16,
    },
    /// No feed runs for what comes, or it runs already.
    NoFeed,
    /// The number of an attach is not above that of the one before.
    Attach {
        /// The number.
        number: u32,
        /// The one before.
        before: u32,
    },
    /// The count of the frames taken goes back, or goes on after the end.
    Taken {
        /// The count.
        taken: u64,
        /// The one before.
        before: u64,
    },
    /// The module waits for frames that it asked for before, that it cannot have sent, or that will never come.
    Room {
        /// The count it waits for.
        until: u64,
        /// The count it waited for before.
        before: u64,
        /// The highest it may wait for.
        most: u64,
    },
    /// The frames that the module waits for were not taken.
    Unmet {
        /// The count it waits for.
        until: u64,
        /// The frames taken.
        taken: u64,
    },
    /// The module sends no frame and waits for one to be taken, see [FRAME_WAIT_MAX](crate::FRAME_WAIT_MAX).
    Silent {
        /// The count it waits for.
        until: u64,
        /// The frames taken.
        taken: u64,
    },
    /// A clock is defined that the file was not said to have, or in another way.
    Clock {
        /// Its number.
        clock: ClockNum,
    },
    /// A track is not what was said.
    Track {
        /// Its number.
        track: TrackNum,
        /// What is wrong with it.
        how: TrackBreach,
    },
    /// A recording is called over, or passed over, before all of it came.
    NotWhole {
        /// Its place in the file.
        recording: u16,
    },
    /// A track has fewer items than the file states, and nothing says why.
    Short {
        /// The recording's place in the file.
        recording: u16,
        /// The track.
        track: TrackNum,
    },
    /// A track is said to be short that is not, or no reason is there for it.
    Excuse {
        /// The recording's place in the file.
        recording: u16,
        /// The track.
        track: TrackNum,
    },
}

/// What is wrong with a track in the feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrackBreach {
    /// Nobody asked for it.
    Unasked,
    /// Its definition is not the one that was said.
    Definition,
    /// Something of it comes before its definition.
    Undefined,
    /// Something of it comes after its end.
    Over,
    /// Its items do not follow on each other.
    Order {
        /// The number that comes.
        item: ItemNum,
        /// The number that was due.
        next: ItemNum,
    },
    /// A gap or a block has no items.
    Empty,
    /// The number or the time of an item is too large.
    Range,
    /// It has more items than the file states.
    TooMany {
        /// What the file states.
        stated: u64,
    },
    /// It ended before all of it came.
    Unfinished,
    /// Levels come for a track that is no bank of digital signals, or items, samples or a count of lost ones for a bank.
    Kind,
    /// The levels of a bank cover no time, or a time before that up to which it came already.
    Time {
        /// The first tick of them.
        from: Tick,
        /// The tick after their last one.
        to: Tick,
    },
}

impl fmt::Display for FeedBreach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDue { recording } => write!(f, "recording {recording} is opened and was not due"),
            Self::NoFeed => f.write_str("something of a recording comes while no feed runs for it"),
            Self::Attach { number, before } => write!(f, "the attach has the number {number}, not above {before}"),
            Self::Taken { taken, before } => write!(f, "{taken} frames are counted as taken after {before}"),
            Self::Room { until, before, most } => write!(f, "it waits for frame {until}, which must be above {before} and at most {most}"),
            Self::Unmet { until, taken } => write!(f, "{taken} frames were taken where {until} are waited for"),
            Self::Silent { until, taken } => write!(f, "no frame came for too long: {taken} were taken and {until} promised"),
            Self::Clock { clock } => write!(f, "clock {} is not as it was said", clock.get()),
            Self::Track { track, how } => write!(f, "track {}: {how}", track.get()),
            Self::NotWhole { recording } => write!(f, "recording {recording} did not come whole"),
            Self::Short { recording, track } => {
                write!(f, "track {} of recording {recording} is shorter than stated and nothing says why", track.get())
            }
            Self::Excuse { recording, track } => {
                write!(f, "track {} of recording {recording} is said to be short without a reason", track.get())
            }
        }
    }
}

impl fmt::Display for TrackBreach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unasked => f.write_str("nobody asked for it"),
            Self::Definition => f.write_str("its definition is not the one that was said"),
            Self::Undefined => f.write_str("it comes before its definition"),
            Self::Over => f.write_str("it goes on after its end"),
            Self::Order { item, next } => write!(f, "item {} where {} is due", item.get(), next.get()),
            Self::Empty => f.write_str("a gap or a block has no items"),
            Self::Range => f.write_str("the number or the time of an item is too large"),
            Self::TooMany { stated } => write!(f, "more than the {stated} items that the file states"),
            Self::Unfinished => f.write_str("it ended before all of it came"),
            Self::Kind => f.write_str("what comes is of another kind than the track"),
            Self::Time { from, to } => write!(f, "levels from tick {} to {} do not follow those before", from.0, to.0),
        }
    }
}

impl core::error::Error for FeedBreach {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Track { how, .. } => Some(how),
            _ => None,
        }
    }
}

impl core::error::Error for TrackBreach {}

impl From<FeedBreach> for ReadBreach {
    fn from(breach: FeedBreach) -> Self {
        Self::Feed(breach)
    }
}

impl fmt::Display for ReadBreach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table(breach) => breach.fmt(f),
            Self::Ask { ask, size } => write!(f, "{} bytes at {} asked for of a file of {size}", ask.len, ask.at),
            Self::AskedTooMuch { max } => write!(f, "more than {max} bytes asked for: the file is read over and over"),
            Self::Given { given, asked } => write!(f, "{given} bytes given where {asked} were due"),
            Self::FileName => f.write_str("the name of the file cannot be used"),
            Self::Feed(breach) => breach.fmt(f),
        }
    }
}

impl core::error::Error for ReadBreach {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Table(breach) => Some(breach),
            Self::Feed(breach) => Some(breach),
            _ => None,
        }
    }
}

impl From<Breach> for ReadBreach {
    fn from(breach: Breach) -> Self {
        Self::Table(breach)
    }
}

#[cfg(feature = "std")]
impl From<ReadBreach> for JobErrorOwned {
    /// What a module answers a host that broke the contract.
    fn from(breach: ReadBreach) -> Self {
        Self::BadCall { reason: format!("The app broke the contract: {breach}.") }
    }
}
