//! Why items cannot be written into a feed.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::Bad;
use eventfull_time::Tick;
use ww_tape::{DescribeError, ItemNum, TrackNum};

use crate::carrier::Broken;
use crate::cut::CutError;
use crate::form::FormError;
use crate::levels::WantedError;
use crate::sender::SendError;

/// Why a [FeedWriter](super::FeedWriter) did not write.
#[derive(Debug)]
pub enum WriteError {
    /// The link broke. The feed goes on over a new one.
    Broken(Broken),
    /// The feed stands still since an earlier error, until it goes on over a new link. Or it finishes, and what is written
    /// now would not go.
    Stopped,
    /// It is more than the other side takes, or empty.
    Refused(Bad),
    /// The items do not go into blocks.
    Cut(CutError),
    /// The definition does not encode.
    Encode(shrink_wrap::Error),
    /// The definition contradicts itself, or names what is not defined.
    Definition(Box<DescribeError>),
    /// A text of the definition is not one to show: too long, or with characters that mislead who reads it. Only an output
    /// is refused for that.
    Text(Box<dyn Error + Send + Sync>),
    /// The track is of a kind that a feed does not carry.
    Form(FormError),
    /// The same clock, map or track was defined before, and otherwise.
    Redefined,
    /// What was written does not fit the track.
    Track {
        /// The track.
        track: TrackNum,
        /// The number of its next item.
        item: ItemNum,
        /// What is wrong.
        why: Misuse,
    },
    /// The other side goes on after items that were never sent.
    Ahead {
        /// The track.
        track: TrackNum,
        /// Where it wants to go on.
        asked: ItemNum,
    },
    /// The other side goes on before items that it took, which are not kept any more.
    Gone {
        /// The track.
        track: TrackNum,
        /// Where it wants to go on.
        asked: ItemNum,
    },
    /// The other side goes on with a bank after a time that was never sent.
    AheadInTime {
        /// The track.
        track: TrackNum,
        /// Where it wants to go on.
        asked: Tick,
    },
    /// The other side goes on with a bank before a time up to which it took it, which is not kept any more.
    GoneInTime {
        /// The track.
        track: TrackNum,
        /// Where it wants to go on; None for the beginning.
        asked: Option<Tick>,
    },
    /// The other side wants signals that cannot be picked.
    Wanted(WantedError),
}

/// How a write does not fit its track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Misuse {
    /// The track is not defined.
    NotDefined,
    /// The track has ended, in another way where it is ended again.
    Ended,
    /// The feed finishes, and the track has not ended.
    NotEnded,
    /// The track is of the other kind, or its numbers are of another type.
    Kind,
    /// The item has what the track does not keep: an end apart from its start, flags or relations. Or it lacks relations.
    Columns,
    /// The numbers end within a sample.
    Uneven,
    /// No stretch of samples was started.
    NoStretch,
    /// The item starts before the one before it, before a time up to which the track is complete, or after its own end.
    /// Or a relation that never decreases does, in an output. Or samples start on another grid within a period after the
    /// last one. Or a batch of a bank does not start where the bank is known up to, or has something outside its time.
    Order,
    /// The gap does not start at the next item.
    Gap,
    /// The track begins at another number than its next item, and items were written.
    Begun,
    /// Item numbers or ticks go past the last one, or the samples begin before their grid does.
    Overflow,
    /// The item alone is too large for a block that the other side takes. Only an output is refused for that: an input
    /// has a gap there.
    TooLarge,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Broken(_) => f.write_str("the feed cannot send"),
            Self::Stopped => f.write_str("the feed stands still since an earlier error, or it finishes"),
            Self::Refused(_) => f.write_str("the other side does not take it"),
            Self::Cut(_) => f.write_str("the items do not go into blocks"),
            Self::Encode(_) => f.write_str("the definition does not encode"),
            Self::Definition(_) => f.write_str("a bad definition"),
            Self::Text(_) => f.write_str("a text of the definition cannot be shown"),
            Self::Form(_) => f.write_str("a feed does not carry the track"),
            Self::Redefined => f.write_str("defined again, and otherwise"),
            Self::Track { track, item, why } => write!(f, "track {} item {}: {why}", track.get(), item.get()),
            Self::Ahead { track, asked } => write!(f, "track {}: item {} was asked for and never sent", track.get(), asked.get()),
            Self::Gone { track, asked } => write!(f, "track {}: item {} was asked for again after it was taken", track.get(), asked.get()),
            Self::AheadInTime { track, asked } => write!(f, "track {}: tick {} was asked for and never sent", track.get(), asked.0),
            Self::GoneInTime { track, asked: Some(asked) } => {
                write!(f, "track {}: tick {} was asked for again after it was taken", track.get(), asked.0)
            }
            Self::GoneInTime { track, asked: None } => {
                write!(f, "track {}: its beginning was asked for again after it was taken", track.get())
            }
            Self::Wanted(_) => f.write_str("the other side wants signals that cannot be picked"),
        }
    }
}

impl fmt::Display for Misuse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotDefined => "the track is not defined",
            Self::Ended => "the track has ended",
            Self::Begun => "the track has items, and begins at another one",
            Self::NotEnded => "the feed finishes before the track ended",
            Self::Kind => "the track is of another kind",
            Self::Columns => "the track does not keep what the item has, or keeps what it lacks",
            Self::Uneven => "the numbers end within a sample",
            Self::NoStretch => "no stretch of samples was started",
            Self::Order => "its times or relations go back",
            Self::Gap => "the gap does not start at the next item",
            Self::Overflow => "past the last item number or tick, or before the grid",
            Self::TooLarge => "the item is too large for a block",
        })
    }
}

impl Error for WriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Broken(e) => Some(e),
            Self::Refused(e) => Some(e),
            Self::Cut(e) => Some(e),
            Self::Encode(e) => Some(e),
            Self::Definition(e) => Some(&**e),
            Self::Text(e) => Some(&**e),
            Self::Form(e) => Some(e),
            Self::Wanted(e) => Some(e),
            Self::Stopped
            | Self::Redefined
            | Self::Track { .. }
            | Self::Ahead { .. }
            | Self::Gone { .. }
            | Self::AheadInTime { .. }
            | Self::GoneInTime { .. } => None,
        }
    }
}

impl From<SendError<Self>> for WriteError {
    fn from(e: SendError<Self>) -> Self {
        match e {
            SendError::Source(e) => e,
            SendError::Supply(bad) => Self::Refused(bad),
            SendError::Broken(broken) => Self::Broken(broken),
            SendError::Stopped => Self::Stopped,
        }
    }
}
