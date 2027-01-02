//! What a window asks.

use eventfull_core::{EntryRef, ProjectId, RunId, TrackId};
use eventfull_time::{ClockKey, TickSpan};
use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;

/// A lane's data: a track, and which of its layers.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct LaneKey {
    /// The track.
    pub track: TrackId,
    /// The layers of this project alone, of those that the ask keeps apart; None: those of every other project.
    pub project: Option<ProjectId>,
    /// This run alone, also where no layer shows it.
    pub run: Option<RunId>,
}

impl From<TrackId> for LaneKey {
    fn from(track: TrackId) -> Self {
        Self { track, project: None, run: None }
    }
}

/// Which lanes an ask is about.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Lanes<'i> {
    /// Every lane that the asker may see.
    All,
    /// These, at most [LANES_MAX](crate::limits::LANES_MAX).
    Of(RefVec<'i, LaneKey>),
}

/// Stretches of time on one clock.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct ClockRanges<'i> {
    /// The clock.
    pub clock: ClockKey,
    /// The stretches, in any order.
    pub ranges: RefVec<'i, TickSpan>,
}

/// Which stretches of time an ask is about.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Ranges<'i> {
    /// All of time.
    All,
    /// These, each clock once. At most [CLOCKS_MAX](crate::limits::CLOCKS_MAX) clocks and
    /// [RANGES_MAX](crate::limits::RANGES_MAX) stretches on all of them.
    ///
    /// Times are not mapped for the asker. A run or a user item on another clock is given; a lane on another clock
    /// answers which.
    Of(RefVec<'i, ClockRanges<'i>>),
}

/// One ask. Each is answered by pages of its own.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Ask<'i> {
    /// The project itself.
    Project,
    /// Clocks, and the maps between them.
    Clocks(ClocksAsk<'i>),
    /// What the lanes hold, without their data.
    Tracks(TracksAsk<'i>),
    /// Runs, and where each shows.
    Runs(RunsAsk<'i>),
    /// What people and tools wrote: markers, comments, clips.
    User(UserAsk<'i>),
    /// The items of lanes.
    Items(ItemsAsk<'i>),
    /// The definitions of types.
    Types(TypesAsk<'i>),
}

/// See [Ask::Clocks].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct ClocksAsk<'i> {
    /// Which clocks.
    pub clocks: ClocksOf<'i>,
    /// The most clocks and maps together. More of them, and the answer is cut: ask for the clocks that are needed.
    pub rows: Count<Item, u32>,
}

/// Which clocks an ask is about.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum ClocksOf<'i> {
    /// Every clock and every current map.
    All,
    /// These, with the maps that lead from one to another.
    Of(RefVec<'i, ClockKey>),
}

/// See [Ask::Tracks]. Rows ascend by [LaneKey].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct TracksAsk<'i> {
    /// Which lanes.
    pub lanes: Lanes<'i>,
    /// The projects whose layers are lanes of their own.
    pub apart: RefVec<'i, ProjectId>,
    /// Only what comes after this one.
    pub after: Option<LaneKey>,
    /// The most rows.
    pub rows: Count<Item, u32>,
}

/// Which runs an ask is about.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum RunsOf<'i> {
    /// Every run that shows in a lane of the ask.
    Shown,
    /// Every run of the project, also one that no lane shows.
    All,
    /// These.
    Of(RefVec<'i, RunId>),
}

/// See [Ask::Runs]. Rows are in order of their begin, the newest first.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct RunsAsk<'i> {
    /// Which runs.
    pub runs: RunsOf<'i>,
    /// The lanes that a row names.
    pub lanes: Lanes<'i>,
    /// The projects whose layers are lanes of their own.
    pub apart: RefVec<'i, ProjectId>,
    /// With [RunsOf::Shown]: only runs whose layers may show here.
    pub ranges: Ranges<'i>,
    /// Only what comes after this one.
    pub after: Option<RunId>,
    /// The most rows.
    pub rows: Count<Item, u32>,
    /// Each row with the run's record: its producer, settings and inputs.
    pub with_records: bool,
}

/// See [Ask::User]. Rows ascend by the id of their item.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct UserAsk<'i> {
    /// Items on the tracks of these lanes, and what answers such an item.
    pub lanes: Lanes<'i>,
    /// Items on no track as well: on time alone, or about the project.
    pub with_trackless: bool,
    /// Only items with an anchor here. One without an anchor is given.
    pub ranges: Ranges<'i>,
    /// Only what comes after this one.
    pub after: Option<EntryRef>,
    /// The most rows.
    pub rows: Count<Item, u32>,
}

/// See [Ask::Items].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct ItemsAsk<'i> {
    /// The lanes, each once.
    pub lanes: RefVec<'i, LaneKey>,
    /// The projects whose layers are lanes of their own.
    pub apart: RefVec<'i, ProjectId>,
    /// Where.
    pub ranges: Ranges<'i>,
    /// The first bytes of each item; None: each item whole.
    pub head: Option<Fixed<Byte, One, u32>>,
    /// The most items of all lanes together. The lanes past it are answered [Cut](crate::LaneEnd::Cut).
    pub items: Count<Item, u32>,
}

/// See [Ask::Types].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct TypesAsk<'i> {
    /// The definitions, each once.
    pub bundles: RefVec<'i, BundleName<'i>>,
}

/// The name of a type's definition: the hash in its [TypeRef](ww_tape::TypeRef).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Hash))]
pub struct BundleName<'i> {
    /// The hash.
    pub hash: RefVec<'i, u8>,
}
