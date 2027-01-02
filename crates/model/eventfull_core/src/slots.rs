//! The project's state as slots (CORE-165): the values of a keyed state track, one key per thing the project holds,
//! written as the state changes and carried by every cut into the next piece.
//!
//! A [SlotKey] names a slot, its wire bytes the key; a [Slot] is its value. The slots hold the project's own state,
//! never what a project beneath or referenced gives: a reader takes those from that project again. Each put of a slot
//! is at the [place](Entry::place) of the entry after which the slot holds its value, so the slots in force at place
//! `p - 1` are the state the first `p` entries make.
//!
//! An entry carried as part of a slot ([EntryMark]) names who made it and when, so the history a view shows of a user
//! item survives its entries: an undo, a redo or a revert of an entry before the slots a reader started from is
//! refused ([Missing::BeforeSnapshot](crate::Missing::BeforeSnapshot)).

use shrink_wrap::prelude::*;

use crate::blobs::StoredBlob;
use crate::entry::{Attach, EntryRef, Eviction, FactRef, FileId, HeadRef, KeptClock, ProjectId, Reference, SetMirror, Stretch};
use crate::ids::{ClockRef, ContentHash, RunId, TrackId};
use crate::keep::{Hole, InMemory, KeptNow, MarkOfJudge, NotKeptCount, RuleSince};
use crate::keep_overview::OverviewPart;
use crate::paths::{PathKey, PathValue};
use crate::user::{ActorDef, ActorId, UserItem};
#[cfg(feature = "std")]
use crate::{
    entry::AttachOwned, entry::ReferenceOwned, entry::SetMirrorOwned, keep::HoleOwned, keep::KeptNowOwned, keep::MarkOfJudgeOwned,
    keep::NotKeptCountOwned, keep_overview::OverviewPartOwned, paths::PathValueOwned, user::ActorDefOwned, user::UserItemOwned,
};
use eventfull_time::{ClockKey, ClockSpan, MapSegment, Tick, TickSpan};

/// The path of [Slot] in this crate, the item type of a project's state track.
pub const SLOT_PATH: &str = "Slot";

/// The name of a slot: its wire bytes are the key of its value on the state track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash), ww_repr = u6)]
pub enum SlotKey {
    /// The entries applied, the base, the next ordinal of the project track ([HeadSlot]).
    Head,
    /// The next ordinal of a run's facts track ([NextSlot]).
    Next(RunId),
    /// A run of the project's own ([RunSlot]).
    Run(RunId),
    /// A put ever made, withdrawn ones included ([PutSlot]).
    Put(FactRef),
    /// A cut ([CutSlot]).
    Cut(FactRef),
    /// A user item the project's own entries changed, deleted ones included ([ItemSlot]).
    Item(EntryRef),
    /// A manual map segment the project's own entries changed, dropped ones included ([SegmentSlot]).
    Segment(SegmentKey),
    /// A pin ([PinSlot]).
    Pin(PinKey),
    /// An attached file ([Attach]).
    File(FileId),
    /// Every mirror ([MirrorsSlot]).
    Mirrors,
    /// An actor the project's own entries defined ([ActorDef]).
    Actor(ActorId),
    /// A project referenced, now or before ([ReferenceSlot]).
    Reference(ProjectId),
    /// The copy of a referenced project's file beside this one's ([AbsorbedSlot]).
    Absorbed(ProjectId),
    /// The tracks of a run of the project's own whose ids share their top byte ([TracksSlot]): a track added puts
    /// its page alone, and a run of many tracks is carried in a few hundred slots at most.
    Tracks(TrackPage),
    /// A track of a run of the project's own pruned, with gaps or evicted stretches ([TrackSlot]).
    Track(RunTrackKey),
    /// Bytes in the project file, by their hash ([StoredBlob]).
    #[since = "w4.17"]
    Blob(ContentHash),
    /// A manual map segment of a clock named with a run, else as [Self::Segment] ([SegmentSlot]).
    #[since = "w4.18"]
    RunSegment(RunSegmentKey),
    /// The clocks of a run that entries name, kept for when it is gone ([ClocksSlot]).
    #[since = "w4.18"]
    Clocks(RunId),
    /// One version of a path, removals included ([PathVersionSlot]): each its own slot, so a change writes no older value
    /// again.
    #[since = "w4.19"]
    PathVersion(PathVersionKey),
    /// A put held back, in place of its [Self::Put] for as long as it is ([WithheldSlot]). A key of its own: a shown put is
    /// written as before there were withheld ones, and one whose slot is lost is missing, never shown.
    #[since = "w4.22"]
    Withheld(FactRef),
    /// The keep rules of a track that has one ([KeepRulesSlot]).
    #[since = "w4.24"]
    KeepRules(RunTrackKey),
    /// A kept stretch, by its entry ([KeptNow]).
    #[since = "w4.24"]
    KeptStretch(FactRef),
    /// A stretch of a track gone by its rule ([Hole]): each its own slot, so the newest alone is written as it grows.
    #[since = "w4.24"]
    Hole(HoleKey),
    /// What was asked for and not kept of a track ([NotKeptSlot]).
    #[since = "w4.24"]
    NotKept(RunTrackKey),
    /// How far the judges of a track got ([JudgesSlot]).
    #[since = "w4.27"]
    Judges(RunTrackKey),
    /// A part of the overview of what is gone of a track ([OverviewPart]).
    #[since = "w4.30"]
    Overview(OverviewKey),
    /// What of a track is in memory only ([InMemory]).
    #[since = "w4.31"]
    InMemory(RunTrackKey),
    /// What a reader must know ([NeedsSlot]).
    #[since = "w4.32"]
    Needs,
}

impl SlotKey {
    /// The run whose state the slot holds part of; none for a slot of no run.
    pub fn run(&self) -> Option<RunId> {
        match self {
            Self::Next(run) | Self::Run(run) => Some(*run),
            Self::Tracks(p) => Some(p.run),
            Self::Track(k) | Self::KeepRules(k) | Self::NotKept(k) | Self::Judges(k) | Self::InMemory(k) => Some(k.run),
            Self::Hole(k) => Some(k.run),
            Self::Overview(k) => Some(k.run),
            Self::Put(f) | Self::Cut(f) | Self::Withheld(f) | Self::KeptStretch(f) => Some(f.run),
            Self::Pin(k) => Some(k.run),
            _ => None,
        }
    }
}

/// The page of run `run`'s tracks whose ids' top byte is `page`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct TrackPage {
    pub run: RunId,
    pub page: u8,
}

impl TrackPage {
    /// The page of track `track` of run `run`.
    pub fn of(run: RunId, track: TrackId) -> Self {
        Self { run, page: track.0.to_be_bytes()[0] }
    }
}

/// Track `track` of run `run`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct RunTrackKey {
    pub run: RunId,
    pub track: TrackId,
}

/// The hole of track `track` of run `run` whose first item is `first`; of one without an item, `from` is its first tick, as
/// several may lie before one item.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct HoleKey {
    pub run: RunId,
    pub track: TrackId,
    pub first: u64,
    pub from: Option<Tick>,
}

/// The part of the overview of track `track` of run `run` whose first item is `first`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct OverviewKey {
    pub run: RunId,
    pub track: TrackId,
    pub first: u64,
}

/// The manual map segment of clocks `from` to `to` starting at `a0`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct SegmentKey {
    pub from: ClockKey,
    pub to: ClockKey,
    pub a0: Tick,
}

/// The manual map segment of clocks `from` to `to` starting at `a0`, one of them named with a run.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct RunSegmentKey {
    pub from: ClockRef,
    pub to: ClockRef,
    pub a0: Tick,
}

/// The pin of run `run` for track `track`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct PinKey {
    pub track: TrackId,
    pub run: RunId,
}

/// The value of a slot, of the kind its [SlotKey] names.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u6)]
pub enum Slot<'i> {
    Head(HeadSlot),
    Next(NextSlot),
    Run(RunSlot<'i>),
    Put(PutSlot<'i>),
    Cut(CutSlot<'i>),
    Item(ItemSlot<'i>),
    Segment(SegmentSlot),
    Pin(PinSlot),
    File(Attach<'i>),
    Mirrors(MirrorsSlot<'i>),
    Actor(ActorDef<'i>),
    Reference(ReferenceSlot<'i>),
    Absorbed(AbsorbedSlot<'i>),
    Tracks(TracksSlot<'i>),
    Track(TrackSlot<'i>),
    #[since = "w4.17"]
    Blob(StoredBlob),
    #[since = "w4.18"]
    Clocks(ClocksSlot<'i>),
    #[since = "w4.19"]
    PathVersion(PathVersionSlot<'i>),
    #[since = "w4.22"]
    Withheld(WithheldSlot<'i>),
    #[since = "w4.24"]
    KeepRules(KeepRulesSlot<'i>),
    #[since = "w4.24"]
    KeptStretch(KeptNow<'i>),
    #[since = "w4.24"]
    Hole(Hole<'i>),
    #[since = "w4.24"]
    NotKept(NotKeptSlot<'i>),
    #[since = "w4.27"]
    Judges(JudgesSlot<'i>),
    #[since = "w4.30"]
    Overview(OverviewPart<'i>),
    #[since = "w4.31"]
    InMemory(InMemory),
    #[since = "w4.32"]
    Needs(NeedsSlot<'i>),
}

/// The needs of the project ([Need](crate::Need)), each once. Never empty.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct NeedsSlot<'i> {
    pub names: RefVec<'i, &'i str>,
}

/// How far the judges of a track got. Never empty.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct JudgesSlot<'i> {
    pub judges: RefVec<'i, MarkOfJudge<'i>>,
}

/// The keep rules that data of a track may be under, oldest first: the last is in force. Never empty.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct KeepRulesSlot<'i> {
    pub rules: RefVec<'i, RuleSince>,
}

/// What was asked for and not kept of a track, by name and reason.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct NotKeptSlot<'i> {
    pub counts: RefVec<'i, NotKeptCount<'i>>,
}

/// The version entry `by` made of path `path`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct PathVersionKey {
    pub path: PathKey,
    pub by: EntryRef,
}

/// A version of a path in force: the value its entry put, none where it removed one. The one of the latest place says
/// what is at the path now, so each value lies in the slots once. A path no entry in force changed has no slot.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PathVersionSlot<'i> {
    /// The path, whose hash the key has.
    pub path: &'i str,
    pub by: EntryMark,
    pub value: Option<PathValue<'i>>,
    /// The path the value was at before ([PutPath::moved_from](crate::PutPath::moved_from)).
    pub moved_from: Option<&'i str>,
}

/// The clocks kept of a run ([Entry::clocks](crate::Entry::clocks)).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ClocksSlot<'i> {
    pub clocks: RefVec<'i, KeptClock>,
    /// A prune took the run out of the project: it came before every run held.
    pub trimmed: bool,
}

/// An entry a slot names: who made it, when, its place among the project's entries, from 0, and whether it is in
/// force: not taken back by an undo, a redo or a revert in force.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct EntryMark {
    pub at: EntryRef,
    pub actor: ActorId,
    pub wall: Tick,
    pub place: u64,
    pub in_force: bool,
}

#[cfg(feature = "std")]
impl SlotOwned {
    /// The entries the slot names as those that made what it holds.
    pub(crate) fn marks(&self) -> Vec<EntryMark> {
        match self {
            Self::Put(p) => vec![p.by],
            Self::Cut(c) => vec![c.by],
            Self::Pin(p) => vec![p.by],
            Self::PathVersion(v) => vec![v.by],
            Self::Item(i) => i.made.into_iter().chain(i.versions.iter().map(|v| v.by)).chain(i.gone_by).collect(),
            _ => Vec::new(),
        }
    }
}

/// The project as a whole.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct HeadSlot {
    /// The entries applied: the place of the next.
    pub applied: u64,
    /// The next ordinal of the project track.
    pub next: u64,
    /// The base its newest [Create](crate::Create) names.
    pub base: Option<ProjectId>,
}

/// The next ordinal of a run's facts track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct NextSlot {
    pub next: u64,
}

/// A run of the project's own, as [RunState](crate::RunState) holds it but its tracks: each in its own [TrackSlot].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RunSlot<'i> {
    pub abort: Option<&'i str>,
    pub aborted: bool,
    pub closes: u64,
    pub recovered: bool,
    pub hidden: bool,
    pub removed: bool,
    pub began: u64,
    pub opened: u64,
    pub last_closed: Option<u64>,
    /// The clocks a compact kept of it ([Compact::clocks](crate::Compact::clocks)).
    #[default = Default::default()]
    #[since = "w4.18"]
    pub clocks: RefVec<'i, KeptClock>,
}

/// The tracks of a page of a run's: never empty, each once, in order.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TracksSlot<'i> {
    pub tracks: RefVec<'i, TrackId>,
}

/// A track of a run: where its head is once pruned, the stretches it recorded nothing over, in order and apart, and
/// those a memory bound dropped, in order and not overlapping.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct TrackSlot<'i> {
    pub pruned: Option<HeadRef>,
    pub gaps: RefVec<'i, TickSpan>,
    #[default = Default::default()]
    #[since = "w4.11"]
    pub evicted: RefVec<'i, Eviction>,
    /// Where it stopped recording, while no item came since ([GapFrom](crate::GapFrom)).
    #[default = None]
    #[since = "w4.15"]
    pub open_gap: Option<Tick>,
}

/// A put: how it was made, and what it shows now, none once withdrawn from every track.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct PutSlot<'i> {
    pub by: EntryMark,
    pub over: RefVec<'i, FactRef>,
    pub range: Option<ClockSpan>,
    pub shows: Option<PutShows<'i>>,
}

/// A put held back.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct WithheldSlot<'i> {
    /// The put, its `shows` what it gives once it is shown.
    pub put: PutSlot<'i>,
    pub hold: PutHold,
}

/// Why a put is held back: the entries that say it may be gone. A run whose puts are all [Prepared](Self::Prepared) is what
/// an import that was cut off left; one an undo hid again is [Hidden](Self::Hidden), for the redo.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum PutHold {
    /// Not yet: it was made [withheld](crate::Put::withheld), and no [ShowPuts](crate::ShowPuts) ever named it.
    Prepared,
    /// Not now: a [ShowPuts](crate::ShowPuts) hid it, or one that showed it was taken back.
    Hidden,
}

/// What a put shows, as [PutState](crate::PutState) holds it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct PutShows<'i> {
    /// Each once, in order, never empty.
    pub tracks: RefVec<'i, TrackId>,
    pub range: Option<ClockSpan>,
    pub over: RefVec<'i, FactRef>,
    pub from: Option<ProjectId>,
}

/// A cut with the keeps carved out of it, in order.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct CutSlot<'i> {
    pub by: EntryMark,
    pub stretches: RefVec<'i, Stretch>,
    pub keeps: RefVec<'i, Kept<'i>>,
}

/// The stretches one keep kept.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Kept<'i> {
    pub stretches: RefVec<'i, Stretch>,
}

/// A user item the project's own entries changed: the item now, none once deleted, and the entries that made it what
/// it is.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ItemSlot<'i> {
    pub item: Option<UserItem<'i>>,
    /// The first of the project's own entries that changed it: the one that made it, unless a project beneath did.
    pub made: Option<EntryMark>,
    /// The name the [PutItems](crate::PutItems) that first put it credits it to.
    pub credit: Option<&'i str>,
    /// The entries in force that put it, oldest first: every one for a comment, with the item each put; the newest
    /// alone for another item, without it.
    pub versions: RefVec<'i, ItemVersion<'i>>,
    /// The entry in force that took it away, for an item deleted.
    pub gone_by: Option<EntryMark>,
}

/// One put of a user item in force.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ItemVersion<'i> {
    pub by: EntryMark,
    /// The item as the entry put it; none where only the newest version is kept.
    pub item: Option<UserItem<'i>>,
}

/// A manual map segment the project's own entries changed; none once dropped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct SegmentSlot {
    pub segment: Option<MapSegment>,
    pub one_way: bool,
}

/// A pin in force, with the entry that made it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct PinSlot {
    pub range: Option<ClockSpan>,
    pub by: EntryMark,
}

/// Every mirror, in path order.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct MirrorsSlot<'i> {
    pub mirrors: RefVec<'i, SetMirror<'i>>,
}

/// A project referenced: its newest reference in force, none after a dereference, and the place of its first.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ReferenceSlot<'i> {
    pub reference: Option<Reference<'i>>,
    pub first: Option<u64>,
}

/// The runs a copy of a referenced project's file holds.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct AbsorbedSlot<'i> {
    /// Each once, in order.
    pub runs: RefVec<'i, RunId>,
}
