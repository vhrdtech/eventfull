//! What is answered.

use eventfull_core::{
    ActorDef, ActorId, EntryRef, Eviction, FactRef, KeepWindow, NotOnDisk, ProjectId, RunId, RunRecord, TrackHints, TrackId, UserItem,
};
#[cfg(feature = "std")]
use eventfull_core::{ActorDefOwned, RunRecordOwned, UserItemOwned};
use eventfull_time::{ClockDef, ClockKey, ClockMapDef, ClockSpan, Tick, TickSpan};
use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_tape::TrackDef;
#[cfg(feature = "std")]
use {
    eventfull_time::{ClockDefOwned, ClockMapDefOwned},
    ww_tape::TrackDefOwned,
};

use crate::ask::LaneKey;
use crate::message::AskId;

/// One opening of a project by whoever answers. Versions and item stamps of two sessions say nothing of each other.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct SessionId(pub [u8; 16]);

/// A version of a project: a higher one of the same session is later.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct At {
    /// The opening that counts.
    pub session: SessionId,
    /// Its count. An asker who sees only some lanes gets a count of its own.
    pub version: u64,
}

/// What an answer held: equal stamps for one ask mean equal answers.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct Stamp(pub [u8; 16]);

/// A part of the answer to one ask. The pages of an answer are all of one version.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Page<'i> {
    /// The ask.
    pub ask: AskId,
    /// The version.
    pub at: At,
    /// Whether another page follows.
    pub end: PageEnd,
    /// The stamp of the whole answer, in its last page. Items have one per lane instead.
    pub stamp: Option<Stamp>,
    /// What it holds.
    pub part: Part<'i>,
}

/// What follows a page.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum PageEnd {
    /// Another page.
    More,
    /// Nothing: the answer is whole.
    Whole,
    /// Nothing, though the project has more: the answer has as many rows as the ask takes, or is as large as one may
    /// be. Ask for what comes after its last row. Without a row, what is left can't be given.
    Cut,
}

/// The content of a page.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Part<'i> {
    /// The answer with the stamp that the asker named still stands.
    Same,
    /// There is no answer.
    Refused(Refusal),
    /// Of [Ask::Project](crate::Ask::Project).
    Project(ProjectFacts),
    /// Of [Ask::Clocks](crate::Ask::Clocks).
    Clocks(ClocksPart<'i>),
    /// Of [Ask::Tracks](crate::Ask::Tracks).
    Tracks(RefVec<'i, TrackRow<'i>>),
    /// Of [Ask::Runs](crate::Ask::Runs).
    Runs(RefVec<'i, RunRow<'i>>),
    /// Of [Ask::User](crate::Ask::User).
    User(UserPart<'i>),
    /// Of [Ask::Items](crate::Ask::Items).
    Items(RefVec<'i, LanePart<'i>>),
    /// Of [Ask::Types](crate::Ask::Types).
    Types(RefVec<'i, BundleRow<'i>>),
}

/// Why there is no answer. It never says what the asker may not know.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Refusal {
    /// The asker may not ask this.
    NotAllowed,
    /// It names more, or asks for more, than the limits say.
    TooMuch,
    /// It names something twice, a stretch of time that is none, or asks for what comes after a run that is not in
    /// the answer.
    Malformed,
    /// The pages given so far are of a version that is held no more: ask again, and drop them.
    VersionGone,
    /// The project changed again and again while it was read: ask again.
    Moving,
    /// The project did not read.
    Failed,
    /// The ask is of a kind that this side does not know.
    NotKnown,
}

/// The project itself.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct ProjectFacts {
    /// Its id.
    pub id: ProjectId,
    /// Whether the one who answers opened it to read only.
    pub read_only: bool,
    /// The lanes that the asker may see.
    pub lanes: Count<Item, u64>,
    /// The runs that the asker may see; None when it may see none.
    pub runs: Option<Count<Item, u64>>,
    /// The user items that the asker may see; None when it may see none.
    pub user_items: Option<Count<Item, u64>>,
}

/// Clocks, and the maps between them.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ClocksPart<'i> {
    /// The clocks. One that no run defines any more is left out.
    pub clocks: RefVec<'i, ClockDef<'i>>,
    /// The maps in force.
    pub maps: RefVec<'i, MapRow<'i>>,
}

/// A map in force between two clocks.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct MapRow<'i> {
    /// The map.
    pub map: ClockMapDef<'i>,
    /// Where it comes from.
    pub from: MapFrom<'i>,
    /// A person set some of it.
    pub by_hand: bool,
}

/// Where a map comes from.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum MapFrom<'i> {
    /// The items of a track.
    Track {
        /// The track.
        track: TrackId,
        /// The runs that gave items.
        runs: RefVec<'i, RunId>,
    },
    /// The definitions of a run.
    Run(RunId),
    /// A person.
    Hand,
    /// What the asker may not see.
    Hidden,
}

/// What a lane holds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct TrackRow<'i> {
    /// The lane. A bank of digital signals has a row per run.
    pub lane: LaneKey,
    /// The run that defines it: the newest that shows.
    pub run: RunId,
    /// Whether that run is being written.
    pub live: bool,
    /// Its name for people, told apart from other tracks of the same label.
    pub name: &'i str,
    /// Its clock.
    pub clock: ClockKey,
    /// Whether the clock counts time, not rows of a table.
    pub counts_time: bool,
    /// What its producer says of its lane.
    pub hints: TrackHints,
    /// Where its items come from: the device, its serial number. Empty where the asker may not know it.
    pub origin: RefVec<'i, OriginRow<'i>>,
    /// Its definition. A relation to a track that the asker may not see is left out.
    pub def: TrackDef<'i>,
}

/// A name and a value of [TrackRow::origin].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct OriginRow<'i> {
    /// The name.
    pub name: &'i str,
    /// The value.
    pub value: &'i str,
}

/// A run, and where it shows.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct RunRow<'i> {
    /// Its id.
    pub id: RunId,
    /// How far it is.
    pub stage: RunStage,
    /// Hidden by a person.
    pub hidden: bool,
    /// Its bytes were removed.
    pub removed: bool,
    /// The lanes of the ask that it shows in, at most [SHOWS_MAX](crate::limits::SHOWS_MAX).
    pub shows: RefVec<'i, RunShows>,
    /// The lanes left out of [Self::shows].
    pub more_shows: Count<Item, u32>,
    /// What it was made from.
    pub record: RecordHeld<'i>,
}

/// How far a run is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum RunStage {
    /// Being written.
    Live,
    /// Closed by its producer.
    Closed,
    /// Stopped early by its producer.
    Aborted,
    /// Its producer died; what it wrote was recovered.
    Recovered,
    /// Neither closed nor being written.
    Left,
}

/// A layer of a lane.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct RunShows {
    /// The lane.
    pub lane: LaneKey,
    /// Its place among the layers of the lane, 0 the topmost.
    pub depth: u32,
    /// Where it shows; None: everywhere.
    pub range: Option<ClockSpan>,
    /// The put that shows it; None for a pin, or where the asker may not know it.
    pub put: Option<FactRef>,
    /// Whether it was put without knowing of a layer beside it.
    pub concurrent: bool,
}

/// A run's record in an answer.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum RecordHeld<'i> {
    /// Not asked for, or not for the asker to see.
    None,
    /// The record.
    Here(RunRecord<'i>),
    /// Larger than a row may be.
    TooLarge(Fixed<Byte, One, u64>),
    /// It did not read.
    Unreadable,
}

/// User items, and who wrote them.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct UserPart<'i> {
    /// The items.
    pub items: RefVec<'i, UserRow<'i>>,
    /// Who wrote them, each once in an answer.
    pub actors: RefVec<'i, ActorDef<'i>>,
}

/// A user item.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct UserRow<'i> {
    /// Its id.
    pub id: EntryRef,
    /// The entry that last changed it: an edit read at another one is stale.
    pub changed: EntryRef,
    /// Who made that entry.
    pub by: Option<ActorId>,
    /// When, in nanoseconds since the Unix epoch.
    pub wall: Option<Tick>,
    /// The item.
    pub item: UserHeld<'i>,
}

/// A user item in an answer.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum UserHeld<'i> {
    /// The item.
    Here(UserItem<'i>),
    /// Larger than a row may be.
    TooLarge(Fixed<Byte, One, u64>),
}

/// Items of one lane. A lane may go on in the next page.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct LanePart<'i> {
    /// The lane's place in the ask.
    pub lane: u32,
    /// The clock of the times below; None when the lane gives none.
    pub clock: Option<ClockKey>,
    /// The runs that items and holes name by their place here.
    pub runs: RefVec<'i, RunId>,
    /// The items, in order of their start.
    pub items: RefVec<'i, ItemRow<'i>>,
    /// Where data is missing.
    pub holes: RefVec<'i, HoleRow>,
    /// Whether the lane goes on.
    pub end: LaneEnd,
}

/// An item of a lane.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ItemRow<'i> {
    /// Its run, by its place in [LanePart::runs].
    pub run: UNib32,
    /// The run whose layer shows it, by its place in [LanePart::runs].
    pub layer: UNib32,
    /// Its number in the track of its run.
    pub ordinal: u64,
    /// Not sealed yet: the number may be another one once it is.
    pub open: bool,
    /// Where it starts.
    pub start: Tick,
    /// Where it ends; its start for an instant.
    pub end: Tick,
    /// Its flags, the severity in the low bits.
    pub flags: u32,
    /// Its chunk is damaged, though the item reads.
    pub suspect: bool,
    /// How long it is.
    pub len: Fixed<Byte, One, u32>,
    /// Its bytes, or the first of them.
    pub head: RefVec<'i, u8>,
}

/// How a lane's part ended.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum LaneEnd {
    /// The lane goes on in a later page.
    More,
    /// Every item and hole was given.
    Whole(Stamp),
    /// What the asker holds still stands.
    Same(Stamp),
    /// The answer has as many items as the ask takes, and the lane has more.
    Cut,
    /// The lane holds samples, cells or levels, not items.
    OtherKind,
    /// The lane is on this clock, and the ask has no stretch on it: map the stretches and ask again.
    OtherClock(ClockKey),
    /// There is no such lane, or the asker may not see it.
    NotKnown,
    /// The lane did not read: what was given of it is not all.
    Failed,
}

/// A stretch of a lane without its data.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HoleRow {
    /// The run whose layer shows there, by its place in [LanePart::runs].
    pub layer: UNib32,
    /// The run that lacks the data, by its place in [LanePart::runs].
    pub run: UNib32,
    /// Where.
    pub span: TickSpan,
    /// Why.
    pub why: HoleKind,
}

/// Why data is missing.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum HoleKind {
    /// The run has none to give.
    Missing(Missing),
    /// A run that was to fill it has none to give.
    Backfill(Missing),
    /// The file is damaged there.
    Damaged,
    /// Removed by a person, the track's head kept.
    Pruned,
    /// Nothing was recorded.
    Gap,
    /// Dropped by a bound on memory.
    Evicted(Eviction),
    /// Dropped by a rule on what is kept.
    Dropped(Dropped),
}

/// Why a run gives no data.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Missing {
    /// Its file is gone.
    Gone,
    /// It has no such track.
    NoTrack,
    /// It did not read.
    Unreadable,
    /// It counts another clock, without a map.
    OtherClock(ClockKey),
    /// Its clock is not defined.
    UnknownClock,
    /// Its items are of another kind.
    OtherShape,
    /// Removed by a person, the track's head kept.
    Pruned,
    /// Not on the PC that answers yet.
    Away,
}

/// What a rule on what is kept dropped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Dropped {
    /// The number of the first item dropped.
    pub first: u64,
    /// The number after the last.
    pub end: u64,
    /// Their bytes.
    pub bytes: Fixed<Byte, One, u64>,
    /// The entry that set the rule; None where the asker may not know it.
    pub rule: Option<FactRef>,
    /// Why they went.
    pub why: DropKind,
    /// A thin overview of them is kept: what the samples lay between, or how many items there were.
    pub has_overview: bool,
}

/// Why data under a rule on what is kept went.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum DropKind {
    /// It is older than the window.
    PastWindow(KeepWindow),
    /// No one judged it in time: this much may wait.
    Unjudged(Fixed<Byte, One, u64>),
    /// It was to be kept, and did not fit: what is kept held all it may, this much.
    KeptFull(Fixed<Byte, One, u64>),
    /// It was kept, and went for newer stretches once what is kept held all it may: this much.
    LetGo(Fixed<Byte, One, u64>),
    /// It was held in memory alone and never reached the disk. Where its writer stopped, [Dropped::end] is the most there
    /// can have been, and [Dropped::bytes] is 0.
    NotOnDisk(NotOnDisk),
}

/// The definition of a type.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct BundleRow<'i> {
    /// The definition's place in the ask.
    pub bundle: u32,
    /// The definition.
    pub held: BundleHeld<'i>,
}

/// A type's definition in an answer.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum BundleHeld<'i> {
    /// The definition, a `ww_self` bundle. Who takes it compares its hash with the name asked for.
    Here(RefVec<'i, u8>),
    /// No lane that the asker may see names it, or the project does not hold it.
    NotKnown,
    /// Larger than a row may be.
    TooLarge(Fixed<Byte, One, u64>),
}
