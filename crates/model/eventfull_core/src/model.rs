//! What the calls of a project mean, as a model held in memory: [ProjectModel::apply] checks a call against the state,
//! applies it and gives the calls that undo it, as a writer stores them in [Entry::inverse](crate::Entry::inverse).
//!
//! It is the reference a store's own state is checked against, not a store: it keeps no items, chunks or clocks, so it
//! checks no clock of a put's range ([Refusal::OtherClock]) and knows no other process ([Refusal::WrittenElsewhere]).
//!
//! Undo is one stack in file order across the project track and every facts track. An [Undo], a [Redo] or a [Revert]
//! names an entry and applies its inverse: that entry is then no longer in force, and the entry it named itself, if
//! it is one of these, is in force again. An actor's undo takes back its newest edit in force
//! ([ProjectModel::undo_next]), its redo its newest undo in force since its last edit ([ProjectModel::redo_next]).
//! An entry is undone only while nothing in force after it changed what it changed ([Refusal::ChangedSince]).
//! An edit undone and redone is taken back by the inverse of its redo, which knows the state the redo met.
//!
//! User items form threads one level deep: an item's parent has no parent of its own. A delete of an item takes its
//! children with it in the same entry, and its inverse puts every one back.

use std::collections::{BTreeMap, BTreeSet};
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;

use eventfull_time::{ClockKey, ClockMap, ClockSpan, MapError, MapSegment, Tick, TickSpan};

use shrink_wrap::SerializeShrinkWrapOwned;

use crate::blobs::{ATTACHMENTS_MAX, StoredBlob};
use crate::carry::CarriedItem;
use crate::clocks::{KEPT_CLOCKS_MAX, KeptClocks};
use crate::entry::Actor;
use crate::entry::{
    AttachOwned, CallOwned, CutOwned, DeleteItem, DropMapSegment, EndMirrorOwned, EntryOwned, EntryRef, EntryTrack, EvictedOwned, Eviction,
    FactRef, FileId, Frontier, Gap, HeadRef, ItemEditOwned, KeepOwned, KeptClock, Pin, ProjectId, ProjectRef, PruneTrack, PutItemsOwned,
    PutMapSegment, PutOwned, Reach, RelinkOwned, RunOnly, SetMirrorOwned, Stretch, Unpin, WithdrawOwned,
};
use crate::ids::{ClockRef, ContentHash, RunId, TrackId};
use crate::keep_state::KeepState;
use crate::layers::{Made, Puts};
use crate::lost_steps::{KeptSteps, Way};
use crate::paths::{EditPathsOwned, KnownPaths, PathFault, PathKey, PathValueOwned};
use crate::project::{Limit, Missing, PutsRefusal, Refusal, UserRefusal};
use crate::refs::{AbsorbedState, Contributed, Foreign, ReferenceState};
use crate::slots::{EntryMark, SlotKey};
use crate::stretches::cut_again;
use crate::touched::TouchedTracks;
use crate::undo_kinds::{Turns, UndoKinds};
use crate::user::{
    ACTOR_NAME_BYTES_MAX, ANCHORS_MAX, ActorDefOwned, ActorId, AnchorOwned, CLIP_EFFECTS_MAX, CLIP_NAME_BYTES_MAX, CLIP_SOURCES_MAX,
    ClipOwned, ClipSource, EDIT_ITEMS_MAX, OnOwned, PUT_ITEMS_MAX, Place, TAG_BYTES_MAX, TAGS_MAX, TEXT_BYTES_MAX, UserItemOwned,
};

/// A manual map segment in force ([PutMapSegment]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManualSegment {
    /// The segment.
    pub segment: MapSegment,
    /// It belongs to a one-way map ([PutMapSegment::one_way]).
    pub one_way: bool,
}

/// What a project's calls have made of it: the part of a [ProjectModel] two models compare by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectState {
    /// Runs by id.
    pub runs: BTreeMap<RunId, RunState>,
    /// Puts showing at least one track, with the tracks they still show.
    pub puts: Puts,
    /// Puts recorded that show nothing now, with the tracks they would show ([Put::withheld](crate::Put::withheld)).
    pub withheld: BTreeMap<FactRef, PutState>,
    /// Cuts with the keeps carved out of them, in order.
    pub cuts: BTreeMap<FactRef, CutState>,
    /// User items by id.
    pub items: BTreeMap<EntryRef, UserItemOwned>,
    /// Manual map segments by (from, to, start).
    pub segments: BTreeMap<(ClockRef, ClockRef, Tick), ManualSegment>,
    /// Pins by (track, run), with their ranges.
    pub pins: BTreeMap<(TrackId, RunId), Option<ClockSpan>>,
    /// Attached files by id, at their current path.
    pub files: BTreeMap<FileId, AttachOwned>,
    /// Mirrors by path, with their tracks (none for the whole file).
    pub mirrors: BTreeMap<String, Option<Vec<TrackId>>>,
    /// Actors by id, as their newest definition names them.
    pub actors: BTreeMap<ActorId, ActorDefOwned>,
    /// The projects referenced, by id ([Reference](crate::Reference)).
    pub references: BTreeMap<ProjectId, ReferenceState>,
    /// The copies of referenced projects' files beside this one's, by project ([Absorb](crate::Absorb)).
    pub absorbed: BTreeMap<ProjectId, AbsorbedState>,
    /// The bytes in the project's own file, by hash ([PutBlob](crate::Call::PutBlob)).
    pub blobs: BTreeMap<ContentHash, StoredBlob>,
    /// The clocks that entries of this project named by a run, by run, kept for when the run is gone
    /// ([Entry::clocks](crate::Entry::clocks)). Those of the projects beneath are theirs: [ProjectModel::kept_clocks] has all.
    pub kept: BTreeMap<RunId, KeptClocks>,
    /// What each path holds ([EditPaths](crate::EditPaths)); a removed one is not here.
    pub paths: BTreeMap<String, PathValueOwned>,
    /// What a reader of this project must know ([Need](crate::Need)); those of the projects beneath are theirs.
    pub needs: BTreeSet<String>,
}

/// One run of a [ProjectState].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunState {
    pub tracks: BTreeSet<TrackId>,
    /// Why it was last aborted; None for a run never aborted. A later clean close keeps it.
    pub abort: Option<String>,
    /// Its last session ended in an abort ([Abort](crate::Call::Abort)); a [Reopened](crate::Call::Reopened) entry
    /// starts a session that has not, so its own close decides.
    pub aborted: bool,
    /// Sessions closed on it.
    pub closes: u64,
    /// Its last session ended in a recovery ([Recovered](crate::Call::Recovered)); a
    /// [Reopened](crate::Call::Reopened) entry starts a session that has not, so its own close decides.
    pub recovered: bool,
    pub hidden: bool,
    /// A compact or a prune removed its bytes.
    pub removed: bool,
    /// Its tracks pruned, each with where its head is.
    pub pruned: BTreeMap<TrackId, HeadRef>,
    /// The stretches each track recorded nothing over ([Gap]): in order, apart, none an instant.
    pub gaps: BTreeMap<TrackId, Vec<TickSpan>>,
    /// Where each track that records nothing now stopped ([GapFrom](crate::GapFrom)): its gap lasts until its first
    /// item starting there or later.
    pub open_gaps: BTreeMap<TrackId, Tick>,
    /// The stretches of each track a memory bound dropped ([Eviction]): in order, not overlapping, none an instant.
    pub evicted: BTreeMap<TrackId, Vec<Eviction>>,
    /// The place of its [Began](crate::Call::Began) entry among all the project's entries, from 0.
    pub began: u64,
    /// The place of its last [Began](crate::Call::Began) or [Reopened](crate::Call::Reopened) entry among all the
    /// project's entries: the start of its last session.
    pub opened: u64,
    /// The place of its last [Closed](crate::Call::Closed) entry among all the project's entries; none before one.
    pub last_closed: Option<u64>,
    /// The clocks a compact that removed it kept of it ([Compact::clocks](crate::Compact::clocks)), at most
    /// [KEPT_CLOCKS_MAX].
    pub clocks: Vec<KeptClock>,
    /// Its tracks' keep rules, and what they kept and dropped.
    pub keep: KeepState,
}

impl RunState {
    /// Take the first [KEPT_CLOCKS_MAX] of `clocks` as those a compact kept; how many more there were.
    pub(crate) fn take_clocks(&mut self, mut clocks: Vec<KeptClock>) -> u64 {
        let over = clocks.len().saturating_sub(KEPT_CLOCKS_MAX);
        clocks.truncate(KEPT_CLOCKS_MAX);
        self.clocks = clocks;
        over as u64
    }

    /// Whether its last session is closed: a [Closed](crate::Call::Closed) entry after its last
    /// [Began](crate::Call::Began) or [Reopened](crate::Call::Reopened).
    pub fn is_closed(&self) -> bool {
        self.last_closed.is_some_and(|c| c > self.opened)
    }

    /// Whether its last session ended in an abort or a recovery, not in a clean close.
    pub fn ended_aborted(&self) -> bool {
        self.aborted || self.recovered
    }
}

/// One put of a [ProjectState].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutState {
    /// The tracks it still shows, never empty.
    pub tracks: BTreeSet<TrackId>,
    pub range: Option<ClockSpan>,
    pub over: Vec<FactRef>,
    /// The project it shows the run from ([Put::from](crate::Put::from)); none for this project's own file.
    pub from: Option<ProjectId>,
}

/// One cut of a [ProjectState].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutState {
    pub stretches: Vec<Stretch>,
    /// The keeps of the cut, in order.
    pub keeps: Vec<Vec<Stretch>>,
}

impl ProjectState {
    /// The user items with an anchor on `track`, or on time alone when none, by id.
    pub fn items_on(&self, track: Option<TrackId>) -> impl Iterator<Item = &UserItemOwned> {
        let on = move |a: &AnchorOwned| match track {
            Some(t) => a.on.track() == Some(t),
            None => matches!(a.on, OnOwned::Time),
        };
        self.items.values().filter(move |i| i.anchors.iter().any(on))
    }

    /// The manual map segments from clock `from` to clock `to`, in order.
    pub fn manual_segments(&self, from: impl Into<ClockRef>, to: impl Into<ClockRef>) -> Vec<MapSegment> {
        self.manual(from.into(), to.into()).map(|s| s.segment).collect()
    }

    /// Whether a manual segment from `from` to `to` belongs to a one-way map ([PutMapSegment::one_way]).
    pub fn manual_one_way(&self, from: impl Into<ClockRef>, to: impl Into<ClockRef>) -> bool {
        self.manual(from.into(), to.into()).any(|s| s.one_way)
    }

    /// The clock pairs with manual segments, each once, in order.
    pub fn manual_pairs(&self) -> impl Iterator<Item = (ClockRef, ClockRef)> + '_ {
        let mut last = None;
        self.segments
            .keys()
            .filter_map(move |&(from, to, _)| (last.replace((from, to)) != Some((from, to))).then_some((from, to)))
    }

    fn manual(&self, from: ClockRef, to: ClockRef) -> impl Iterator<Item = &ManualSegment> + '_ {
        let range = (from, to, Tick(i64::MIN))..=(from, to, Tick(i64::MAX));
        self.segments.range(range).map(|(_, s)| s)
    }

    /// `map` with the project's manual segments of its two clocks in force ([ClockMap::with_manual]); one-way when a
    /// manual segment is.
    pub fn with_manual(&self, map: &ClockMap) -> Result<ClockMap, MapError> {
        let segments = self.manual_segments(map.from(), map.to());
        if self.manual_one_way(map.from(), map.to()) && !map.is_one_way() {
            return map.clone().into_one_way().with_manual(&segments);
        }
        map.with_manual(&segments)
    }

    /// The map of the manual segments from `from` to `to` alone, for a pair with no estimate; None without one.
    pub fn manual_map(&self, from: ClockKey, to: ClockKey) -> Option<Result<ClockMap, MapError>> {
        let segments = self.manual_segments(from, to);
        if segments.is_empty() {
            return None;
        }
        Some(ClockMap::of_kind(from, to, segments, self.manual_one_way(from, to)))
    }

    /// The cut that removes the item numbered `ordinal` starting at `tick` of `track` of `run`, the first in order;
    /// none when it is kept.
    pub fn removed(&self, run: RunId, track: TrackId, tick: Tick, ordinal: u64) -> Option<FactRef> {
        self.removed_by(run, track, tick, |f| ordinal < f.next)
    }

    /// The cut of run `run` that removes the item numbered `ordinal` starting at `tick` of `track` of run `run`'s
    /// backfill run, by the count of the backfill run's items its frontier recorded; none when it is kept. A frontier
    /// recorded before the backfill run had items removes none of them.
    pub fn removed_late(&self, run: RunId, track: TrackId, tick: Tick, ordinal: u64) -> Option<FactRef> {
        self.removed_by(run, track, tick, |f| f.backfill.is_some_and(|b| ordinal < b))
    }

    /// The first cut of `run` whose stretch of `track` reaches `tick`, not kept there, whose frontier is open or
    /// `below` says the item lies below.
    fn removed_by(&self, run: RunId, track: TrackId, tick: Tick, below: impl Fn(Frontier) -> bool) -> Option<FactRef> {
        let reaches = |r: &Reach| r.start <= tick && r.end.is_none_or(|e| tick <= e);
        self.cuts.iter().filter(|(c, _)| c.run == run).find_map(|(c, cut)| {
            let s = cut.stretches.iter().find(|s| s.track == track && reaches(&s.reach))?;
            let kept = cut.keeps.iter().flatten().filter(|k| k.track == track);
            let mut frontier = s.frontier;
            for k in kept.clone() {
                frontier = frontier.or(k.frontier);
            }
            let below = frontier.is_none_or(&below);
            (below && !kept.clone().any(|k| reaches(&k.reach))).then_some(*c)
        })
    }
}

/// What an entry changed, for the check that an undo changes back only what nothing later changed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Subject {
    Item(EntryRef),
    Segment(ClockRef, ClockRef, Tick),
    Pin(TrackId, RunId),
    Put(FactRef),
    Cut(FactRef),
    Run(RunId),
    File(FileId),
    Mirror(String),
    Reference(ProjectId),
    Path(PathKey),
    KeepRule(RunId, TrackId),
    KeptStretch(FactRef),
}

/// One entry applied.
#[derive(Debug, Clone)]
pub(crate) struct EntryApplied {
    call: CallOwned,
    inverse: Vec<CallOwned>,
    actor: ActorId,
    /// The wall time it was written at.
    wall: Tick,
    /// Its place among all the project's entries, from 0.
    place: u64,
}

/// A project's state with the bookkeeping its calls need: entry numbers, the inverse of each entry, what is undone.
#[derive(Debug, Clone)]
pub struct ProjectModel {
    pub project: ProjectId,
    pub state: ProjectState,
    /// The next ordinal of each track.
    pub(crate) next: BTreeMap<EntryTrack, u64>,
    /// Each entry applied.
    pub(crate) entries: BTreeMap<EntryRef, EntryApplied>,
    /// The runs that entries kept clocks of, of those that did
    keepers: BTreeMap<EntryRef, Vec<RunId>>,
    /// Every entry, in file order.
    order: Vec<EntryRef>,
    /// Entries in force no more, each with the undo, redo or revert in force that took it back.
    negated: BTreeMap<EntryRef, EntryRef>,
    /// Which entry last took each edit out of force or into it.
    pub(crate) turns: Turns,
    /// The entries that changed each subject, in file order; undos, redos and reverts are not listed.
    pub(crate) touched: BTreeMap<Subject, Vec<EntryRef>>,
    /// Who makes the entry being applied.
    actor: ActorId,
    /// Every put made, withdrawn ones included: the order of a track's layers runs through them.
    pub(crate) made: BTreeMap<FactRef, Made>,
    /// The puts made withheld that no [ShowPuts](crate::ShowPuts) ever named.
    pub(crate) prepared: BTreeSet<FactRef>,
    /// The put that the edit being undone or redone made or withdrew tracks of.
    turned_put: Option<FactRef>,
    /// The wall time of the entry being applied.
    wall: Tick,
    /// Entries applied so far: the place of the next among all the project's entries.
    pub(crate) applied: u64,
    /// An undo or a redo applies an entry's inverse: a put of a withdrawn put's tracks puts them back on that put.
    replaying: bool,
    /// How the undo, redo or revert being applied takes its edit back.
    turning: Turning,
    /// The user items whose parent each item is, for those that have any.
    pub(crate) children: BTreeMap<EntryRef, BTreeSet<EntryRef>>,
    /// The base its newest [Create](crate::Create) names.
    base: Option<ProjectId>,
    /// Other projects' models as the host found them, None for one not found ([Self::offer]).
    pub(crate) offered: BTreeMap<ProjectId, Option<Arc<Self>>>,
    /// What the bands beneath put into the state and own calls left as they gave it.
    pub(crate) contributed: Contributed,
    /// The runs whose data another project's file holds, with where.
    pub(crate) foreign: BTreeMap<RunId, Foreign>,
    /// The place of each project's first reference among the entries: the order of the bands.
    pub(crate) first_ref: BTreeMap<ProjectId, u64>,
    /// The actors an own entry defined.
    pub(crate) own_actors: BTreeSet<ActorId>,
    /// The entries before the slots the model started from that the slots name ([Self::from_slots]).
    pub(crate) carried: BTreeMap<EntryRef, EntryMark>,
    /// What the slots carry of each user item they hold.
    pub(crate) carried_items: BTreeMap<EntryRef, CarriedItem>,
    /// The next ordinal of each track when the model started from slots: an entry below it is not held.
    pub(crate) horizon: BTreeMap<EntryTrack, u64>,
    /// The names of the paths, and the versions of them the slots carry.
    pub(crate) paths: KnownPaths,
    /// Clocks not kept for want of room ([Self::kept_clocks_over]).
    pub(crate) clocks_over: u64,
    /// The keys of slots the model was made without ([Self::is_slot_left_out]).
    pub(crate) left_out: BTreeSet<SlotKey>,
    /// Slots the model was made without whose bytes did not decode ([Self::leave_out_slots]).
    pub(crate) slots_unread: u64,
    /// The keys of slots the model was made without that name an entry not made yet.
    pub(crate) ahead: BTreeSet<SlotKey>,
    /// Bytes of what undoes the entries applied beyond what their file says of them ([UNSTATED_INVERSE_BYTES_MAX]).
    unstated: usize,
    /// The entries applied whose inverse had no room there.
    unheld: BTreeSet<EntryRef>,
    /// The slots of holes and kept stretches that the newest entry changed or took away.
    pub(crate) keep_slots: Vec<SlotKey>,
    /// Tracks the newest entry touched that neither its call, what undoes it nor the state names ([Self::touched]).
    pub(crate) tracks_aside: TouchedTracks,
    /// The newest entry whose call the state tells whole ([CallOwned::is_told_by_state]): the one before it is let go.
    told: Option<EntryRef>,
    /// The next undos and redos asked for since the model last changed.
    pub(crate) steps: KeptSteps,
}

/// The most bytes that what undoes the entries of a file takes beyond what the file says of them: 8 MiB.
///
/// A writer states what undoes each entry, so the two are the same; a file that leaves it out could make a few bytes hold megabytes.
pub const UNSTATED_INVERSE_BYTES_MAX: usize = 8 << 20;

/// How an undo, a redo or a revert takes its edit back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Turning {
    /// By what undoes the edit's last turn; a keep taken back joins what it kept to its cut
    #[default]
    Joined,
    /// Likewise, but a keep taken back becomes a cut of the entry's own: an entry an older build wrote so
    OwnCut,
    /// By what undoes the entry it names, as older builds did
    Older,
}

/// Undos, redos and reverts in one chain, each taking back the one before it.
///
/// Every one of them walks its chain. A person who undoes and redoes makes chains of two or three: an undo names the edit
/// again, not the redo.
pub const UNDO_DEPTH_MAX: usize = 1024;

/// The result of one call: the inverse, or a refusal.
pub(crate) type Applied = Result<Vec<CallOwned>, Refusal>;

impl ProjectModel {
    /// An empty project.
    pub fn new(project: ProjectId) -> Self {
        Self {
            project,
            state: ProjectState::default(),
            next: BTreeMap::new(),
            entries: BTreeMap::new(),
            order: Vec::new(),
            keepers: BTreeMap::new(),
            negated: BTreeMap::new(),
            turns: Turns::default(),
            touched: BTreeMap::new(),
            actor: ActorId(0),
            made: BTreeMap::new(),
            prepared: BTreeSet::new(),
            turned_put: None,
            wall: Tick(0),
            applied: 0,
            replaying: false,
            turning: Turning::default(),
            children: BTreeMap::new(),
            base: None,
            offered: BTreeMap::new(),
            contributed: Contributed::default(),
            foreign: BTreeMap::new(),
            first_ref: BTreeMap::new(),
            own_actors: BTreeSet::new(),
            carried: BTreeMap::new(),
            carried_items: BTreeMap::new(),
            horizon: BTreeMap::new(),
            paths: KnownPaths::default(),
            clocks_over: 0,
            left_out: BTreeSet::new(),
            slots_unread: 0,
            ahead: BTreeSet::new(),
            unstated: 0,
            unheld: BTreeSet::new(),
            keep_slots: Vec::new(),
            tracks_aside: TouchedTracks::NONE,
            told: None,
            steps: KeptSteps::default(),
        }
    }

    /// The project this one rests on, as its [Create](crate::Create) names it; None for a project of its own.
    pub fn base(&self) -> Option<ProjectId> {
        self.base
    }

    /// Whether entry `at` is the project's own: applied by this model, or before the slots it started from, not by a
    /// project beneath.
    pub fn is_own(&self, at: EntryRef) -> bool {
        self.entries.contains_key(&at) || self.carried.contains_key(&at)
    }

    pub(crate) fn set_base(&mut self, base: Option<ProjectId>) {
        self.base = base;
    }

    /// The actor, wall time and place of entry `at`, applied by this model.
    pub(crate) fn applied_entry(&self, at: EntryRef) -> Option<(ActorId, Tick, u64)> {
        self.entries.get(&at).map(|a| (a.actor, a.wall, a.place))
    }

    /// The call and inverse of entry `at`, applied by this model.
    pub(crate) fn call_and_inverse(&self, at: EntryRef) -> Option<(&CallOwned, &[CallOwned])> {
        self.entries.get(&at).map(|a| (&a.call, a.inverse.as_slice()))
    }

    /// The runs that entry `at` kept clocks of, applied by this model.
    pub(crate) fn runs_kept_by(&self, at: EntryRef) -> &[RunId] {
        self.keepers.get(&at).map_or(&[], |runs| runs)
    }

    /// Whether an entry applied by this model kept clocks of run `run`.
    pub(crate) fn was_kept(&self, run: RunId) -> bool {
        self.keepers.values().any(|runs| runs.contains(&run))
    }

    /// The call of every entry this model holds, and the calls that undo it.
    pub(crate) fn held_calls(&self) -> impl Iterator<Item = &CallOwned> {
        self.entries.values().flat_map(|a| std::iter::once(&a.call).chain(&a.inverse))
    }

    /// Apply `call`, written at `wall` by `actor`, as the next entry of its track: the entry and the calls that undo
    /// it. Nothing changes when it is refused.
    pub fn apply(&mut self, wall: Tick, actor: Actor, call: &CallOwned) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        self.apply_keeping(wall, actor, call, &[])
    }

    /// [Self::apply] of an entry that keeps `clocks` ([Entry::clocks](crate::Entry::clocks)).
    pub fn apply_keeping(
        &mut self,
        wall: Tick,
        actor: Actor,
        call: &CallOwned,
        clocks: &[KeptClock],
    ) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        self.apply_stating(wall, actor, (call, None), clocks)
    }

    /// [Self::apply_keeping] of a call whose entry, read from a file, says that `stated` undoes it. What undoes it in
    /// truth and takes more is held up to [UNSTATED_INVERSE_BYTES_MAX] in all; past that the entry applies and can't be
    /// taken back.
    fn apply_stating(
        &mut self,
        wall: Tick,
        actor: Actor,
        (call, stated): (&CallOwned, Option<&[CallOwned]>),
        clocks: &[KeptClock],
    ) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        let track = call.track();
        if let EntryTrack::Facts(run) = track
            && self.is_foreign(run)
            && changes_data(call)
        {
            return Err(Refusal::WrittenElsewhere { run });
        }
        let ordinal = self.next.get(&track).copied().unwrap_or(0);
        let at = match track {
            EntryTrack::Facts(run) => EntryRef::Fact(FactRef { run, ordinal }),
            EntryTrack::Project => EntryRef::Project(ProjectRef { project: self.project, ordinal }),
        };
        // every call checks before it changes anything: a refused call leaves the model as it was
        let wall_before = core::mem::replace(&mut self.wall, wall);
        let actor_before = core::mem::replace(&mut self.actor, actor.id);
        let slots_before = core::mem::take(&mut self.keep_slots);
        let aside_before = core::mem::take(&mut self.tracks_aside);
        let inverse = match self.take(at, call) {
            Ok(inverse) => inverse,
            Err(refused) => {
                (self.wall, self.actor) = (wall_before, actor_before);
                (self.keep_slots, self.tracks_aside) = (slots_before, aside_before);
                return Err(refused);
            }
        };
        self.steps.forget();
        if call.of().is_none() {
            for s in subjects(at, call, &inverse) {
                self.owns(&s);
                self.touched.entry(s).or_default().push(at);
            }
        }
        match call {
            CallOwned::Create(c) => {
                self.base = c.base;
                self.remerge();
            }
            CallOwned::DefineActor(a) => self.owns_actor(a.id),
            CallOwned::EditPaths(_) | CallOwned::ShowPuts(_) => self.paths.note_edits(at, call),
            _ => {}
        }
        let kept = self.keep_clocks(call, clocks);
        if !kept.is_empty() {
            self.keepers.insert(at, kept);
        }
        let held = if stated.is_some_and(|stated| !self.has_room_for(&inverse, stated)) {
            self.unheld.insert(at);
            Vec::new()
        } else {
            inverse.clone()
        };
        let place = self.applied;
        self.applied += 1;
        self.next.insert(track, ordinal + 1);
        if call.is_told_by_state() {
            // a run may drop data every few seconds for weeks: the file has each entry, the model the newest
            if let Some(before) = self.told.replace(at) {
                self.entries.remove(&before);
            }
        } else {
            self.order.push(at);
        }
        self.entries
            .insert(at, EntryApplied { call: call.clone(), inverse: held, actor: actor.id, wall, place });
        Ok((at, inverse))
    }

    /// Whether what `inverse` takes beyond `stated` still has room; it is counted then.
    fn has_room_for(&mut self, inverse: &[CallOwned], stated: &[CallOwned]) -> bool {
        // as every writer states it: nothing to measure
        if inverse == stated {
            return true;
        }
        let bytes = |calls: &[CallOwned]| {
            // one that does not encode is longer than any entry
            let each = calls.iter().map(|c| c.to_ww_bytes_owned().map_or(usize::MAX, |b| b.len()));
            each.fold(0usize, usize::saturating_add)
        };
        let unstated = self.unstated.saturating_add(bytes(inverse).saturating_sub(bytes(stated)));
        if unstated > UNSTATED_INVERSE_BYTES_MAX {
            return false;
        }
        self.unstated = unstated;
        true
    }

    /// Apply an entry read back from a file, written at `wall`: [Self::apply_keeping] of its call and its clocks.
    ///
    /// An undo of a [Keep](crate::Keep) by an older build made a cut of its own, where one of this build joins the kept
    /// stretch to its cut again. What `entry` says undoes it tells which, and it does the same again: an entry after
    /// it may name that cut.
    pub fn apply_written(&mut self, wall: Tick, entry: &EntryOwned) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        let at = self.next_ref(entry.call.track());
        let own = |c: &CallOwned| matches!(c, CallOwned::Keep(k) if EntryRef::Fact(k.of) == at);
        let own_cut = entry.call.of().is_some() && entry.inverse.iter().any(own);
        self.apply_turning(if own_cut { Turning::OwnCut } else { Turning::Joined }, wall, entry)
    }

    /// [Self::apply_written] by the rule of older builds: an undo, a redo or a revert applies what undoes the entry it
    /// names, also where that edit was undone and redone since. Only a check asks for it, to know a state they made.
    pub fn apply_as_older_builds(&mut self, wall: Tick, entry: &EntryOwned) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        self.apply_turning(Turning::Older, wall, entry)
    }

    fn apply_turning(&mut self, turning: Turning, wall: Tick, entry: &EntryOwned) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        self.turning = turning;
        let applied = self.apply_stating(wall, entry.actor, (&entry.call, Some(&entry.inverse)), &entry.clocks);
        self.turning = Turning::Joined;
        applied
    }

    /// The entry the next call on `track` becomes: the id of a user item that call creates.
    pub fn next_ref(&self, track: EntryTrack) -> EntryRef {
        let ordinal = self.next.get(&track).copied().unwrap_or(0);
        match track {
            EntryTrack::Facts(run) => EntryRef::Fact(FactRef { run, ordinal }),
            EntryTrack::Project => EntryRef::Project(ProjectRef { project: self.project, ordinal }),
        }
    }

    /// The call entry `at` made, in this project or a band beneath; none for an entry not applied.
    pub fn call_of(&self, at: EntryRef) -> Option<&CallOwned> {
        match self.entry_holder(at) {
            Some(m) => m.call_of(at),
            None => self.entries.get(&at).map(|a| &a.call),
        }
    }

    /// Whether entry `at` is in force: applied, and not taken back by an undo, a redo or a revert in force.
    pub fn in_force(&self, at: EntryRef) -> bool {
        match self.entry_holder(at) {
            Some(m) => m.in_force(at),
            None if self.entries.contains_key(&at) => !self.negated.contains_key(&at),
            None => self.carried.get(&at).is_some_and(|m| m.in_force),
        }
    }

    /// The undo `actor` makes next: of its newest edit in force, in file order across every track. An edit is an
    /// entry with an inverse that is not an undo or a redo; a revert is one. None when it has no edit in force.
    pub fn undo_next(&self, actor: ActorId) -> Option<CallOwned> {
        self.step((actor, Way::Undo, UndoKinds::NONE)).map(|s| s.call.clone())
    }

    /// The redo `actor` makes next: of its newest undo in force made after its last edit in force. None when an edit
    /// of its own came after its undos, or it undid nothing.
    pub fn redo_next(&self, actor: ActorId) -> Option<CallOwned> {
        self.step((actor, Way::Redo, UndoKinds::NONE)).map(|s| s.call.clone())
    }

    /// The entries of `actor` in force, the newest first, in file order across every track.
    pub(crate) fn edits_back(&self, actor: ActorId) -> impl Iterator<Item = EntryRef> + '_ {
        let of = move |at: &EntryRef| self.entries.get(at).is_some_and(|a| a.actor == actor);
        self.order.iter().rev().copied().filter(of).filter(|at| self.in_force(*at))
    }

    /// The entry that last put user item `id`, its version: the newest entry in force that changed it. None for an
    /// item the project doesn't hold.
    pub fn item_version(&self, id: EntryRef) -> Option<EntryRef> {
        self.state.items.get(&id)?;
        match self.item_holder(id) {
            Some(m) => m.item_version(id),
            None => self.writer(&Subject::Item(id)),
        }
    }

    /// The model of a band beneath that holds user item `id` as it gave it; none for an item this project changed.
    fn item_holder(&self, id: EntryRef) -> Option<&Self> {
        if !self.contributed.items.contains(&id) {
            return None;
        }
        self.entry_holder(id)
    }

    /// The user items whose parent `id` is, in id order: a thread's replies, a comment's drawings.
    pub fn children(&self, id: EntryRef) -> impl Iterator<Item = EntryRef> + '_ {
        self.children.get(&id).into_iter().flatten().copied()
    }

    /// The name of actor `id` its newest definition gives; none for an actor never defined.
    pub fn actor_name(&self, id: ActorId) -> Option<&str> {
        self.state.actors.get(&id).map(|a| a.name.as_str())
    }

    /// The actor who made entry `at`; none for an entry not applied.
    pub fn actor_of(&self, at: EntryRef) -> Option<ActorId> {
        match self.entry_holder(at) {
            Some(m) => m.actor_of(at),
            None => self.mark(at).map(|m| m.actor),
        }
    }

    /// The wall time entry `at` was written at; none for an entry not applied.
    pub fn wall_of(&self, at: EntryRef) -> Option<Tick> {
        match self.entry_holder(at) {
            Some(m) => m.wall_of(at),
            None => self.mark(at).map(|m| m.wall),
        }
    }

    /// The name the [PutItems](crate::PutItems) that first put item `id` credits it to; none for another item.
    pub fn credit_of(&self, id: EntryRef) -> Option<&str> {
        let made = *self.item_entries(id).first()?;
        let Some(call) = self.call_of(made) else {
            return self.carried_items.get(&id)?.credit.as_deref();
        };
        let CallOwned::PutItems(p) = call else {
            return None;
        };
        let k = made.item_k(id)?;
        p.items.get(k)?.credit.as_deref()
    }

    /// The entries that changed user item `id`, in file order, whether in force or not: its puts and deletes, a
    /// delete of its parent among them. Undos, redos and reverts are not listed; their entries name the ones they
    /// take back. The first is the entry that made the item.
    pub fn item_entries(&self, id: EntryRef) -> &[EntryRef] {
        match self.item_holder(id) {
            Some(m) => m.item_entries(id),
            None => self.touched.get(&Subject::Item(id)).map_or(&[], Vec::as_slice),
        }
    }

    /// The entry in force that took user item `id` away: its delete, or the undo or revert of the put that made it.
    /// A [Revert](crate::Revert) of it brings the item back. None while the item is there, or for an id never put.
    pub fn item_gone_by(&self, id: EntryRef) -> Option<EntryRef> {
        if self.state.items.contains_key(&id) {
            return None;
        }
        let subject = Subject::Item(id);
        // the newest entry in force whose change, or that of the edit it takes back, is on the item
        let found = self.order.iter().rev().copied().filter(|at| self.in_force(*at)).find(|at| {
            let mut x = *at;
            while let Some(of) = self.entries.get(&x).and_then(|a| a.call.of()) {
                x = of;
            }
            self.entries.get(&x).is_some_and(|e| subjects(x, &e.call, &e.inverse).contains(&subject))
        });
        found.or_else(|| self.carried_items.get(&id)?.gone_by)
    }

    /// The layers of pins of `track`, oldest pin first: each above every put, a newer one above an older.
    pub(crate) fn pin_layers(&self, track: TrackId) -> Vec<(EntryRef, RunId, Option<ClockSpan>)> {
        let mut pins: Vec<(u64, EntryRef, RunId, Option<ClockSpan>)> = self
            .state
            .pins
            .range((track, RunId { record: [0; 16], nonce: 0 })..)
            .take_while(|((t, _), _)| *t == track)
            .filter_map(|((t, run), range)| {
                let at = self.writer(&Subject::Pin(*t, *run))?;
                Some((self.mark(at)?.place, at, *run, *range))
            })
            .collect();
        pins.sort_by_key(|p| p.0);
        pins.into_iter().map(|(_, at, run, range)| (at, run, range)).collect()
    }

    /// Whether entry `at` is an edit: it has an inverse and is not an undo or a redo.
    pub(crate) fn is_edit(&self, at: EntryRef) -> bool {
        self.entries
            .get(&at)
            .is_some_and(|a| !a.inverse.is_empty() && !matches!(a.call, CallOwned::Undo(_) | CallOwned::Redo(_)))
    }

    /// The newest entry in force that changed `subject`.
    pub(crate) fn writer(&self, subject: &Subject) -> Option<EntryRef> {
        self.touched.get(subject)?.iter().rev().find(|at| self.in_force(**at)).copied()
    }

    /// Apply `call` at `at`, in whichever group it belongs to.
    fn take(&mut self, at: EntryRef, call: &CallOwned) -> Applied {
        if let Some(r) = self.run_call(at, call) {
            return r;
        }
        if let Some(r) = self.keep_call(at, call) {
            return r;
        }
        if let Some(r) = self.file_call(call) {
            return r;
        }
        if let CallOwned::PutItems(p) = call {
            return self.put_items(at, p);
        }
        if let CallOwned::EditItems(e) = call {
            return self.edit_items(at, &e.edits);
        }
        if let CallOwned::EditPaths(e) = call {
            let edits = self.edit_paths(&e.edits)?;
            return Ok(vec![CallOwned::EditPaths(EditPathsOwned { edits })]);
        }
        if let CallOwned::ShowPuts(s) = call {
            return self.show_puts(at, s);
        }
        if let Some(r) = self.user_call(call) {
            return r;
        }
        if let Some(r) = self.undo_call(at, call) {
            return r;
        }
        match call {
            CallOwned::Reference(r) => return self.reference(r),
            CallOwned::Dereference(d) => return self.dereference(d.project),
            CallOwned::Absorb(a) => return self.absorb(a),
            CallOwned::PutBlob(p) => return self.put_blob(p),
            CallOwned::DropBlobs(d) => self.drop_blobs(d),
            CallOwned::Need(n) => return self.need(n),
            _ => {}
        }
        // create, opened, saved as, store transactions, restore points, combine: recorded, nothing undoes them
        Ok(Vec::new())
    }

    /// Who makes the entry being applied, and when.
    pub(crate) fn turned_by_now(&self) -> (ActorId, Tick) {
        (self.actor, self.wall)
    }

    fn run(&mut self, run: RunId) -> Result<&mut RunState, Refusal> {
        self.state.runs.get_mut(&run).ok_or(Refusal::Missing(Missing::Run(run)))
    }

    fn has_tracks<'a>(&self, run: RunId, tracks: impl IntoIterator<Item = &'a TrackId>) -> Result<(), Refusal> {
        let r = self.state.runs.get(&run).ok_or(Refusal::Missing(Missing::Run(run)))?;
        match tracks.into_iter().find(|t| !r.tracks.contains(t)) {
            Some(&track) => Err(Refusal::Missing(Missing::Track { run, track })),
            None => Ok(()),
        }
    }

    /// The calls about one run; none for another call.
    fn run_call(&mut self, at: EntryRef, call: &CallOwned) -> Option<Applied> {
        Some(match call {
            CallOwned::Began(t) if self.state.runs.contains_key(&t.run) => Err(Refusal::BeganAlready { run: t.run }),
            CallOwned::Began(t) => {
                let tracks = t.tracks.iter().copied().collect();
                let began = self.applied;
                self.state.runs.insert(t.run, RunState { tracks, began, opened: began, ..RunState::default() });
                Ok(Vec::new())
            }
            CallOwned::TracksAdded(t) => self.run(t.run).map(|r| {
                r.tracks.extend(t.tracks.iter().copied());
                Vec::new()
            }),
            CallOwned::Put(p) => self.put(at, p),
            CallOwned::Withdraw(w) => self.withdraw(w),
            CallOwned::Cut(c) => self.cut(at, c),
            CallOwned::Keep(k) => self.keep(k),
            CallOwned::Abort(a) => self.run(a.run).map(|r| {
                r.abort = Some(a.reason.clone());
                r.aborted = true;
                Vec::new()
            }),
            CallOwned::Closed(RunOnly { run }) => {
                let at = self.applied;
                self.run(*run).map(|r| {
                    r.closes += 1;
                    r.last_closed = Some(at);
                    Vec::new()
                })
            }
            CallOwned::Recovered(RunOnly { run }) => self.run(*run).map(|r| {
                r.recovered = true;
                Vec::new()
            }),
            CallOwned::Reopened(RunOnly { run }) => {
                let at = self.applied;
                self.run(*run).and_then(|r| {
                    if !r.is_closed() {
                        return Err(Refusal::Open { run: *run });
                    }
                    // a pruned track has no file to write on
                    if let Some(track) = r.pruned.keys().next() {
                        return Err(Refusal::Pruned { run: *run, track: *track });
                    }
                    r.opened = at;
                    (r.aborted, r.recovered) = (false, false);
                    Ok(Vec::new())
                })
            }
            CallOwned::DeleteRun(RunOnly { run }) => self.delete_run(*run),
            CallOwned::RestoreRun(RunOnly { run }) => self.restore_run(*run),
            CallOwned::PruneTrack(p) => self.prune_track(p),
            CallOwned::Gap(g) => self.gap(g),
            CallOwned::GapFrom(g) => self.gap_from(g),
            CallOwned::Evicted(e) => self.evicted(e),
            _ => return None,
        })
    }

    fn put(&mut self, at: EntryRef, p: &PutOwned) -> Applied {
        let EntryRef::Fact(at) = at else {
            unreachable!("a put goes on its run's facts track")
        };
        let over = if let Some(from) = p.from {
            let (known, held) = (self.state.runs.contains_key(&p.run), self.foreign.get(&p.run).copied());
            self.take_run(p.run, from)?;
            let over = self.puts_over(p).inspect_err(|_| self.give_back_run(p.run, known, held))?;
            if !known || held != self.foreign.get(&p.run).copied() {
                self.run_came(p.run);
            }
            over
        } else if self.is_foreign(p.run) {
            return Err(Refusal::WrittenElsewhere { run: p.run });
        } else {
            self.puts_over(p)?
        };
        let tracks: BTreeSet<TrackId> = p.tracks.iter().copied().collect();
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        let back = self.replaying.then(|| self.withdrawn(p, &over)).flatten();
        if back.is_none() {
            self.made.insert(at, Made { over: over.clone(), range: p.range, wall: self.wall });
            if p.withheld {
                self.prepared.insert(at);
            }
        }
        let at = back.unwrap_or(at);
        let empty = || PutState { tracks: BTreeSet::new(), range: p.range, over, from: p.from };
        if p.withheld {
            self.state.withheld.entry(at).or_insert_with(empty).tracks.extend(tracks.iter().copied());
        } else {
            let put = PutState { tracks: tracks.clone(), ..empty() };
            if back.is_none() {
                self.state.puts.add(at, put);
            } else {
                self.state.puts.show(at, put);
            }
        }
        Ok(vec![CallOwned::Withdraw(WithdrawOwned { put: at, tracks: tracks.into_iter().collect() })])
    }

    /// The puts that put `p` goes over, of those this model knows; refused where its run or a track of it is not to be
    /// shown.
    fn puts_over(&self, p: &PutOwned) -> Result<Vec<FactRef>, Refusal> {
        match self.state.runs.get(&p.run) {
            Some(r) if r.hidden => return Err(Refusal::Hidden { run: p.run }),
            Some(_) => self.has_tracks(p.run, &p.tracks)?,
            // a run of a project not found: its state is not known here
            None if self.foreign.get(&p.run).is_some_and(|f| f.missing) => {}
            None => return Err(Refusal::Missing(Missing::Run(p.run))),
        }
        let known = |o: &FactRef| self.entries.contains_key(&EntryRef::Fact(*o)) || self.made.contains_key(o);
        // a put of an overlay written before references named the puts of its base it went over: they lie beneath
        let over: Vec<FactRef> = if self.rests_on_others() {
            p.over.iter().copied().filter(known).collect()
        } else {
            p.over.clone()
        };
        if let Some(missing) = over.iter().find(|o| !known(o)) {
            return Err(Refusal::Missing(self.missing_entry(EntryRef::Fact(*missing))));
        }
        Ok(over)
    }

    /// The newest put made of `p`'s run, range and over-references that shows none of its tracks: the put an undone
    /// withdrawal puts them back on, so it keeps its place among the layers.
    /// A withheld put is the one the undone edit names: another put made alike may be shown.
    fn withdrawn(&self, p: &PutOwned, over: &[FactRef]) -> Option<FactRef> {
        if p.withheld {
            return self.turned_put.filter(|at| at.run == p.run && self.made.contains_key(at));
        }
        let fits = |m: &Made| m.over == over && m.range == p.range;
        let shows_none = |at: &FactRef| self.state.puts.get(at).is_none_or(|s| p.tracks.iter().all(|t| !s.tracks.contains(t)));
        let held_back = |at: &FactRef| self.prepared.contains(at) || self.state.withheld.contains_key(at);
        let found = self.made.range(facts_of(p.run)).rev();
        found.into_iter().find(|(at, m)| fits(m) && shows_none(at) && !held_back(at)).map(|(at, _)| *at)
    }

    /// A withdrawal; a new put of the tracks withdrawn, with the put's range and the puts it went over, undoes it. A
    /// withheld put stays withheld.
    fn withdraw(&mut self, w: &WithdrawOwned) -> Applied {
        let withheld = self.state.withheld.contains_key(&w.put);
        let put = if withheld {
            self.state.withheld.get(&w.put)
        } else {
            self.state.puts.get(&w.put)
        };
        let put = put.ok_or(Refusal::Missing(Missing::Entry(EntryRef::Fact(w.put))))?;
        if let Some(&track) = w.tracks.iter().find(|t| !put.tracks.contains(t)) {
            return Err(Refusal::Missing(Missing::Track { run: w.put.run, track }));
        }
        let again = PutOwned {
            run: w.put.run,
            tracks: w.tracks.clone(),
            range: put.range,
            over: put.over.clone(),
            from: put.from,
            withheld,
        };
        if let Some(put) = self.state.withheld.get_mut(&w.put) {
            for t in &w.tracks {
                put.tracks.remove(t);
            }
            if put.tracks.is_empty() {
                self.state.withheld.remove(&w.put);
            }
        } else {
            self.state.puts.take_tracks(w.put, &w.tracks);
        }
        Ok(vec![CallOwned::Put(again)])
    }

    /// A cut; a keep of its whole reach undoes it.
    fn cut(&mut self, at: EntryRef, c: &CutOwned) -> Applied {
        let EntryRef::Fact(at) = at else {
            unreachable!("a cut goes on its run's facts track")
        };
        self.has_tracks(c.run, c.stretches.iter().map(|s| &s.track))?;
        self.state.cuts.insert(at, CutState { stretches: c.stretches.clone(), keeps: Vec::new() });
        let whole = c.stretches.iter().map(|s| Stretch { frontier: None, ..*s }).collect();
        Ok(vec![CallOwned::Keep(KeepOwned { of: at, stretches: whole })])
    }

    /// A keep; a new cut undoes it, with the frontier the cut had: of what the keep kept that no earlier keep did, or,
    /// where the keep fixed an open frontier, of all the cut still removed. Its [Undo](crate::Undo) joins it to its cut
    /// instead ([Self::join]).
    fn keep(&mut self, k: &KeepOwned) -> Applied {
        let cut = self.state.cuts.get_mut(&k.of).ok_or(Refusal::Missing(Missing::Entry(EntryRef::Fact(k.of))))?;
        let again = cut_again(cut, &k.stretches);
        cut.keeps.push(k.stretches.clone());
        if again.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![CallOwned::Cut(CutOwned { run: k.of.run, stretches: again, why: None })])
    }

    fn delete_run(&mut self, run: RunId) -> Applied {
        let of_path = self.paths_of_run(run).next().is_some();
        let put = self.state.puts.range(facts_of(run)).next().is_some();
        if of_path || put || self.state.pins.keys().any(|(_, r)| *r == run) {
            return Err(Refusal::Shown { run });
        }
        let r = self.run(run)?;
        if !r.is_closed() {
            return Err(Refusal::Open { run });
        }
        if r.hidden {
            return Err(Refusal::Hidden { run });
        }
        r.hidden = true;
        Ok(vec![CallOwned::RestoreRun(RunOnly { run })])
    }

    fn restore_run(&mut self, run: RunId) -> Applied {
        let r = self.run(run)?;
        if !r.hidden {
            return Err(Refusal::NotHidden { run });
        }
        if r.removed {
            return Err(Refusal::Removed { run });
        }
        r.hidden = false;
        Ok(vec![CallOwned::DeleteRun(RunOnly { run })])
    }

    /// A track's data pruned, its head kept; nothing undoes it.
    fn prune_track(&mut self, p: &PruneTrack) -> Applied {
        let PruneTrack { run, track, head } = *p;
        self.prune_refusal(run, track)?;
        self.run(run)?.pruned.insert(track, head);
        Ok(Vec::new())
    }

    fn gap(&mut self, g: &Gap) -> Applied {
        self.has_tracks(g.run, [&g.track])?;
        let r = self.run(g.run)?;
        if r.removed {
            return Err(Refusal::Removed { run: g.run });
        }
        if r.open_gaps.get(&g.track) == Some(&g.span.start()) {
            r.open_gaps.remove(&g.track);
        }
        if !g.span.is_instant() {
            add_gap(r.gaps.entry(g.track).or_default(), g.span);
        }
        Ok(Vec::new())
    }

    fn gap_from(&mut self, g: &crate::GapFrom) -> Applied {
        self.has_tracks(g.run, [&g.track])?;
        let r = self.run(g.run)?;
        if r.removed {
            return Err(Refusal::Removed { run: g.run });
        }
        // the earliest stays: a track said to record nothing already still doesn't
        r.open_gaps.entry(g.track).and_modify(|from| *from = (*from).min(g.from)).or_insert(g.from);
        Ok(Vec::new())
    }

    fn evicted(&mut self, e: &EvictedOwned) -> Applied {
        self.has_tracks(e.run, e.tracks.iter().map(|t| &t.track))?;
        let wall = self.wall;
        let r = self.run(e.run)?;
        if r.removed {
            return Err(Refusal::Removed { run: e.run });
        }
        let mut of_track: BTreeMap<TrackId, Vec<Eviction>> = BTreeMap::new();
        for t in e.tracks.iter().filter(|t| !t.span.is_instant()) {
            let eviction = Eviction { span: t.span, bytes_max: e.bytes_max, first: wall, last: wall };
            of_track.entry(t.track).or_default().push(eviction);
        }
        for (track, new) in of_track {
            add_evictions(r.evicted.entry(track).or_default(), new);
        }
        Ok(Vec::new())
    }

    /// Why a prune of track `track` of run `run` would be refused now, as [Call::PruneTrack](crate::Call::PruneTrack)
    /// checks it: what a writer asks before it writes the head the prune names.
    pub fn prune_refusal(&self, run: RunId, track: TrackId) -> Result<(), Refusal> {
        self.has_tracks(run, [&track])?;
        let r = self.state.runs.get(&run).ok_or(Refusal::Missing(Missing::Run(run)))?;
        if !r.is_closed() {
            return Err(Refusal::Open { run });
        }
        if r.removed {
            return Err(Refusal::Removed { run });
        }
        if r.pruned.contains_key(&track) {
            return Err(Refusal::Pruned { run, track });
        }
        Ok(())
    }

    /// The calls about files of the project: attached files, mirrors, compact and prune; none for another call.
    fn file_call(&mut self, call: &CallOwned) -> Option<Applied> {
        let files = &mut self.state.files;
        Some(match call {
            CallOwned::Attach(a) if files.contains_key(&a.file) => Ok(Vec::new()),
            CallOwned::Attach(a) => {
                files.insert(a.file, a.clone());
                Ok(vec![CallOwned::Detach(crate::entry::Detach { file: a.file })])
            }
            CallOwned::Relink(l) => match files.get_mut(&l.file) {
                None => Err(Refusal::Missing(Missing::File(l.file))),
                Some(a) => {
                    let old = core::mem::replace(&mut a.path, l.path.clone());
                    Ok(vec![CallOwned::Relink(RelinkOwned { file: l.file, path: old })])
                }
            },
            CallOwned::Detach(d) => match files.remove(&d.file) {
                None => Err(Refusal::Missing(Missing::File(d.file))),
                Some(a) => Ok(vec![CallOwned::Attach(a)]),
            },
            CallOwned::SetMirror(m) => Ok(match self.state.mirrors.insert(m.path.clone(), m.tracks.clone()) {
                Some(old) => vec![CallOwned::SetMirror(SetMirrorOwned { path: m.path.clone(), tracks: old })],
                None => vec![CallOwned::EndMirror(EndMirrorOwned { path: m.path.clone() })],
            }),
            CallOwned::EndMirror(EndMirrorOwned { path }) => Ok(match self.state.mirrors.remove(path) {
                Some(tracks) => vec![CallOwned::SetMirror(SetMirrorOwned { path: path.clone(), tracks })],
                None => Vec::new(),
            }),
            CallOwned::MirrorFailed(f) => {
                self.state.mirrors.remove(&f.path);
                Ok(Vec::new())
            }
            CallOwned::Compact(c) => {
                let done = self.compact(&c.runs, &c.clocks);
                self.forget_clocks(if done.is_ok() { &c.forgets } else { &[] });
                done
            }
            CallOwned::Prune(p) => {
                let done = self.prune(p.runs.as_deref().unwrap_or_default());
                self.forget_clocks(if done.is_ok() { &p.forgets } else { &[] });
                done
            }
            _ => return None,
        })
    }

    /// Closed runs whose pieces a prune removed leave the project: their slots, puts, cuts and pins go, and an entry
    /// naming them is refused from now on. No inverse: their bytes are gone.
    fn prune(&mut self, runs: &[RunId]) -> Applied {
        for run in runs {
            if !self.run(*run)?.is_closed() {
                return Err(Refusal::Open { run: *run });
            }
        }
        if runs.is_empty() {
            return Ok(Vec::new());
        }
        let runs: BTreeSet<RunId> = runs.iter().copied().collect();
        for run in &runs {
            self.state.runs.remove(run);
            remove_facts(&mut self.state.cuts, *run);
            remove_facts(&mut self.state.withheld, *run);
            remove_facts(&mut self.made, *run);
            self.next.remove(&EntryTrack::Facts(*run));
        }
        self.state.puts.prune(&runs);
        self.state.pins.retain(|(_, r), _| !runs.contains(r));
        self.prepared.retain(|put| !runs.contains(&put.run));
        Ok(Vec::new())
    }

    /// Hidden runs whose bytes a compact removed: no restore brings them back. `clocks` are what it keeps of theirs.
    fn compact(&mut self, runs: &[RunId], clocks: &[KeptClock]) -> Applied {
        if let Some(&run) = runs.iter().find(|r| self.state.runs.get(r).is_some_and(|r| !r.hidden)) {
            return Err(Refusal::NotHidden { run });
        }
        if let Some(&run) = runs.iter().find(|r| !self.state.runs.contains_key(r)) {
            return Err(Refusal::Missing(Missing::Run(run)));
        }
        // a run may be named again and again: each is taken once, with its own clocks
        let mut of_run: BTreeMap<RunId, Vec<KeptClock>> = runs.iter().map(|run| (*run, Vec::new())).collect();
        for c in clocks {
            if let Some(of) = of_run.get_mut(&c.run) {
                of.push(*c);
            }
        }
        for (run, clocks) in of_run {
            let r = self.run(run)?;
            r.removed = true;
            self.clocks_over += r.take_clocks(clocks);
        }
        Ok(Vec::new())
    }

    /// The calls on user items, map segments and pins; none for another call.
    fn user_call(&mut self, call: &CallOwned) -> Option<Applied> {
        match call {
            CallOwned::Pin(p) => {
                let r = self.state.runs.get(&p.run).ok_or(Refusal::Missing(Missing::Run(p.run)));
                if let Err(e) = r.and_then(|r| if r.hidden { Err(Refusal::Hidden { run: p.run }) } else { Ok(()) }) {
                    return Some(Err(e));
                }
                if let Err(e) = self.has_tracks(p.run, [&p.track]) {
                    return Some(Err(e));
                }
            }
            CallOwned::PutMapSegment(p) => {
                let a0 = p.segment.a0();
                let lies = |o: &MapSegment| o.a0() != a0 && o.a1().is_none_or(|e| a0 < e) && p.segment.a1().is_none_or(|e| o.a0() < e);
                let (from, to) = p.clocks();
                if let Some(o) = self.state.manual(from, to).find(|o| lies(&o.segment)) {
                    return Some(Err(Refusal::MapOverlap { a0: o.segment.a0() }));
                }
            }
            _ => {}
        }
        match call {
            CallOwned::PutItem(item) => return Some(self.put_item(item)),
            CallOwned::DeleteItem(DeleteItem { id }) => return Some(self.delete_item(*id)),
            _ => {}
        }
        let s = &mut self.state;
        Some(match call {
            CallOwned::DefineActor(a) if a.name.len() > ACTOR_NAME_BYTES_MAX => Err(over(Limit::ActorNameBytes)),
            CallOwned::DefineActor(a) => {
                s.actors.insert(a.id, a.clone());
                Ok(Vec::new())
            }
            CallOwned::PutMapSegment(p) => {
                let (from, to) = p.clocks();
                let key = (from, to, p.segment.a0());
                Ok(vec![
                    match s.segments.insert(key, ManualSegment { segment: p.segment, one_way: p.one_way }) {
                        Some(old) => CallOwned::PutMapSegment(PutMapSegment { segment: old.segment, one_way: old.one_way, ..*p }),
                        None => CallOwned::DropMapSegment(DropMapSegment {
                            from: p.from,
                            to: p.to,
                            a0: p.segment.a0(),
                            from_run: p.from_run,
                            to_run: p.to_run,
                        }),
                    },
                ])
            }
            CallOwned::DropMapSegment(d) => match s.segments.remove(&(d.clocks().0, d.clocks().1, d.a0)) {
                Some(m) => Ok(vec![CallOwned::PutMapSegment(PutMapSegment {
                    from: d.from,
                    to: d.to,
                    segment: m.segment,
                    one_way: m.one_way,
                    from_run: d.from_run,
                    to_run: d.to_run,
                })]),
                None => Ok(Vec::new()),
            },
            CallOwned::Pin(p) => {
                s.puts.change(p.track);
                Ok(vec![match s.pins.insert((p.track, p.run), p.range) {
                    Some(range) => CallOwned::Pin(Pin { range, ..*p }),
                    None => CallOwned::Unpin(Unpin { track: p.track, run: p.run }),
                }])
            }
            CallOwned::Unpin(u) => {
                s.puts.change(u.track);
                Ok(match s.pins.remove(&(u.track, u.run)) {
                    Some(range) => vec![CallOwned::Pin(Pin { track: u.track, run: u.run, range })],
                    None => Vec::new(),
                })
            }
            _ => return None,
        })
    }

    /// A user item put, new or over the one with its id; a delete or the old item undoes it.
    fn put_item(&mut self, item: &UserItemOwned) -> Applied {
        check_item(item)?;
        if let Some(parent) = item.parent {
            let p = self.state.items.get(&parent).ok_or(Refusal::User(UserRefusal::ParentGone { parent }))?;
            if p.parent.is_some() || parent == item.id || self.children.contains_key(&item.id) {
                return Err(Refusal::User(UserRefusal::Nested { parent }));
            }
        }
        let old = self.state.items.insert(item.id, item.clone());
        if let Some(parent) = old.as_ref().and_then(|o| o.parent) {
            self.unlink(parent, item.id);
        }
        if let Some(parent) = item.parent {
            self.children.entry(parent).or_default().insert(item.id);
        }
        Ok(vec![match old {
            Some(old) => CallOwned::PutItem(old),
            None => CallOwned::DeleteItem(DeleteItem { id: item.id }),
        }])
    }

    /// New user items put by the entry at `at`, all or none; deletes of them, the last first, undo it.
    fn put_items(&mut self, at: EntryRef, put: &PutItemsOwned) -> Applied {
        if put.items.len() > PUT_ITEMS_MAX {
            return Err(over(Limit::Items));
        }
        let mut roots = BTreeSet::new();
        for (k, new) in put.items.iter().enumerate() {
            let item = &new.item;
            if at.item_id(k) != Some(item.id) || self.state.items.contains_key(&item.id) {
                return Err(Refusal::User(UserRefusal::ForeignId { id: item.id }));
            }
            if new.credit.as_ref().is_some_and(|c| c.len() > ACTOR_NAME_BYTES_MAX) {
                return Err(over(Limit::ActorNameBytes));
            }
            check_item(item)?;
            match item.parent {
                None => _ = roots.insert(item.id),
                Some(parent) if roots.contains(&parent) => {}
                Some(parent) => match self.state.items.get(&parent) {
                    Some(p) if p.parent.is_none() => {}
                    Some(_) => return Err(Refusal::User(UserRefusal::Nested { parent })),
                    None => return Err(Refusal::User(UserRefusal::ParentGone { parent })),
                },
            }
        }
        let mut undo = Vec::with_capacity(put.items.len());
        for new in &put.items {
            self.put_item(&new.item)?;
            undo.push(CallOwned::DeleteItem(DeleteItem { id: new.item.id }));
        }
        undo.reverse();
        Ok(undo)
    }

    /// User items put and deleted by the entry at `at`, in order, all or none; the inverses of the edits, the last
    /// edit's first, undo it.
    pub(crate) fn edit_items(&mut self, at: EntryRef, edits: &[ItemEditOwned]) -> Applied {
        if edits.len() > EDIT_ITEMS_MAX {
            return Err(over(Limit::EditItems));
        }
        let mut undo: Vec<Vec<CallOwned>> = Vec::new();
        for (k, e) in edits.iter().enumerate() {
            let step = match e {
                ItemEditOwned::Put(item) => {
                    let known = self.state.items.contains_key(&item.id) || self.touched.contains_key(&Subject::Item(item.id));
                    if known || at.item_id(k) == Some(item.id) {
                        self.put_item(item)
                    } else {
                        Err(Refusal::User(UserRefusal::ForeignId { id: item.id }))
                    }
                }
                ItemEditOwned::Delete(DeleteItem { id }) => self.delete_item(*id),
                ItemEditOwned::Unknown(_) => Err(Refusal::User(UserRefusal::UnknownEdit)),
            };
            match step {
                Ok(u) => undo.push(u),
                Err(r) => {
                    self.roll_back(at, &newest_first(undo));
                    return Err(r);
                }
            }
        }
        Ok(newest_first(undo))
    }

    /// What the refused entry at `at` changed before the refusal, taken back by `undo`, the inverses, newest first.
    pub(crate) fn roll_back(&mut self, at: EntryRef, undo: &[CallOwned]) {
        for call in undo {
            let back = match call {
                CallOwned::PutItem(item) => self.put_item(item),
                CallOwned::DeleteItem(DeleteItem { id }) => self.delete_item(*id),
                CallOwned::ShowPuts(s) => self.show_puts(at, s),
                _ => unreachable!("a list of calls undoes only changes of user items and of puts shown"),
            };
            back.expect("an inverse applied newest first meets the state its edit left");
        }
    }

    /// A user item deleted with its children; puts of it and then of each child undo it.
    fn delete_item(&mut self, id: EntryRef) -> Applied {
        let old = self.state.items.remove(&id).ok_or(Refusal::Missing(Missing::Entry(id)))?;
        if let Some(parent) = old.parent {
            self.unlink(parent, id);
        }
        let mut undo = vec![CallOwned::PutItem(old)];
        for child in self.children.remove(&id).into_iter().flatten() {
            let child = self.state.items.remove(&child).expect("the children index names only items the model holds");
            undo.push(CallOwned::PutItem(child));
        }
        Ok(undo)
    }

    /// `child` no longer has `parent` as its parent.
    fn unlink(&mut self, parent: EntryRef, child: EntryRef) {
        if let Some(c) = self.children.get_mut(&parent) {
            c.remove(&child);
            if c.is_empty() {
                self.children.remove(&parent);
            }
        }
    }

    /// Undo, redo and revert; none for another call. Each applies the named entry's inverse, and its own inverse is
    /// what undoes that.
    fn undo_call(&mut self, at: EntryRef, call: &CallOwned) -> Option<Applied> {
        let of = call.of()?;
        Some(self.negate(at, of, call))
    }

    /// Take entry `of` back by `call`, the entry at `at`: an undo or a redo of this actor's entry only, a redo of an
    /// undo or a revert only.
    fn negate(&mut self, at: EntryRef, of: EntryRef, call: &CallOwned) -> Applied {
        let a = self.entries.get(&of).ok_or(Refusal::Missing(self.missing_entry(of)))?;
        let own = !matches!(call, CallOwned::Revert(_));
        let redo = matches!(call, CallOwned::Redo(_));
        if own && a.actor != self.actor {
            return Err(Refusal::OtherActor { of });
        }
        let undoes = matches!(a.call, CallOwned::Undo(_) | CallOwned::Revert(_));
        let (edit, leaves) = self.turned_by(of);
        let nothing = self.entries.get(&edit).is_some_and(|e| e.inverse.is_empty());
        if nothing || !self.in_force(of) || (redo && !undoes) {
            return Err(Refusal::NotUndoable { of });
        }
        self.check_chain(of)?;
        if self.turning != Turning::Older && self.in_force(edit) != leaves {
            // an undo and a revert both took the edit back, or both brought it back: the state is as this call wants it
            self.flip(of, at);
            return Ok(Vec::new());
        }
        let from = if self.turning == Turning::Older {
            of
        } else {
            self.turns.last(edit)
        };
        if self.unheld.contains(&from) {
            return Err(Refusal::Missing(Missing::Inverse(from)));
        }
        let undoes = if let Some(undoes) = self.keep_applied(from).cloned().and_then(|k| self.join(k)) {
            undoes
        } else {
            let (_, inverse) = self.call_and_inverse(from).expect("an edit is turned only by entries the model applied");
            let inverse = inverse.to_vec();
            self.turned_put = self.put_of_edit(edit);
            let applied = self.apply_all(at, &inverse);
            self.turned_put = None;
            applied.map_err(|r| self.earlier_gone(of, edit, &r).unwrap_or(r))?
        };
        self.flip(of, at);
        self.turns.turn(edit, at);
        Ok(undoes)
    }

    /// The put that entry `edit` made or withdrew tracks of; none for another edit.
    fn put_of_edit(&self, edit: EntryRef) -> Option<FactRef> {
        match (&self.entries.get(&edit)?.call, edit) {
            (CallOwned::Put(_), EntryRef::Fact(at)) => Some(at),
            (CallOwned::Withdraw(w), _) => Some(w.put),
            _ => None,
        }
    }

    /// The calls an undo, a redo or a revert of entry `of` would apply now; none where the state is already as it wants
    /// it. Whether it goes is asked by applying it.
    pub(crate) fn taking_back(&self, of: EntryRef) -> &[CallOwned] {
        let (edit, leaves) = self.turned_by(of);
        if self.in_force(edit) != leaves {
            return &[];
        }
        self.call_and_inverse(self.turns.last(edit)).map_or(&[], |(_, inverse)| inverse)
    }

    /// The keep that taking entry `of` back joins to its cut; none where it takes back none.
    pub(crate) fn keep_joined(&self, of: EntryRef) -> Option<&KeepOwned> {
        self.keep_applied(self.turns.last(self.turned_by(of).0))
    }

    /// The keep that entry `from` made: by its own call, or as the undo or the redo of another; none where it made none.
    fn keep_applied(&self, from: EntryRef) -> Option<&KeepOwned> {
        let (call, _) = self.call_and_inverse(from)?;
        let made = if call.of().is_some() {
            let (_, applied) = self.call_and_inverse(self.turns.applied_by(from)?)?;
            applied
        } else {
            core::slice::from_ref(call)
        };
        match made {
            [CallOwned::Keep(k)] => Some(k),
            _ => None,
        }
    }

    /// The stretches `k` kept removed by their cut again, as if it had not been made; the keep again undoes that. None
    /// where the cut has no such keep, and for an entry that took it back by a cut of its own.
    fn join(&mut self, k: KeepOwned) -> Option<Vec<CallOwned>> {
        if self.turning != Turning::Joined {
            return None;
        }
        let keeps = &mut self.state.cuts.get_mut(&k.of)?.keeps;
        let i = keeps.iter().rposition(|kept| *kept == k.stretches)?;
        keeps.remove(i);
        Some(vec![CallOwned::Keep(k)])
    }

    /// The edit at the end of the chain of entries `of` names, and whether it leaves force when `of` is taken back.
    pub(crate) fn turned_by(&self, of: EntryRef) -> (EntryRef, bool) {
        let (mut x, mut leaves) = (of, true);
        while let Some(t) = self.entries.get(&x).and_then(|a| a.call.of()) {
            (x, leaves) = (t, !leaves);
        }
        (x, leaves)
    }

    /// The refusal that names why edit `edit` can't come back by taking `of` back: since it left, an entry took back an
    /// earlier change of the same, which `edit` was made on. None where no entry did, and where `why`, the refusal of
    /// the change itself, is not that something is missing.
    fn earlier_gone(&self, of: EntryRef, edit: EntryRef, why: &Refusal) -> Option<Refusal> {
        let missing = match why {
            Refusal::Missing(Missing::Entry(_) | Missing::Track { .. } | Missing::File(_) | Missing::Reference(_))
            | Refusal::User(
                UserRefusal::ParentGone { .. } | UserRefusal::Puts(PutsRefusal::NotShown { .. } | PutsRefusal::NotWithheld { .. }),
            ) => true,
            Refusal::User(UserRefusal::Path(p)) => p.why == PathFault::NotThere,
            _ => false,
        };
        if !missing || self.in_force(edit) {
            return None;
        }
        let e = self.entries.get(&edit)?;
        let left = self.entries.get(&self.turns.last(edit))?.place;
        let subjects = subjects(edit, &e.call, &e.inverse);
        let earlier = subjects.iter().filter_map(|s| self.touched.get(s)).flatten();
        let gone = earlier
            .filter(|at| self.entries.get(*at).is_some_and(|a| a.place < e.place))
            .filter_map(|at| self.negated.get(at));
        let by = gone
            .filter_map(|by| Some((self.entries.get(by)?.place, *by)))
            .filter(|(place, _)| *place > left)
            .max()?
            .1;
        Some(Refusal::ChangedSince { of, by })
    }

    /// Refused where taking `of` back changes back what a later entry in force changed: along the chain of entries
    /// each names, `of` leaves force, the one it names comes back, the one that names leaves, until an edit.
    fn check_chain(&self, of: EntryRef) -> Result<(), Refusal> {
        let mut x = of;
        let mut leaves = true;
        let mut depth = 0;
        while let Some(t) = self.entries.get(&x).and_then(|a| a.call.of()) {
            x = t;
            leaves = !leaves;
            depth += 1;
            if depth >= UNDO_DEPTH_MAX {
                return Err(Refusal::NotUndoable { of });
            }
        }
        let Some(edit) = self.entries.get(&x) else {
            return Err(Refusal::Missing(self.missing_entry(x)));
        };
        for s in subjects(x, &edit.call, &edit.inverse) {
            let later = self.touched.get(&s).into_iter().flatten().rev().find(|at| self.in_force(**at));
            match later {
                Some(by) if leaves && *by != x => return Err(Refusal::ChangedSince { of, by: *by }),
                Some(by) if !leaves && self.entries.get(by).is_some_and(|b| b.place > edit.place) => {
                    return Err(Refusal::ChangedSince { of, by: *by });
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Entry `of` leaves force, taken back by `by`; the entry it names, if any, comes back, and so on down the chain.
    fn flip(&mut self, of: EntryRef, by: EntryRef) {
        let mut x = of;
        let mut taken_by = Some(by);
        loop {
            match taken_by {
                Some(n) => self.negated.insert(x, n),
                None => self.negated.remove(&x),
            };
            let Some(t) = self.entries.get(&x).and_then(|a| a.call.of()) else {
                break;
            };
            taken_by = if taken_by.is_some() { None } else { Some(x) };
            x = t;
        }
    }

    /// Apply `calls` in order as parts of the entry at `at`, all or none; the calls that undo them all, in the order to
    /// apply.
    fn apply_all(&mut self, at: EntryRef, calls: &[CallOwned]) -> Applied {
        let replaying = core::mem::replace(&mut self.replaying, true);
        let mut undoes = Vec::new();
        for c in calls {
            match self.take(at, c) {
                Ok(u) => undoes.push(u),
                Err(r) => {
                    // more than one call undoes only an edit of user items and a ShowPuts
                    self.roll_back(at, &newest_first(undoes));
                    self.replaying = replaying;
                    return Err(r);
                }
            }
        }
        self.replaying = replaying;
        Ok(newest_first(undoes))
    }
}

/// The calls that undo steps made in order, each with those that undo it: the last step's first.
fn newest_first(steps: Vec<Vec<CallOwned>>) -> Vec<CallOwned> {
    steps.into_iter().rev().flatten().collect()
}

/// The entries of run `run`'s facts track.
pub(crate) fn facts_of(run: RunId) -> core::ops::RangeInclusive<FactRef> {
    FactRef { run, ordinal: 0 }..=FactRef { run, ordinal: u64::MAX }
}

/// Remove what `of` has of run `run`'s entries.
fn remove_facts<V>(of: &mut BTreeMap<FactRef, V>, run: RunId) {
    let facts: Vec<FactRef> = of.range(facts_of(run)).map(|(f, _)| *f).collect();
    for f in facts {
        of.remove(&f);
    }
}

/// The refusal of a list or a text longer than `limit`.
fn over(limit: Limit) -> Refusal {
    Refusal::User(UserRefusal::OverLimit(limit))
}

/// The limits of a user item: its anchors, and a comment's text and tags.
fn check_item(item: &UserItemOwned) -> Result<(), Refusal> {
    if item.anchors.len() > ANCHORS_MAX {
        return Err(over(Limit::Anchors));
    }
    if item.attachments.len() > ATTACHMENTS_MAX {
        return Err(over(Limit::Attachments));
    }
    // a refusal is a wire value: the decode error's detail does not cross it
    match item.clip() {
        Some(Ok(clip)) => return check_clip(item, &clip),
        Some(Err(_)) => return Err(Refusal::User(UserRefusal::BadClip)),
        None => {}
    }
    let comment = match item.comment() {
        None => return Ok(()),
        Some(Ok(c)) => c,
        Some(Err(_)) => return Err(Refusal::User(UserRefusal::Malformed)),
    };
    if comment.text.len() > TEXT_BYTES_MAX {
        return Err(over(Limit::TextBytes));
    }
    if comment.tags.len() > TAGS_MAX {
        return Err(over(Limit::Tags));
    }
    if comment.tags.iter().any(|t| t.len() > TAG_BYTES_MAX) {
        return Err(over(Limit::TagBytes));
    }
    Ok(())
}

/// Refused for a clip that breaks a rule of [Clip](crate::Clip) on `item`'s anchors.
fn check_clip(item: &UserItemOwned, clip: &ClipOwned) -> Result<(), Refusal> {
    let bad = Err(Refusal::User(UserRefusal::BadClip));
    if clip.name.len() > CLIP_NAME_BYTES_MAX {
        return Err(over(Limit::ClipNameBytes));
    }
    if clip.sources.len() > CLIP_SOURCES_MAX {
        return Err(over(Limit::ClipSources));
    }
    if clip.effects.len() > CLIP_EFFECTS_MAX {
        return Err(over(Limit::ClipEffects));
    }
    if clip.sources.is_empty() {
        return bad;
    }
    let on_track = |a: &AnchorOwned| matches!(a.on, OnOwned::Track(_)) && matches!(a.place, Place::Span(s) if !s.is_instant());
    if !item.anchors.iter().all(on_track) {
        return bad;
    }
    let plays = |s: &ClipSource| item.anchors.len() > usize::from(s.anchor) && !s.range.is_instant();
    if !clip.sources.iter().all(plays) {
        return bad;
    }
    Ok(())
}

/// What the entry at `at` making `call`, undone by `inverse`, changes; nothing for an undo, a redo or a revert, whose
/// changes are those of the entry they name. A delete of a user item changes its children too, which its inverse puts.
pub(crate) fn subjects(at: EntryRef, call: &CallOwned, inverse: &[CallOwned]) -> Vec<Subject> {
    let fact = |at: EntryRef| match at {
        EntryRef::Fact(f) => Some(f),
        EntryRef::Project(_) => None,
    };
    match call {
        CallOwned::Put(_) => fact(at).map(Subject::Put).into_iter().collect(),
        CallOwned::Withdraw(w) => vec![Subject::Put(w.put)],
        CallOwned::Cut(_) => fact(at).map(Subject::Cut).into_iter().collect(),
        CallOwned::Keep(k) => vec![Subject::Cut(k.of)],
        CallOwned::DeleteRun(RunOnly { run }) | CallOwned::RestoreRun(RunOnly { run }) => vec![Subject::Run(*run)],
        CallOwned::Compact(c) => c.runs.iter().map(|r| Subject::Run(*r)).collect(),
        CallOwned::Prune(p) => p.runs.iter().flatten().map(|r| Subject::Run(*r)).collect(),
        CallOwned::Attach(a) => vec![Subject::File(a.file)],
        CallOwned::Relink(l) => vec![Subject::File(l.file)],
        CallOwned::Detach(d) => vec![Subject::File(d.file)],
        CallOwned::SetMirror(m) => vec![Subject::Mirror(m.path.clone())],
        CallOwned::EndMirror(m) => vec![Subject::Mirror(m.path.clone())],
        CallOwned::MirrorFailed(m) => vec![Subject::Mirror(m.path.clone())],
        CallOwned::PutItem(i) => vec![Subject::Item(i.id)],
        CallOwned::PutItems(p) => p.items.iter().map(|n| Subject::Item(n.item.id)).collect(),
        CallOwned::EditItems(_) => items_edited(call, inverse),
        CallOwned::ShowPuts(s) => {
            let puts = s.show.iter().chain(&s.hide).map(|put| Subject::Put(*put));
            puts.chain(items_edited(call, inverse)).chain(paths_edited(call)).collect()
        }
        CallOwned::DeleteItem(d) => {
            let children = inverse.iter().filter_map(|c| match c {
                CallOwned::PutItem(i) if i.id != d.id => Some(Subject::Item(i.id)),
                _ => None,
            });
            core::iter::once(Subject::Item(d.id)).chain(children).collect()
        }
        CallOwned::PutMapSegment(p) => vec![Subject::Segment(p.clocks().0, p.clocks().1, p.segment.a0())],
        CallOwned::DropMapSegment(d) => vec![Subject::Segment(d.clocks().0, d.clocks().1, d.a0)],
        CallOwned::Pin(p) => vec![Subject::Pin(p.track, p.run)],
        CallOwned::Unpin(u) => vec![Subject::Pin(u.track, u.run)],
        CallOwned::Reference(r) => vec![Subject::Reference(r.project)],
        CallOwned::Dereference(d) => vec![Subject::Reference(d.project)],
        CallOwned::EditPaths(_) => paths_edited(call),
        CallOwned::SetKeepRule(s) => vec![Subject::KeepRule(s.run, s.track)],
        CallOwned::KeptStretch(_) => fact(at).map(Subject::KeptStretch).into_iter().collect(),
        CallOwned::HoldKept(h) => vec![Subject::KeptStretch(h.of)],
        _ => Vec::new(),
    }
}

/// The items `call` edits, undone by `inverse`: the children of those it deletes come back by the inverse's puts.
fn items_edited(call: &CallOwned, inverse: &[CallOwned]) -> Vec<Subject> {
    let named = call.item_edits().iter().filter_map(|x| match x {
        ItemEditOwned::Put(i) => Some(i.id),
        ItemEditOwned::Delete(d) => Some(d.id),
        ItemEditOwned::Unknown(_) => None,
    });
    let undone = inverse.iter().filter_map(|c| match c {
        CallOwned::PutItem(i) => Some(i.id),
        CallOwned::DeleteItem(d) => Some(d.id),
        _ => None,
    });
    let ids: BTreeSet<EntryRef> = named.chain(undone).collect();
    ids.into_iter().map(Subject::Item).collect()
}

/// The paths `call` edits.
fn paths_edited(call: &CallOwned) -> Vec<Subject> {
    call.path_edits().iter().filter_map(|e| Some(Subject::Path(PathKey::of(e.path()?)))).collect()
}

/// Whether `call` changes the data of the run it is about, not only how the project shows it.
fn changes_data(call: &CallOwned) -> bool {
    !matches!(
        call,
        CallOwned::Put(_) | CallOwned::Withdraw(_) | CallOwned::Undo(_) | CallOwned::Redo(_) | CallOwned::Revert(_)
    )
}

/// Add `e` to `evicted`, kept in order and apart: the stretches it touches or overlaps by the same bound join it,
/// their first and last drops kept; the ticks of another bound's it overlaps go to `e`.
pub fn add_eviction(evicted: &mut Vec<Eviction>, mut e: Eviction) {
    let from = evicted.partition_point(|g| g.span.end() < e.span.start());
    let to = evicted.partition_point(|g| g.span.start() <= e.span.end());
    let mut kept = Vec::new();
    for g in evicted.get(from..to).unwrap_or_default() {
        if g.bytes_max == e.bytes_max {
            e.span = e.span.hull(g.span);
            e.first = e.first.min(g.first);
            e.last = e.last.max(g.last);
        } else {
            let left = TickSpan::new(g.span.start(), e.span.start().min(g.span.end())).filter(|s| !s.is_instant());
            let right = TickSpan::new(e.span.end().max(g.span.start()), g.span.end()).filter(|s| !s.is_instant());
            kept.extend(left.into_iter().chain(right).map(|span| Eviction { span, ..*g }));
        }
    }
    kept.push(e);
    kept.sort_by_key(|g| g.span.start());
    evicted.splice(from..to, kept);
}

/// [add_eviction] of each of `new`, all by one bound, in one pass over `evicted`: an entry may name a track any number of
/// times.
fn add_evictions(evicted: &mut Vec<Eviction>, mut new: Vec<Eviction>) {
    if let [e] = new[..] {
        return add_eviction(evicted, e);
    }
    new.sort_by_key(|e| e.span.start());
    let mut old = core::mem::take(evicted).into_iter().peekable();
    // what the next of `new` may touch
    let mut near: Vec<Eviction> = Vec::new();
    for e in new {
        while let Some(g) = old.next_if(|g| g.span.start() <= e.span.end()) {
            near.push(g);
        }
        let before = near.partition_point(|g| g.span.end() < e.span.start());
        evicted.extend(near.drain(..before));
        add_eviction(&mut near, e);
    }
    evicted.extend(near.into_iter().chain(old));
}

/// Add `span` to `gaps`, kept in order and apart: the spans it touches or overlaps join it.
fn add_gap(gaps: &mut Vec<TickSpan>, span: TickSpan) {
    let from = gaps.partition_point(|g| g.end() < span.start());
    let to = gaps.partition_point(|g| g.start() <= span.end());
    let joined = gaps.get(from..to).unwrap_or_default().iter().fold(span, |a, g| a.hull(*g));
    gaps.splice(from..to, [joined]);
}
