//! Entries: one call of the [Project](crate::Project) trait each, as records of the project track and of each run's
//! facts track.
//!
//! The project track holds what is said about the project; a run's facts track what is said about that run after its
//! record. Both carry [Entry] records, and [Call::track] fixes which one takes a call. One writer per file appends
//! them, so an entry's place in its track is its order, and an [EntryRef] names one exactly. A run copied or split out
//! by its owner carries its facts.

use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_version::FullVersion;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;

use crate::blobs::{DropBlobs, StoredBlob};
use crate::ids::{ClockRef, RunId, TrackId};
use crate::keep::{Dropped, HeldInMemory, HoldKept, JudgeMarks, KeepRuleFrom, KeptStretch, NotKept, SetKeepRule};
use crate::needs::Need;
#[cfg(feature = "std")]
use crate::needs::NeedOwned;
use crate::paths::{EditPaths, PathEdit};
use crate::user::{ActorDef, ActorId, UserItem};
#[cfg(feature = "std")]
use crate::{
    blobs::DropBlobsOwned, keep::DroppedOwned, keep::JudgeMarksOwned, keep::KeptStretchOwned, keep::NotKeptOwned, paths::EditPathsOwned,
    paths::PathEditOwned, user::ActorDefOwned, user::UserItemOwned,
};
use eventfull_time::{ClockKey, ClockOrigin, ClockSpan, MapSegment, Rate, Tick, TickSpan};

/// One project: 16 random bytes given when it is created, new for a project saved under another name.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ProjectId(pub [u8; 16]);

impl ProjectId {
    /// The last 8 bytes of a project's owner id: a run's owner id ends in 8 zeros instead ([RunId::to_tape]).
    pub const OWNER_TAG: [u8; 8] = *b"project\0";

    /// The id as ww_tape's 32-byte owner id of the project file's pieces: the id, 8 zeros, then [Self::OWNER_TAG].
    pub fn to_tape(&self) -> ww_tape::OwnerId {
        let mut b = [0u8; 32];
        let (id, rest) = b.split_at_mut(16);
        id.copy_from_slice(&self.0);
        if let Some(tag) = rest.get_mut(8..) {
            tag.copy_from_slice(&Self::OWNER_TAG);
        }
        ww_tape::OwnerId(b)
    }

    /// The project an owner id names, None when it is not a project's.
    pub fn from_tape(id: &ww_tape::OwnerId) -> Option<Self> {
        let (project, rest) = id.0.split_at(16);
        let (zeros, tag) = rest.split_at(8);
        if zeros.iter().any(|b| *b != 0) || tag != Self::OWNER_TAG {
            return None;
        }
        Some(Self(project.try_into().ok()?))
    }
}

/// One open of a project for writing: random 64 bits given at its first action, 0 in deterministic mode.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct OpenId(pub u64);

/// Who calls: an actor and its session, unique per actor (random 64 bits).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct Actor {
    pub id: ActorId,
    pub session: u64,
}

/// One entry: a call, who made it, when, in which open, and the calls that undo it.
///
/// `wall` is nanoseconds since the Unix epoch on the writing machine, 0 in deterministic mode; it is for people, and
/// no order is taken from it except among puts that don't name each other. `inverse` is computed when the call is
/// applied and kept with it, so undo works after a reload: applying its calls in order undoes the entry. Empty for a
/// call nothing undoes (a close, an open, a compact).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Entry<'i> {
    pub wall: Tick,
    pub actor: Actor,
    /// The open the entry was written in, which its [Call::Opened] names.
    pub open: OpenId,
    pub call: Call<'i>,
    pub inverse: RefVec<'i, Call<'i>>,
    /// Its place among all the project's entries, from 0, as the writer applied it; none from a writer before
    /// [Slot](crate::Slot)s.
    #[default = None]
    #[since = "w4.6"]
    pub place: Option<u64>,
    /// The clocks the project keeps from this entry on: those the call names by a run, unless an entry before kept them.
    /// Whatever becomes of the run, what names it and the key means this clock. An undo of the entry keeps them.
    #[default = Default::default()]
    #[since = "w4.18"]
    pub clocks: RefVec<'i, KeptClock>,
}

/// One entry of a run's facts track: its place among the run's [Entry] records in track order, from 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct FactRef {
    pub run: RunId,
    pub ordinal: u64,
}

/// One entry of a project track: its place among the project's [Entry] records in track order, from 0.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct ProjectRef {
    pub project: ProjectId,
    pub ordinal: u64,
}

/// One entry, on a run's facts track or on the project track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash), ww_repr = u1)]
pub enum EntryRef {
    Fact(FactRef),
    Project(ProjectRef),
}

/// Which track an entry goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryTrack {
    /// The facts track of this run.
    Facts(RunId),
    /// The project track.
    Project,
}

/// Puts one [ShowPuts] may show, and as many it may hide.
pub const SHOW_PUTS_MAX: usize = 4096;

/// Bits of an item id of a [PutItems] its entry's ordinal takes.
const SHIFT: u32 = 40;

impl EntryRef {
    /// The id of item `k`, from 0, of the [PutItems] this project entry makes: the entry's ordinal below bit 40, `k + 1`
    /// above it, so it never names an entry. None for a run's entry, or an ordinal or `k` past that room.
    pub fn item_id(&self, k: usize) -> Option<Self> {
        let Self::Project(p) = self else { return None };
        if p.ordinal >> SHIFT != 0 || k >= crate::PUT_ITEMS_MAX.max(crate::EDIT_ITEMS_MAX) {
            return None;
        }
        let k = u64::try_from(k).ok()?.checked_add(1)?;
        Some(Self::Project(ProjectRef { project: p.project, ordinal: p.ordinal | (k << SHIFT) }))
    }

    /// The `k` [EntryRef::item_id] gave `id` from this entry; none for another id.
    #[cfg(feature = "std")]
    pub(crate) fn item_k(&self, id: Self) -> Option<usize> {
        let Self::Project(i) = id else { return None };
        let k = usize::try_from(i.ordinal >> SHIFT).ok()?.checked_sub(1)?;
        (self.item_id(k) == Some(id)).then_some(k)
    }

    /// The track the entry is on.
    pub fn track(&self) -> EntryTrack {
        match self {
            Self::Fact(f) => EntryTrack::Facts(f.run),
            Self::Project(_) => EntryTrack::Project,
        }
    }
}

/// One call of the [Project](crate::Project) trait, the payload of an [Entry]: a variant per method, of the same
/// name, holding the method's argument.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u6)]
pub enum Call<'i> {
    // Calls about one run, on its facts track
    /// A writer begins a run, with its first tracks.
    Began(Tracks<'i>),
    /// Tracks added to a run after it began; their definitions are ww_tape's, on track 0.
    TracksAdded(Tracks<'i>),
    /// The run is shown over tracks.
    Put(Put<'i>),
    /// A put is taken back for some of its tracks.
    Withdraw(Withdraw<'i>),
    /// Stretches of a run's tracks are removed.
    Cut(Cut<'i>),
    /// Stretches are carved out of a cut.
    Keep(Keep<'i>),
    /// The producer stopped the run early, and why: written before the close that ends its writing.
    Abort(Abort<'i>),
    /// A writer ends its session on the run: written just before each close of the file holding it.
    Closed(RunOnly),
    /// A recovery ended a run whose writer stopped without closing it.
    Recovered(RunOnly),
    /// A writer takes a closed run again to write on: its session ends at the next close.
    Reopened(RunOnly),
    /// The run is hidden from every read; its bytes stay until a compact or a prune.
    DeleteRun(RunOnly),
    /// A hidden run is shown again; refused once its bytes are gone.
    RestoreRun(RunOnly),
    /// A track of a closed run lost its data: its stream file removed, its head kept.
    PruneTrack(PruneTrack),

    // Calls about the project, on the project track
    /// The project is made: its first entry.
    Create(Create<'i>),
    /// An open's first action: the entry every later one of the open names.
    Opened(Opened<'i>),
    /// The project is a copy of `from`, under a new id.
    SavedAs(SavedAs),
    /// A file of another writer is part of the project: a run file or a stream file.
    Attach(Attach<'i>),
    /// An attached file was found at another path.
    Relink(Relink<'i>),
    /// An attached file is no longer part of the project; the file stays.
    Detach(Detach),
    /// A user item, new or replacing the one with its id: a marker, a label, an application's own.
    PutItem(UserItem<'i>),
    /// A user item deleted.
    DeleteItem(DeleteItem),
    /// A manual map segment overriding an estimated map over its range.
    PutMapSegment(PutMapSegment),
    /// A manual map segment dropped.
    DropMapSegment(DropMapSegment),
    /// A person pins a run as shown for a track over a range, over the puts.
    Pin(Pin),
    /// A pin dropped.
    Unpin(Unpin),
    /// A transaction of the project store that is a user action, named for the undo list.
    StoreTransaction(StoreTransaction<'i>),
    /// A named place in the file's history, where a standalone piece starts.
    RestorePoint(RestorePoint<'i>),
    /// Pieces removed by a prune, in piece-file mode.
    Prune(Prune<'i>),
    /// The file was compacted: hidden runs' bytes left out.
    Compact(Compact<'i>),
    /// Tracks of the project are mirrored to a file.
    SetMirror(SetMirror<'i>),
    /// A mirror ended on a write error.
    MirrorFailed(MirrorFailed<'i>),
    /// A mirror turned off by the user.
    EndMirror(EndMirror<'i>),
    /// Files were combined into the project file.
    Combine(Combine<'i>),

    // Undo, on the track of the entry named
    /// An entry undone: its inverse applied.
    Undo(Undo),
    /// An undo undone: the entry it undid applied again.
    Redo(Redo),
    /// Another actor's entry undone, as an edit of this actor.
    Revert(Revert),

    // A call about one run, on its facts track
    /// A track of a run recorded nothing over a stretch: its writer lost the source there.
    #[since = "w1.1"]
    Gap(Gap),

    // A call about the project, on the project track
    /// An actor's name and kind: put before its first entry in the project, and again when they change.
    DefineActor(ActorDef<'i>),
    /// New user items put by one entry, so one undo takes them all back: an import.
    #[since = "w2.1"]
    PutItems(PutItems<'i>),
    /// User items put and deleted by one entry, in order, so one undo takes them all back: a split, a ripple delete.
    #[since = "w4.2"]
    EditItems(EditItems<'i>),

    // Calls about the project, on the project track
    /// Another project's runs are part of this one: put one by one (`Put::from`), or every put of it beneath this
    /// project's own.
    #[since = "w4.4"]
    Reference(Reference<'i>),
    /// A referenced project is no longer part of this one; refused while a put or a pin of a run reached through it is
    /// in force.
    #[since = "w4.4"]
    Dereference(Dereference),
    /// What a referenced project held now lies in this project's own file: a flatten or a transfer copied it.
    #[since = "w4.4"]
    Absorb(Absorb<'i>),

    // A call about the project, on the project track
    /// A piece of the project was cut: the first entry of the piece the cut starts, dated by its wall time.
    #[since = "w4.7"]
    PieceCut(PieceCut<'i>),

    // A call about one run, on its facts track
    /// Stretches of a run's tracks were dropped by a memory bound: they read as a hole the run owns.
    #[since = "w4.11"]
    Evicted(Evicted<'i>),
    /// A track of a run records nothing from a tick on, until its next item or a [Gap](Call::Gap) from that tick.
    #[since = "w4.15"]
    GapFrom(GapFrom),

    // Calls about the project's blobs, on the project track
    /// Bytes stored in the project file, for items to name.
    #[since = "w4.17"]
    PutBlob(StoredBlob),
    /// Bytes no item and no undo needs, gone from the project file.
    #[since = "w4.17"]
    DropBlobs(DropBlobs<'i>),

    // A call about the project, on the project track
    /// Values put at paths and removed from them by one entry, so one undo takes them all back.
    #[since = "w4.19"]
    EditPaths(EditPaths<'i>),
    /// Puts shown and hidden, user items and paths changed by one entry, all or none, so one undo takes them all back.
    #[since = "w4.22"]
    ShowPuts(ShowPuts<'i>),

    // Calls about one run, on its facts track
    /// A track's keep rule set or turned off: its old data goes from now on, but for what is kept.
    #[since = "w4.24"]
    SetKeepRule(SetKeepRule),
    /// Where a track's newest keep rule starts to cover its data.
    #[since = "w4.24"]
    KeepRuleFrom(KeepRuleFrom),
    /// Stretches of a run's tracks kept past the window of their rules.
    #[since = "w4.24"]
    KeptStretch(KeptStretch<'i>),
    /// A kept stretch let go, or held again.
    #[since = "w4.24"]
    HoldKept(HoldKept),
    /// Stretches asked for and not kept, counted.
    #[since = "w4.24"]
    NotKept(NotKept<'i>),
    /// Data of a track gone by its rule: it reads as a hole the run owns.
    #[since = "w4.24"]
    Dropped(Dropped<'i>),
    /// How far the judges of a track got, kept for when its run is recorded on.
    #[since = "w4.27"]
    JudgeMarks(JudgeMarks<'i>),
    /// Which data of a track is held in memory only, so that a crash leaves a hole that says so.
    #[since = "w4.31"]
    HeldInMemory(HeldInMemory),

    // A call about the project, on the project track
    /// What whoever reads the project must know beside eventfull.
    #[since = "w4.32"]
    Need(Need<'i>),
}

/// Puts shown, puts hidden, user items and paths changed by one entry, in this order and all or none.
///
/// What an import brings in comes by it: its runs are written and closed one by one, each under a [Put] that is
/// [withheld](Put::withheld), and one entry shows them all, hides what they replace and names them in an item or at a path.
///
/// A put hidden is withheld, not withdrawn: it keeps its tracks, its range and its place among the layers, and showing it
/// again brings back exactly the tracks it had left. A run whose puts are all withheld may be deleted
/// ([Call::DeleteRun]); a put of a deleted run is not shown.
///
/// Make the whole call while the project is held, from the items, paths and puts as they are then
/// (`Store::call_made_as` of eventfull_store): what was read before may have been changed since, and a put of an item
/// read then would take that change back. An undo is refused once a later entry changed any of what this one did.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct ShowPuts<'i> {
    /// Withheld puts, each once, at most [SHOW_PUTS_MAX](crate::SHOW_PUTS_MAX).
    pub show: RefVec<'i, FactRef>,
    /// Shown puts, each once and none also in `show`, at most [SHOW_PUTS_MAX](crate::SHOW_PUTS_MAX).
    pub hide: RefVec<'i, FactRef>,
    /// User items put and deleted, by the rules of [EditItems]: a new item put by edit `k` has the id
    /// [EntryRef::item_id] of the entry and `k`.
    pub items: RefVec<'i, ItemEdit<'i>>,
    /// Values put at paths and removed from them, by the rules of [EditPaths].
    pub paths: RefVec<'i, PathEdit<'i>>,
}

/// User items one entry changes, in order and all or none, at most [EDIT_ITEMS_MAX](crate::EDIT_ITEMS_MAX). A new item
/// put by edit `k` has the id [EntryRef::item_id] of the entry and `k`; a put of an item the project held before keeps
/// its id.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct EditItems<'i> {
    pub edits: RefVec<'i, ItemEdit<'i>>,
}

/// One change of an [EditItems].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum ItemEdit<'i> {
    /// A user item put: new, or over the one with its id.
    Put(UserItem<'i>),
    /// A user item deleted with its children.
    Delete(DeleteItem),
}

/// New user items one entry puts, at most [PUT_ITEMS_MAX](crate::PUT_ITEMS_MAX). Item `k` of them has the id
/// [EntryRef::item_id] of the entry and `k`; a parent comes before its children.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PutItems<'i> {
    pub items: RefVec<'i, NewItem<'i>>,
}

/// One item of a [PutItems].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct NewItem<'i> {
    pub item: UserItem<'i>,
    /// The name of whoever wrote it first, as the source named them; the entry's actor only put it. At most
    /// [ACTOR_NAME_BYTES_MAX](crate::ACTOR_NAME_BYTES_MAX) bytes.
    pub credit: Option<&'i str>,
}

/// A run and tracks of it: those it began with, or those added.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Tracks<'i> {
    pub run: RunId,
    /// Each once.
    pub tracks: RefVec<'i, TrackId>,
}

/// A call naming a run and nothing else.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct RunOnly {
    pub run: RunId,
}

/// The run is shown over these tracks: over `range`, or over everything it holds when none.
///
/// A put goes over the puts named in `over`, the tops of its tracks when it was written: the layers of a track are
/// ordered by these references alone, newest on top. Two puts of one track neither of which reaches the other through
/// `over` are concurrent, and readers say so rather than pick one.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Put<'i> {
    pub run: RunId,
    /// The track identities shown, each once.
    pub tracks: RefVec<'i, TrackId>,
    /// The range shown, on a named clock; none for everything the run holds, which hides every older put of the tracks.
    pub range: Option<ClockSpan>,
    /// The puts this one goes over, each once.
    pub over: RefVec<'i, FactRef>,
    /// The project whose view holds the run's data, which this project references ([Reference]); none for this
    /// project's own file.
    #[default = None]
    #[since = "w4.4"]
    pub from: Option<ProjectId>,
    /// The put is recorded and shows nothing until a [ShowPuts] shows it. It has its place among the layers from now on.
    #[default = false]
    #[since = "w4.22"]
    pub withheld: bool,
}

/// A put taken back for `tracks`: those of its tracks the run is no longer shown over. On the facts track of the run
/// the put shows, which holds the put.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Withdraw<'i> {
    pub put: FactRef,
    /// The put's tracks withdrawn, each once: all of them to take the put back whole.
    pub tracks: RefVec<'i, TrackId>,
}

/// The ticks a stretch spans on its track's own clock, from `start`: up to and including `end`, or on with the writer
/// when none ("from now on").
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Reach {
    pub start: Tick,
    pub end: Option<Tick>,
}

/// What a cut reaches of a track as recorded when it was made: the items numbered below `next` (events) or samples
/// below it (series), and of the run's backfill run below `backfill`. Items recorded later are kept.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Frontier {
    pub next: u64,
    pub backfill: Option<u64>,
}

/// A stretch of one track: its ticks, and how far into the track's recorded items it reaches; frontier none while
/// it moves on with the writer (a live "stop keeping").
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Stretch {
    pub track: TrackId,
    pub reach: Reach,
    pub frontier: Option<Frontier>,
}

/// Stretches of a run's tracks removed: the items whose start lies in a stretch and whose number lies below its
/// frontier. Its [FactRef] names it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Cut<'i> {
    pub run: RunId,
    /// Each track once.
    pub stretches: RefVec<'i, Stretch>,
    pub why: Option<&'i str>,
}

/// Stretches carved out of the cut `of`, kept; a stretch's frontier fixes that of the cut's open stretch of its
/// track, none for a cut whose frontier is fixed. On the facts track of the cut's run.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Keep<'i> {
    pub of: FactRef,
    pub stretches: RefVec<'i, Stretch>,
}

/// Track `track` of closed run `run` pruned: its stream file is removed, and what stays of it is its head
/// ([TrackHead](crate::TrackHead)) in the project file, which `head` names. Nothing undoes it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct PruneTrack {
    pub run: RunId,
    pub track: TrackId,
    pub head: HeadRef,
}

/// Track `track` of run `run` recorded nothing over `span`: its writer lost its source there (a capture stopped while
/// the stream went on, a stream that dropped). The run holds no item starting there and does not cover it: a read
/// shows a hole, a layer of the run leaves those ticks to the layers below. Nothing undoes it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Gap {
    pub run: RunId,
    pub track: TrackId,
    pub span: TickSpan,
}

/// Track `track` of run `run` records nothing from `from` on: its writer lost its source there and does not know yet
/// when it comes back. It ends at the first item starting at or after `from`, or where a [Gap] starting at `from`
/// ends: a writer puts that one with the next write, which may be of the item in force before, and then is no new
/// item. On a state track the value is unknown over it, not the item before it. Nothing undoes it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct GapFrom {
    pub run: RunId,
    pub track: TrackId,
    pub from: Tick,
}

/// Stretches of run `run`'s tracks dropped by a memory bound of `bytes_max` bytes: a project kept in memory dropped
/// its oldest pieces past it, the items whose start lies in a stretch with them. The entry's wall time says when. A
/// read shows a hole the run still owns, which no layer below fills. Nothing undoes it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Evicted<'i> {
    pub run: RunId,
    /// Each track once, its span not an instant.
    pub tracks: RefVec<'i, EvictedTrack>,
    /// The bound that dropped them.
    pub bytes_max: Bytes<u64>,
}

/// The ticks of one track an [Evicted] names: where the items dropped started.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct EvictedTrack {
    pub track: TrackId,
    pub span: TickSpan,
}

/// A stretch of a track a memory bound dropped, as a run's state keeps it: the [Evicted] entries that dropped its
/// ticks joined.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Eviction {
    /// Where the items dropped started.
    pub span: TickSpan,
    /// The bound that dropped them.
    pub bytes_max: Bytes<u64>,
    /// The wall time of the first entry that dropped some of them.
    pub first: Tick,
    /// The wall time of the last.
    pub last: Tick,
}

/// Where a track's head is in the project file: a value of the run's head track of that track, a ww_tape bytes track,
/// by its id (its first part's number), its length and its BLAKE3 hash.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct HeadRef {
    pub value: u64,
    pub len: u64,
    pub hash: [u8; 32],
}

/// The producer stopped run `run` early, and why.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Abort<'i> {
    pub run: RunId,
    pub reason: &'i str,
}

/// A project made: its id and the eventfull version that made it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Create<'i> {
    pub project: ProjectId,
    pub version: FullVersion<'i>,
    /// The project it rests on, an overlay's base (CORE-159): opened only with that project beneath, whose runs, puts
    /// and items it shows under its own. None for a project of its own.
    #[default = None]
    #[since = "w4.3"]
    pub base: Option<ProjectId>,
}

/// An open's first action: where it ran and with what. The entry's actor says who; its open is [Entry::open].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Opened<'i> {
    /// The machine's name.
    pub machine: &'i str,
    /// eventfull's version.
    pub version: FullVersion<'i>,
}

/// The project a copy came from.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct SavedAs {
    pub from: ProjectId,
}

/// A file named by the owner id of its first piece (ww_tape's `OwnerId`).
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct FileId(pub [u8; 32]);

/// A file attached: where it lies relative to the project file, which file it is, the run and tracks it holds and the
/// extent they had, which bounds the hole the run leaves while the file is missing.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Attach<'i> {
    /// `/`-separated, relative to the folder of the project file.
    pub path: &'i str,
    pub file: FileId,
    pub run: RunId,
    /// Each once.
    pub tracks: RefVec<'i, TrackId>,
    /// The ticks the tracks held when the file was attached, on a named clock; none when it held none.
    pub extent: Option<ClockSpan>,
}

/// Where an attached file was found.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Relink<'i> {
    pub file: FileId,
    /// As [Attach::path].
    pub path: &'i str,
}

/// An attached file dropped from the project.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Detach {
    pub file: FileId,
}

/// A user item deleted, by its id, with every item whose parent it is: their puts, in order, undo it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct DeleteItem {
    pub id: EntryRef,
}

/// A manual map segment from clock `from` to clock `to` (TRK-15), overriding an estimated map over its range.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct PutMapSegment {
    pub from: ClockKey,
    pub to: ClockKey,
    pub segment: MapSegment,
    /// The segment belongs to a one-way map: the pair's map converts forward only, its images may overlap
    /// ([ClockMap::one_way](eventfull_time::ClockMap::one_way)), as an edit timeline's.
    #[default = false]
    #[since = "w3.2"]
    pub one_way: bool,
    /// A run that defines clock `from`: the clock is the one it defines. None for a clock that no run defines, and in
    /// what older builds saved ([ClockRef]).
    #[default = None]
    #[since = "w4.18"]
    pub from_run: Option<RunId>,
    /// [Self::from_run] of clock `to`.
    #[default = None]
    #[since = "w4.18"]
    pub to_run: Option<RunId>,
}

impl PutMapSegment {
    /// The clocks the segment leads from and to.
    pub fn clocks(&self) -> (ClockRef, ClockRef) {
        (ClockRef { key: self.from, run: self.from_run }, ClockRef { key: self.to, run: self.to_run })
    }
}

/// The manual segment from `from` to `to` that starts at `a0`, dropped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct DropMapSegment {
    pub from: ClockKey,
    pub to: ClockKey,
    pub a0: Tick,
    /// As [PutMapSegment::from_run].
    #[default = None]
    #[since = "w4.18"]
    pub from_run: Option<RunId>,
    /// As [PutMapSegment::to_run].
    #[default = None]
    #[since = "w4.18"]
    pub to_run: Option<RunId>,
}

impl DropMapSegment {
    /// The clocks the segment leads from and to.
    pub fn clocks(&self) -> (ClockRef, ClockRef) {
        (ClockRef { key: self.from, run: self.from_run }, ClockRef { key: self.to, run: self.to_run })
    }
}

/// Run `run` pinned as shown for track `track` over `range`, or over all it holds: a layer above every put of the
/// track, newer pins above older ones.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Pin {
    pub track: TrackId,
    pub run: RunId,
    /// On a named clock, as [Put::range].
    pub range: Option<ClockSpan>,
}

/// The pin of `run` for `track` dropped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Unpin {
    pub track: TrackId,
    pub run: RunId,
}

/// A store transaction named for people: its number among the project store's transactions and its name.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct StoreTransaction<'i> {
    pub transaction: u64,
    pub name: &'i str,
}

/// A restore point's name; the standalone piece cut at it starts after this entry.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RestorePoint<'i> {
    pub name: &'i str,
}

/// The pieces a prune removed, by sequence number, each once.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Prune<'i> {
    pub pieces: RefVec<'i, u64>,
    /// The runs closed in the pieces removed, each once: they leave the project with them (CORE-164). None for none.
    #[default = None]
    #[since = "w4.6"]
    pub runs: Option<RefVec<'i, RunId>>,
    /// The runs whose kept clocks ([Entry::clocks]) the project lets go: no longer its own, and nothing names them, nor
    /// can an undo bring back what did.
    #[default = Default::default()]
    #[since = "w4.18"]
    pub forgets: RefVec<'i, RunId>,
}

/// A cut of the project's pieces: the entry that starts the piece the cut makes, its wall time the piece's start
/// (CORE-167).
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct PieceCut<'i> {
    /// The label the piece's file is named with; None without one.
    pub label: Option<&'i str>,
}

/// The hidden runs a compact left out, each once.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Compact<'i> {
    pub runs: RefVec<'i, RunId>,
    /// The clocks of these runs, as far as they were read: what names a run and a key still means its clock.
    #[default = Default::default()]
    #[since = "w4.18"]
    pub clocks: RefVec<'i, KeptClock>,
    /// As [Prune::forgets].
    #[default = Default::default()]
    #[since = "w4.18"]
    pub forgets: RefVec<'i, RunId>,
}

/// A clock of a run as the project keeps it for when the run is gone, as far as it tells one clock from another.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct KeptClock {
    pub run: RunId,
    pub key: ClockKey,
    /// Of a clock that counts places 1, a filler and no rate: [KeptClock::time_rate].
    pub rate: Rate,
    pub origin: ClockOrigin,
    /// A module made the run: its clocks are a module's still.
    pub by_module: bool,
    /// It counts places, not time ([Clock::places](eventfull_time::Clock::places)).
    #[default = false]
    #[since = "w4.19"]
    pub places: bool,
}

impl KeptClock {
    /// Clock `key` of `run` as a project keeps it, `rate` none for one that counts places.
    pub fn new(run: RunId, (key, rate, origin): (ClockKey, Option<Rate>, ClockOrigin), by_module: bool) -> Self {
        Self {
            run,
            key,
            rate: rate.unwrap_or(eventfull_time::Clock::PLACES_RATE),
            origin,
            by_module,
            places: rate.is_none(),
        }
    }

    /// Its ticks a second; none for a clock that counts places.
    pub fn time_rate(&self) -> Option<Rate> {
        (!self.places).then_some(self.rate)
    }
}

/// A mirror at `path` of tracks of the project: the whole file when none, else these and always the project track
/// and every facts track.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct SetMirror<'i> {
    /// As [Attach::path], or absolute.
    pub path: &'i str,
    pub tracks: Option<RefVec<'i, TrackId>>,
}

/// The mirror at `path` ended, and why.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct MirrorFailed<'i> {
    pub path: &'i str,
    pub why: &'i str,
}

/// The mirror at `path` turned off; the mirror file stays.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct EndMirror<'i> {
    pub path: &'i str,
}

/// The attached files whose pieces were combined into the project file, in order, each once.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Combine<'i> {
    pub files: RefVec<'i, FileId>,
}

/// Project `project` referenced: where its file lay when this entry was written, and whether its whole view lies
/// beneath this project's own layers. A later reference of the same project replaces this one.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Reference<'i> {
    pub project: ProjectId,
    /// `/`-separated, relative to the folder of the project file, as [Attach::path].
    pub path: &'i str,
    /// Every put, pin and user item of `project` is a part of this project's view, beneath its own; else only the
    /// runs a put names `from` it.
    pub whole: bool,
    /// What runs of `project` covered when this entry was written, a run once per clock it counts: the holes they
    /// leave while `project` is not found end there.
    #[since = "w4.8"]
    #[default = Default::default()]
    pub extents: RefVec<'i, RunExtent>,
}

/// The ticks run `run` covered on one clock: from its first item's start to past its last item's start and its latest
/// end.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct RunExtent {
    pub run: RunId,
    pub span: ClockSpan,
}

/// The reference of `project` dropped.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Dereference {
    pub project: ProjectId,
}

/// A copy of the file of project `project`, referenced at any depth, lies beside this project's file (in its
/// folder's `refs/`): every entry of it and the data of `runs`, checked against its source by hash. The project is
/// found there first from then on; its runs not in `runs` are not there to read. A later one of the same project
/// replaces it.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Absorb<'i> {
    pub project: ProjectId,
    /// Each once.
    pub runs: RefVec<'i, RunId>,
}

/// The entry undone.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Undo {
    pub of: EntryRef,
}

/// The undo undone.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Redo {
    pub of: EntryRef,
}

/// Another actor's entry undone.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct Revert {
    pub of: EntryRef,
}

/// The track of a call naming `run`, or of one naming the entry `of`.
fn about(run: Option<RunId>, of: Option<EntryRef>) -> EntryTrack {
    match (run, of) {
        (Some(run), _) => EntryTrack::Facts(run),
        (None, Some(of)) => of.track(),
        (None, None) => EntryTrack::Project,
    }
}

/// [Call::run], [Call::of] and [Call::track] on the borrowed and the owned form alike.
macro_rules! call_targets {
    ($ty:ty) => {
        impl $ty {
            /// The run this call is about; none for a call about the project or about another entry.
            pub fn run(&self) -> Option<RunId> {
                match self {
                    Self::Began(t) | Self::TracksAdded(t) => Some(t.run),
                    Self::Put(p) => Some(p.run),
                    Self::Withdraw(w) => Some(w.put.run),
                    Self::Cut(c) => Some(c.run),
                    Self::Keep(k) => Some(k.of.run),
                    Self::Abort(a) => Some(a.run),
                    Self::Closed(r) | Self::Recovered(r) | Self::Reopened(r) | Self::DeleteRun(r) | Self::RestoreRun(r) => Some(r.run),
                    Self::PruneTrack(p) => Some(p.run),
                    Self::Gap(g) => Some(g.run),
                    Self::GapFrom(g) => Some(g.run),
                    Self::Evicted(e) => Some(e.run),
                    Self::SetKeepRule(s) => Some(s.run),
                    Self::KeepRuleFrom(f) => Some(f.run),
                    Self::KeptStretch(k) => Some(k.run),
                    Self::HoldKept(h) => Some(h.of.run),
                    Self::NotKept(n) => Some(n.run),
                    Self::Dropped(d) => Some(d.run),
                    Self::JudgeMarks(j) => Some(j.run),
                    Self::HeldInMemory(h) => Some(h.run),
                    _ => None,
                }
            }

            /// The entry an undo, a redo or a revert names.
            pub fn of(&self) -> Option<EntryRef> {
                match self {
                    Self::Undo(Undo { of }) | Self::Redo(Redo { of }) | Self::Revert(Revert { of }) => Some(*of),
                    _ => None,
                }
            }

            /// The track that takes this call: a call about one run goes on that run's facts track, an undo, a redo
            /// or a revert on the track of the entry it names, every other call on the project track.
            pub fn track(&self) -> EntryTrack {
                about(self.run(), self.of())
            }
        }
    };
}

call_targets!(Call<'_>);
#[cfg(feature = "std")]
call_targets!(CallOwned);
