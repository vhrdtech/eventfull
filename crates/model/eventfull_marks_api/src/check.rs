//! What a peer sent, checked before anyone uses it: counts, lengths, kinds, things named once.
//!
//! What needs to know what came before (the order of messages, which ask a page is of) is checked by the receiver.

use std::collections::BTreeSet;
use std::fmt;

use eventfull_core::ANCHORS_MAX;
use eventfull_time::ClockKey;
use shrink_wrap::prelude::*;

use crate::ask::{AskOwned, ClocksOfOwned, LanesOwned, RangesOwned, RunsOfOwned};
use crate::limits::{
    APART_MAX, ASKS_MAX, BUNDLES_MAX, CALL_MAX, CALLED_MAX, CLOCKS_MAX, CONTRACTS_MAX, HASH_MAX, ITEMS_MAX, LANES_MAX, MESSAGE_MAX,
    MOVED_MAX, NAME_MAX, PAGE_ROWS_MAX, QUESTION_MAX, RANGES_MAX, ROWS_MAX, RUNS_MAX, SHOWS_MAX,
};
use crate::message::{CallEndOwned, DownBodyOwned, DownOwned, HelloOwned, MovedOwned, NewAskOwned, RunMovedOwned, UpBodyOwned, UpOwned};
use crate::page::{LanePartOwned, PageOwned, PartOwned, Refusal, UserHeldOwned};

/// What is wrong with a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Bad {
    /// Its bytes are no message.
    Bytes(shrink_wrap::Error),
    /// Something has more, or is larger, than the limits say.
    TooMuch {
        /// What.
        what: What,
        /// How much it is.
        has: usize,
        /// How much it may be.
        max: usize,
    },
    /// Something is named twice.
    Twice(What),
    /// Something points at a place that is not there.
    NoPlace(What),
    /// A kind that this version does not know, where there must be a known one.
    NotKnown(What),
}

/// A part of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum What {
    /// The message.
    Message,
    /// The contracts of a hello.
    Contracts,
    /// The name of a contract.
    Name,
    /// Asks.
    Asks,
    /// The stamps that an ask holds.
    Stamps,
    /// Lanes.
    Lanes,
    /// Projects kept apart.
    Apart,
    /// Clocks.
    Clocks,
    /// Stretches of time.
    Ranges,
    /// Runs.
    Runs,
    /// Types.
    Types,
    /// The hash of a type.
    Hash,
    /// Rows.
    Rows,
    /// Items.
    Items,
    /// The bytes of an item.
    Head,
    /// Anchors of a user item.
    Anchors,
    /// Tracks that moved.
    Moved,
    /// A question.
    Question,
    /// A call.
    Call,
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Message => "message",
            Self::Contracts => "contracts",
            Self::Name => "name of a contract",
            Self::Asks => "asks",
            Self::Stamps => "stamps",
            Self::Lanes => "lanes",
            Self::Apart => "projects kept apart",
            Self::Clocks => "clocks",
            Self::Ranges => "stretches of time",
            Self::Runs => "runs",
            Self::Types => "types",
            Self::Hash => "hash of a type",
            Self::Rows => "rows",
            Self::Items => "items",
            Self::Head => "bytes of an item",
            Self::Anchors => "anchors of a user item",
            Self::Moved => "tracks that moved",
            Self::Question => "question",
            Self::Call => "call",
        })
    }
}

impl fmt::Display for Bad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes(e) => write!(f, "the bytes are no message: {e:?}"),
            Self::TooMuch { what, has, max } => write!(f, "{what}: {has}, at most {max} are taken"),
            Self::Twice(what) => write!(f, "{what}: one is named twice"),
            Self::NoPlace(what) => write!(f, "{what}: one is named that is not there"),
            Self::NotKnown(what) => write!(f, "{what}: of a kind this version does not know"),
        }
    }
}

impl std::error::Error for Bad {}

impl From<shrink_wrap::Error> for Bad {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Bytes(e)
    }
}

fn at_most(what: What, has: usize, max: usize) -> Result<(), Bad> {
    if has > max { Err(Bad::TooMuch { what, has, max }) } else { Ok(()) }
}

fn once<T: Ord>(what: What, all: impl IntoIterator<Item = T>) -> Result<(), Bad> {
    let mut seen = BTreeSet::new();
    if all.into_iter().all(|t| seen.insert(t)) {
        Ok(())
    } else {
        Err(Bad::Twice(what))
    }
}

fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

impl UpOwned {
    /// The message of a window in `bytes`. An ask that is malformed or too large is not the message's fault: it is
    /// taken, and [AskOwned::check] says how it is refused.
    ///
    /// # Errors
    ///
    /// It is no message, or has more of something than a window may send.
    pub fn read(bytes: &[u8]) -> Result<Self, Bad> {
        at_most(What::Message, bytes.len(), size(MESSAGE_MAX.get()))?;
        let up = Self::from_ww_bytes_owned(bytes)?;
        match &up.body {
            UpBodyOwned::Hello(hello) => hello.check()?,
            UpBodyOwned::Want(want) => {
                at_most(What::Asks, want.keep.len().saturating_add(want.asks.len()), ASKS_MAX)?;
                once(What::Asks, want.keep.iter().copied().chain(want.asks.iter().map(|a| a.id)))?;
                want.asks.iter().try_for_each(NewAskOwned::check_held)?;
            }
            UpBodyOwned::Question(q) => at_most(What::Question, q.question.len(), QUESTION_MAX)?,
            UpBodyOwned::Call(c) => at_most(What::Call, c.bytes.len(), CALL_MAX)?,
            // one of a later revision is passed over
            UpBodyOwned::Taken | UpBodyOwned::Stop(_) | UpBodyOwned::Unknown(_) => {}
        }
        Ok(up)
    }
}

impl DownOwned {
    /// The message of a home in `bytes`.
    ///
    /// # Errors
    ///
    /// It is no message, or has more of something than a home may send.
    pub fn read(bytes: &[u8]) -> Result<Self, Bad> {
        at_most(What::Message, bytes.len(), size(MESSAGE_MAX.get()))?;
        let down = Self::from_ww_bytes_owned(bytes)?;
        match &down.body {
            DownBodyOwned::Hello(hello) => hello.check()?,
            DownBodyOwned::Page(page) => page.check()?,
            DownBodyOwned::News(news) => {
                if let MovedOwned::Of(tracks) = &news.tracks {
                    at_most(What::Moved, tracks.len(), MOVED_MAX)?;
                }
                if let RunMovedOwned::Of(runs) = &news.runs {
                    at_most(What::Runs, runs.len(), MOVED_MAX)?;
                }
            }
            DownBodyOwned::Called(called) => match &called.end {
                CallEndOwned::Done { bytes, .. } | CallEndOwned::Refused(bytes) => at_most(What::Call, bytes.len(), CALLED_MAX)?,
                CallEndOwned::NotAllowed | CallEndOwned::Busy | CallEndOwned::Unknown(_) => {}
            },
            // one of a later revision is passed over
            DownBodyOwned::Taken
            | DownBodyOwned::May(_)
            | DownBodyOwned::Question(_)
            | DownBodyOwned::Bye(_)
            | DownBodyOwned::Unknown(_) => {}
        }
        Ok(down)
    }
}

impl HelloOwned {
    fn check(&self) -> Result<(), Bad> {
        at_most(What::Contracts, self.contracts.len(), CONTRACTS_MAX)?;
        self.contracts.iter().try_for_each(|c| at_most(What::Name, c.name.len(), NAME_MAX))?;
        once(What::Contracts, self.contracts.iter().map(|c| &c.name))
    }
}

impl NewAskOwned {
    fn check_held(&self) -> Result<(), Bad> {
        let max = if let AskOwned::Items(items) = &self.ask {
            items.lanes.len()
        } else {
            1
        };
        at_most(What::Stamps, self.held.len(), max)
    }
}

impl AskOwned {
    /// Whether it is an ask that can be answered.
    ///
    /// # Errors
    ///
    /// It names more than the limits say, names something twice, or is of a kind this version does not know.
    pub fn check(&self) -> Result<(), Bad> {
        let rows = |n: u32| at_most(What::Rows, size(n), size(ROWS_MAX.get()));
        match self {
            Self::Project => Ok(()),
            Self::Clocks(ask) => {
                rows(ask.rows.get())?;
                match &ask.clocks {
                    ClocksOfOwned::All => Ok(()),
                    ClocksOfOwned::Of(clocks) => {
                        at_most(What::Clocks, clocks.len(), CLOCKS_MAX)?;
                        once(What::Clocks, clocks)
                    }
                    ClocksOfOwned::Unknown(_) => Err(Bad::NotKnown(What::Clocks)),
                }
            }
            Self::Tracks(ask) => {
                rows(ask.rows.get())?;
                apart(&ask.apart)?;
                ask.lanes.check()
            }
            Self::Runs(ask) => {
                rows(ask.rows.get())?;
                apart(&ask.apart)?;
                ask.lanes.check()?;
                ask.ranges.check()?;
                match &ask.runs {
                    RunsOfOwned::Shown | RunsOfOwned::All => Ok(()),
                    RunsOfOwned::Of(runs) => {
                        at_most(What::Runs, runs.len(), RUNS_MAX)?;
                        once(What::Runs, runs)
                    }
                    RunsOfOwned::Unknown(_) => Err(Bad::NotKnown(What::Runs)),
                }
            }
            Self::User(ask) => {
                rows(ask.rows.get())?;
                ask.lanes.check()?;
                ask.ranges.check()
            }
            Self::Items(ask) => {
                at_most(What::Items, size(ask.items.get()), size(ITEMS_MAX.get()))?;
                apart(&ask.apart)?;
                at_most(What::Lanes, ask.lanes.len(), LANES_MAX)?;
                once(What::Lanes, &ask.lanes)?;
                ask.ranges.check()
            }
            Self::Types(ask) => {
                at_most(What::Types, ask.bundles.len(), BUNDLES_MAX)?;
                ask.bundles.iter().try_for_each(|b| at_most(What::Hash, b.hash.len(), HASH_MAX))?;
                once(What::Types, ask.bundles.iter().map(|b| &b.hash))
            }
            Self::Unknown(_) => Err(Bad::NotKnown(What::Asks)),
        }
    }
}

impl Bad {
    /// How an ask that is bad in this way is refused.
    pub fn refusal(&self) -> Refusal {
        match self {
            Self::TooMuch { .. } => Refusal::TooMuch,
            Self::Bytes(_) | Self::Twice(_) | Self::NoPlace(_) => Refusal::Malformed,
            Self::NotKnown(_) => Refusal::NotKnown,
        }
    }
}

fn apart(projects: &[eventfull_core::ProjectId]) -> Result<(), Bad> {
    at_most(What::Apart, projects.len(), APART_MAX)?;
    once(What::Apart, projects)
}

impl LanesOwned {
    fn check(&self) -> Result<(), Bad> {
        match self {
            Self::All => Ok(()),
            Self::Of(lanes) => {
                at_most(What::Lanes, lanes.len(), LANES_MAX)?;
                once(What::Lanes, lanes)
            }
            Self::Unknown(_) => Err(Bad::NotKnown(What::Lanes)),
        }
    }
}

impl RangesOwned {
    fn check(&self) -> Result<(), Bad> {
        match self {
            Self::All => Ok(()),
            Self::Of(clocks) => {
                at_most(What::Clocks, clocks.len(), CLOCKS_MAX)?;
                once::<ClockKey>(What::Clocks, clocks.iter().map(|c| c.clock))?;
                at_most(What::Ranges, clocks.iter().map(|c| c.ranges.len()).sum(), RANGES_MAX)
            }
            Self::Unknown(_) => Err(Bad::NotKnown(What::Ranges)),
        }
    }
}

impl PageOwned {
    fn check(&self) -> Result<(), Bad> {
        let rows = |n: usize| at_most(What::Rows, n, PAGE_ROWS_MAX);
        match &self.part {
            PartOwned::Same | PartOwned::Refused(_) | PartOwned::Project(_) => Ok(()),
            PartOwned::Clocks(part) => rows(part.clocks.len().saturating_add(part.maps.len())),
            PartOwned::Tracks(tracks) => rows(tracks.len()),
            PartOwned::Runs(runs) => {
                rows(runs.len())?;
                runs.iter().try_for_each(|r| at_most(What::Lanes, r.shows.len(), SHOWS_MAX))
            }
            PartOwned::User(part) => {
                rows(part.items.len())?;
                rows(part.actors.len())?;
                part.items.iter().try_for_each(|row| match &row.item {
                    UserHeldOwned::Here(item) if item.id != row.id => Err(Bad::NoPlace(What::Items)),
                    UserHeldOwned::Here(item) => at_most(What::Anchors, item.anchors.len(), ANCHORS_MAX),
                    UserHeldOwned::TooLarge(_) | UserHeldOwned::Unknown(_) => Ok(()),
                })
            }
            PartOwned::Items(lanes) => {
                at_most(What::Lanes, lanes.len(), LANES_MAX)?;
                once(What::Lanes, lanes.iter().map(|l| l.lane))?;
                let count = |l: &LanePartOwned| l.items.len().saturating_add(l.holes.len());
                rows(lanes.iter().map(count).sum())?;
                lanes.iter().try_for_each(LanePartOwned::check)
            }
            PartOwned::Types(types) => {
                at_most(What::Types, types.len(), BUNDLES_MAX)?;
                once(What::Types, types.iter().map(|t| t.bundle))
            }
            PartOwned::Unknown(_) => Err(Bad::NotKnown(What::Rows)),
        }
    }
}

impl LanePartOwned {
    fn check(&self) -> Result<(), Bad> {
        let count = self.items.len().saturating_add(self.holes.len());
        at_most(What::Runs, self.runs.len(), count.saturating_mul(2))?;
        let there = |place: UNib32| size(place.0) < self.runs.len();
        for item in &self.items {
            if !there(item.run) || !there(item.layer) {
                return Err(Bad::NoPlace(What::Runs));
            }
            at_most(What::Head, item.head.len(), size(item.len.get()))?;
            if item.end < item.start {
                return Err(Bad::NoPlace(What::Items));
            }
        }
        if self.holes.iter().all(|h| there(h.run) && there(h.layer)) {
            Ok(())
        } else {
            Err(Bad::NoPlace(What::Runs))
        }
    }
}
