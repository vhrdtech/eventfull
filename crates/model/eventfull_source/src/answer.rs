//! An answer, whole.

use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_marks_api::{
    BundleHeldOwned, ClocksPartOwned, HoleRow, ItemRowOwned, LaneEnd, ProjectFacts, Refusal, RunRowOwned, Stamp, TrackRowOwned,
    UserPartOwned,
};
use eventfull_time::ClockKey;

/// The answer to one ask.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// What it held, for the next ask; None for items, which have one per lane, and for a refusal.
    pub stamp: Option<Stamp>,
    /// The project has more: ask for what comes after the last row.
    pub cut: bool,
    /// What it holds.
    pub held: Held,
}

/// What an [Answer] holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    /// Nothing, and why.
    Refused(Refusal),
    /// The project itself.
    Project(ProjectFacts),
    /// Clocks and maps.
    Clocks(ClocksPartOwned),
    /// What lanes hold.
    Tracks(Vec<TrackRowOwned>),
    /// Runs, and where they show.
    Runs(Vec<RunRowOwned>),
    /// What people and tools wrote.
    User(UserPartOwned),
    /// The items of each lane, in the order of the ask.
    Items(Vec<Arc<LaneHeld>>),
    /// The definition of each type, in the order of the ask.
    Types(Vec<BundleHeldOwned>),
}

/// The items of one lane. One that did not change between two answers is the same [Arc].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneHeld {
    /// The clock of its times; None when the lane gives none.
    pub clock: Option<ClockKey>,
    /// The runs that items and holes name by their place here.
    pub runs: Vec<RunId>,
    /// The items, in order of their start.
    pub items: Vec<ItemRowOwned>,
    /// Where data is missing.
    pub holes: Vec<HoleRow>,
    /// How it ended; never [LaneEnd::More] or [LaneEnd::Same].
    pub end: LaneEnd,
}

impl LaneHeld {
    /// Its stamp, when it was given whole.
    pub fn stamp(&self) -> Option<Stamp> {
        match self.end {
            LaneEnd::Whole(stamp) => Some(stamp),
            _ => None,
        }
    }
}

impl Answer {
    /// The stamps to ask again with: one for the answer, or one for each lane of its items.
    pub fn stamps(&self) -> Vec<Option<Stamp>> {
        match &self.held {
            Held::Items(lanes) => lanes.iter().map(|l| l.stamp()).collect(),
            _ => self.stamp.map(Some).into_iter().collect(),
        }
    }

    /// Whether there is no answer, and why.
    pub fn refused(&self) -> Option<Refusal> {
        match self.held {
            Held::Refused(why) => Some(why),
            _ => None,
        }
    }
}
