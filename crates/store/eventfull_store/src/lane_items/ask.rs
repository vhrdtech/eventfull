//! What is asked and answered: plain data.

use std::collections::BTreeMap;

use eventfull_time::{ClockKey, TickSpan};

use super::ranges::normal;
use super::{ASK_CLOCKS_MAX, ASK_LANES_MAX, ASK_RANGES_MAX};
use crate::timeline::{Hole, TimelineItem};
use crate::{Apart, LaneTrack, StoreError};

/// Which items of a lane an answer gave: equal stamps, given by one [LaneItems](super::LaneItems) for the same ranges of a lane,
/// mean equal items and holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LaneStamp(pub [u8; 16]);

/// One lane asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneAsk {
    /// The track, and which of its layers; one pinned to a run reads that run alone, also one that no
    /// layer shows. A run deleted or unknown is told by a hole or [LaneEnd::Failed].
    pub lane: LaneTrack,
    /// The stamp of the items the asker holds for the same ranges: the lane is answered [LaneEnd::Same] when they stand.
    pub stamp: Option<LaneStamp>,
}

impl From<LaneTrack> for LaneAsk {
    fn from(lane: LaneTrack) -> Self {
        Self { lane, stamp: None }
    }
}

/// Which items are asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneRanges {
    /// Every item.
    All,
    /// The items that overlap one of the ranges of the lane's own clock ([LanePart::clock]), each item once. A lane on a clock
    /// not named is answered [LaneEnd::OtherClock]. A lane without a known clock has no items: its holes are told whole.
    Of(Vec<ClockRanges>),
}

/// Ranges on one clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockRanges {
    /// A clock named twice has the ranges of both.
    pub clock: ClockKey,
    /// In any order; they may overlap. An instant holds the items over it. None at all ask for no item.
    pub ranges: Vec<TickSpan>,
}

/// A question for the items of several lanes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsAsk {
    /// At most [ASK_LANES_MAX].
    pub lanes: Vec<LaneAsk>,
    /// The projects whose layers the lanes keep apart.
    pub apart: Apart,
    /// At most [ASK_CLOCKS_MAX] clocks and [ASK_RANGES_MAX] ranges on all of them.
    pub ranges: LaneRanges,
}

/// How a lane's answer ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneEnd {
    /// Every item and hole was given, and this is their stamp.
    Whole(LaneStamp),
    /// The stamp asked with still stands: the items the asker holds are those of this version. Nothing was read.
    Same(LaneStamp),
    /// The track holds samples, cells or levels, not items.
    OtherKind,
    /// The track counts clock `clock`, and the ask has no ranges on it: map them and ask again.
    OtherClock { clock: ClockKey },
    /// The track did not read: what was given of it is not all.
    Failed { why: String },
}

/// Items of one lane in a page. A lane may go on in the next page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanePart {
    /// The lane's place in [ItemsAsk::lanes].
    pub lane: u32,
    /// The clock its ticks count; None for a track without one that is known.
    pub clock: Option<ClockKey>,
    /// In order of start, going on from the page before.
    pub items: Vec<TimelineItem>,
    /// Ticks without items though a layer owns them, and why: in order of start within a page, cut to the ranges.
    pub holes: Vec<Hole>,
    /// None while the lane goes on in the next page.
    pub end: Option<LaneEnd>,
}

/// Where the next page starts. Every field may come from outside: one that fits no ask is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageToken {
    /// Which ask.
    pub ask: [u8; 16],
    /// The lane's place in the ask.
    pub lane: u32,
    /// Which read of the lane: near ranges are read as one.
    pub read: u32,
    /// Steps of that read given before.
    pub steps: u64,
}

/// A part of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemsPage {
    /// The project's version that every page of the answer is of ([Change::Project](crate::Change::Project)).
    pub version: u64,
    /// The lanes in the order asked. Empty where the page only passed over items between the ranges.
    pub parts: Vec<LanePart>,
    /// The next page; None at the end.
    pub next: Option<PageToken>,
}

/// Why an ask or a page is not answered.
#[derive(Debug)]
pub enum ItemsRefused {
    /// More lanes than [ASK_LANES_MAX].
    TooManyLanes { lanes: usize },
    /// More clocks than [ASK_CLOCKS_MAX].
    TooManyClocks { clocks: usize },
    /// More ranges than [ASK_RANGES_MAX], those of every clock counted.
    TooManyRanges { ranges: usize },
    /// The version the pages are of can't be given any more: the ask was let go of, or something it reads. Ask anew, with the
    /// stamps of the lanes that were whole.
    VersionGone,
    /// A token that no page gave.
    Token,
    /// The project changed again and again while the ask was taken: ask later.
    Moving,
    /// The store did not read. Where [is_away](StoreError::is_away) says so, the same call succeeds later.
    Store(StoreError),
}

impl core::fmt::Display for ItemsRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooManyLanes { lanes } => write!(f, "{lanes} lanes in one ask, {ASK_LANES_MAX} at most"),
            Self::TooManyClocks { clocks } => write!(f, "ranges on {clocks} clocks in one ask, {ASK_CLOCKS_MAX} at most"),
            Self::TooManyRanges { ranges } => write!(f, "{ranges} ranges in one ask, {ASK_RANGES_MAX} at most"),
            Self::VersionGone => write!(f, "the version these pages are of is no longer held: ask anew"),
            Self::Token => write!(f, "no page gave this token"),
            Self::Moving => write!(f, "the project kept changing while the items were asked for: ask later"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ItemsRefused {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for ItemsRefused {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// An ask within the limits, its ranges in order and apart.
pub(super) struct Question {
    pub lanes: Vec<LaneAsk>,
    pub apart: Apart,
    /// None for every item
    ranges: Option<BTreeMap<ClockKey, Vec<TickSpan>>>,
}

/// What is asked of one lane, by its clock.
pub(super) enum Within<'a> {
    Every,
    Ranges(&'a [TickSpan]),
    /// The ask has no ranges on the lane's clock
    OtherClock(ClockKey),
}

impl Question {
    pub(super) fn of(ask: &ItemsAsk) -> Result<Self, ItemsRefused> {
        if ask.lanes.len() > ASK_LANES_MAX {
            return Err(ItemsRefused::TooManyLanes { lanes: ask.lanes.len() });
        }
        let ranges = match &ask.ranges {
            LaneRanges::All => None,
            LaneRanges::Of(clocks) => {
                if clocks.len() > ASK_CLOCKS_MAX {
                    return Err(ItemsRefused::TooManyClocks { clocks: clocks.len() });
                }
                let ranges = clocks.iter().map(|c| c.ranges.len()).sum();
                if ranges > ASK_RANGES_MAX {
                    return Err(ItemsRefused::TooManyRanges { ranges });
                }
                let mut by_clock: BTreeMap<ClockKey, Vec<TickSpan>> = BTreeMap::new();
                for c in clocks {
                    by_clock.entry(c.clock).or_default().extend(&c.ranges);
                }
                for ranges in by_clock.values_mut() {
                    *ranges = normal(ranges);
                }
                Some(by_clock)
            }
        };
        Ok(Self { lanes: ask.lanes.clone(), apart: ask.apart.clone(), ranges })
    }

    /// What is asked of a lane whose ticks count `clock`. Ticks of no known clock are in no range: every one is told.
    pub(super) fn within(&self, clock: Option<ClockKey>) -> Within<'_> {
        match (&self.ranges, clock) {
            (None, _) | (_, None) => Within::Every,
            (Some(ranges), Some(clock)) => ranges.get(&clock).map_or(Within::OtherClock(clock), |r| Within::Ranges(r)),
        }
    }
}
