//! What is wrong with what the other side sent.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::{Bad, Part};
use ww_tape::{BlockError, DescribeError, ItemNum, SeriesError, TrackNum};

/// The other side broke the contract. The feed ends here: nothing after it can be believed.
#[derive(Debug)]
pub struct Fault {
    /// The track, when it is about one.
    pub track: Option<TrackNum>,
    /// The item that was expected, or the first of the block.
    pub item: Option<ItemNum>,
    /// What is wrong.
    pub why: Wrong,
}

/// What is wrong with a frame, a definition or a block.
#[derive(Debug)]
pub enum Wrong {
    /// The frame by itself.
    Frame(Bad),
    /// The track was not attached, or not defined before its first block.
    NoTrack,
    /// Something came out of its place.
    OutOfPlace {
        /// What.
        what: Place,
        /// The place that was next.
        expected: u64,
        /// The place it names.
        got: u64,
    },
    /// More is held than the limits allow.
    TooMuch {
        /// Of what.
        part: Part,
        /// How much is allowed.
        at_most: u64,
    },
    /// The definition is refused.
    Definition(Box<DescribeError>),
    /// A definition says something else than the one before it.
    Redefined,
    /// The block does not read, or its checksum is wrong.
    Block(BlockError),
    /// What the block or the definition holds does not read, a feed does not carry it, a text in it is not fit to be shown,
    /// a track names an owner that it cannot have, or the maps between clocks changed too often.
    Content(Box<dyn Error + Send + Sync>),
    /// The time grid of the samples does not work out.
    Grid(SeriesError),
    /// It contradicts something said before, or a block its own columns.
    Mismatch(&'static str),
    /// Times go back, or an item starts before a time up to which the track was complete.
    Order,
    /// Something came after the end of its track, or of the feed.
    Ended,
}

/// What came out of place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The bytes of a part.
    Byte,
    /// An item.
    Item,
    /// A count of items that came too late.
    Late,
}

impl Fault {
    pub(crate) fn new(why: Wrong) -> Self {
        Self { track: None, item: None, why }
    }

    pub(crate) fn at(track: TrackNum, item: ItemNum, why: Wrong) -> Self {
        Self { track: Some(track), item: Some(item), why }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(track) = self.track {
            write!(f, "track {}", track.get())?;
            if let Some(item) = self.item {
                write!(f, " item {}", item.get())?;
            }
            f.write_str(": ")?;
        }
        self.why.fmt(f)
    }
}

impl Error for Fault {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.why.source()
    }
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Frame(_) => f.write_str("a bad frame"),
            Self::NoTrack => f.write_str("the track is not attached or not defined"),
            Self::OutOfPlace { what, expected, got } => {
                let what = match what {
                    Place::Byte => "byte",
                    Place::Item => "item",
                    Place::Late => "late count",
                };
                write!(f, "{what} {got} came, {what} {expected} was next")
            }
            Self::TooMuch { part, at_most } => write!(f, "{part}: more than {at_most} held"),
            Self::Definition(_) => f.write_str("a bad definition"),
            Self::Redefined => f.write_str("defined again, and otherwise"),
            Self::Block(_) => f.write_str("a bad block"),
            Self::Content(_) => f.write_str("its content is refused"),
            Self::Grid(e) => write!(f, "the time grid of the samples: {e}"),
            Self::Mismatch(what) => write!(f, "it contradicts {what}"),
            Self::Order => f.write_str("times go back"),
            Self::Ended => f.write_str("it comes after the end"),
        }
    }
}

impl Error for Wrong {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Frame(e) => Some(e),
            Self::Definition(e) => Some(&**e),
            Self::Block(e) => Some(e),
            Self::Content(e) => Some(&**e),
            Self::NoTrack
            | Self::OutOfPlace { .. }
            | Self::TooMuch { .. }
            | Self::Redefined
            | Self::Grid(_)
            | Self::Mismatch(_)
            | Self::Order
            | Self::Ended => None,
        }
    }
}
