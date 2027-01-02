//! A model as [Slot]s and back (CORE-165): what a writer puts on the project's state track after each entry, and the
//! model a reader starts from instead of applying every entry before it.
//!
//! A model made from slots ([ProjectModel::from_slots]) holds the state and none of the entries before them: the
//! entries the slots name are carried as [EntryMark]s, who made them and when, and the versions of each comment. An
//! undo, a redo or a revert of an entry before the slots is refused ([Missing::BeforeSnapshot]).

use std::collections::{BTreeMap, BTreeSet};
use std::string::String;
use std::vec::Vec;

use crate::clocks::KeptClocks;
use crate::entry::{CallOwned, EntryRef, EntryTrack, FactRef, ItemEditOwned, SetMirrorOwned};
use crate::ids::ClockRef;
use crate::layers::Made;
use crate::model::{CutState, ManualSegment, ProjectModel, PutState, RunState, Subject, subjects};
use crate::needs::{NEEDS_MAX, is_need_name};
use crate::paths::versions_by;
use crate::project::{Missing, Refusal};
use crate::refs::{AbsorbedState, ReferenceState};
use crate::slots::{
    AbsorbedSlotOwned, ClocksSlotOwned, CutSlotOwned, EntryMark, HeadSlot, HoleKey, ItemSlotOwned, ItemVersionOwned, KeptOwned,
    MirrorsSlotOwned, NeedsSlotOwned, NextSlot, OverviewKey, PathVersionKey, PinKey, PinSlot, PutHold, PutShowsOwned, PutSlotOwned,
    ReferenceSlotOwned, RunSegmentKey, RunSlotOwned, RunTrackKey, SegmentKey, SegmentSlot, SlotKey, SlotOwned, TrackPage, TrackSlotOwned,
    TracksSlotOwned, WithheldSlotOwned,
};
use crate::user::UserItemOwned;
use eventfull_time::Tick;

/// What the slots carry of a user item beyond its value: for the history a view shows of it.
#[derive(Debug, Clone, Default)]
pub(crate) struct CarriedItem {
    /// The name the entry that made it credits it to.
    pub credit: Option<String>,
    /// The item each carried entry put, by entry.
    pub puts: BTreeMap<EntryRef, UserItemOwned>,
    /// The entry in force that took it away.
    pub gone_by: Option<EntryRef>,
}

/// The last place an entry of a project may state, and the last ordinal: 2^62. Counting on from it never overflows.
pub const PLACE_MAX: u64 = 1 << 62;

/// The most places from one entry to the next that states its own: those between were entries that are lost.
pub const PLACE_STEP_MAX: u64 = 1 << 32;

/// Whether `slot` of project `project` names an entry of it that the entries before `head` do not hold: one not written
/// yet, or a place not taken yet.
fn is_ahead(project: crate::ProjectId, head: &HeadSlot, slot: &SlotOwned) -> bool {
    slot.marks().iter().any(|m| match m.at {
        EntryRef::Project(p) => p.project == project && (p.ordinal >= head.next || m.place >= head.applied),
        // a fact of a run beneath has its place among the entries of its own project
        EntryRef::Fact(_) => false,
    })
}

impl ProjectModel {
    /// The slots entry `at`, applied last, may have changed: their values now are [Self::slot]'s. A run's slot
    /// none of names the run gone: a writer deletes every slot of the run ([SlotKey::run]).
    ///
    /// # Panics
    ///
    /// Never: an entry's chain of undos ends at an entry the model applied.
    pub fn changed_slots(&self, at: EntryRef) -> BTreeSet<SlotKey> {
        let mut keys = BTreeSet::from([SlotKey::Head]);
        if let EntryRef::Fact(f) = at {
            keys.insert(SlotKey::Next(f.run));
            let track = |track| SlotKey::Track(RunTrackKey { run: f.run, track });
            let page = |track| SlotKey::Tracks(TrackPage::of(f.run, track));
            match self.call_of(at) {
                Some(CallOwned::Began(t)) => keys.extend(t.tracks.iter().copied().map(page).chain([SlotKey::Run(f.run)])),
                Some(CallOwned::TracksAdded(t)) => keys.extend(t.tracks.iter().copied().map(page)),
                Some(CallOwned::PruneTrack(p)) => _ = keys.insert(track(p.track)),
                Some(CallOwned::Gap(g)) => _ = keys.insert(track(g.track)),
                Some(CallOwned::GapFrom(g)) => _ = keys.insert(track(g.track)),
                Some(CallOwned::Evicted(e)) => keys.extend(e.tracks.iter().map(|t| track(t.track))),
                // the facts that change no field of the run's own slot
                Some(CallOwned::Put(_) | CallOwned::Withdraw(_) | CallOwned::Cut(_) | CallOwned::Keep(_)) => {}
                Some(c) if c.is_of_keep_rules() => {}
                _ => _ = keys.insert(SlotKey::Run(f.run)),
            }
        }
        keys.extend(&self.keep_slots);
        keys.extend(self.runs_kept_by(at).iter().map(|run| SlotKey::Clocks(*run)));
        let Some(root) = self.edit_root(at) else {
            return keys;
        };
        let (call, inverse) = self.call_and_inverse(root).expect("an entry's chain of undos ends at an entry applied");
        let named = subjects(root, call, inverse);
        keys.extend(named.iter().filter_map(slot_of));
        // a put held back, or shown again, leaves one key for the other; a plain put has no second one to delete
        if inverse.iter().chain([call]).any(CallOwned::is_of_withheld) {
            keys.extend(named.iter().filter_map(|s| match s {
                Subject::Put(f) => Some(SlotKey::Withheld(*f)),
                _ => None,
            }));
        }
        keys.extend(self.slots_made_along(at));
        // a keep taken back joins its cut, which an undo of an older build may have made: what undoes this entry names it
        let undoes = self.call_and_inverse(at).map_or(&[][..], |(_, undoes)| undoes);
        keys.extend(undoes.iter().filter_map(|c| match c {
            CallOwned::Keep(k) => Some(SlotKey::Cut(k.of)),
            _ => None,
        }));
        // an undo or a redo applies an inverse as its own entry: a cut made again is keyed by it
        if let Some((_, applied)) = self.turns.applied_by(at).and_then(|from| self.call_and_inverse(from)) {
            keys.extend(applied.iter().flat_map(|c| subjects(at, c, &[])).filter_map(|s| slot_of(&s)));
        }
        match call {
            CallOwned::DefineActor(a) => _ = keys.insert(SlotKey::Actor(a.id)),
            CallOwned::Absorb(a) => _ = keys.insert(SlotKey::Absorbed(a.project)),
            CallOwned::Need(_) => _ = keys.insert(SlotKey::Needs),
            CallOwned::PutBlob(p) => _ = keys.insert(SlotKey::Blob(p.blob.hash)),
            CallOwned::Prune(p) => keys.extend(p.runs.iter().flatten().chain(&p.forgets).map(|run| SlotKey::Clocks(*run))),
            CallOwned::Compact(c) => keys.extend(c.forgets.iter().map(|run| SlotKey::Clocks(*run))),
            CallOwned::DropBlobs(d) => keys.extend(d.hashes.iter().map(|h| SlotKey::Blob(*h))),
            CallOwned::EditPaths(_) | CallOwned::ShowPuts(_) => keys.extend(versions_by(root, call).map(SlotKey::PathVersion)),
            _ => {}
        }
        keys
    }

    /// The slots of the cuts and puts that entry `at` and those along its chain of undos made themselves: each tells whether
    /// its entry is in force, which `at` changed along the whole chain.
    fn slots_made_along(&self, at: EntryRef) -> Vec<SlotKey> {
        let chain = std::iter::successors(Some(at), |x| self.call_of(*x).and_then(CallOwned::of));
        let facts = chain.filter_map(|x| match x {
            EntryRef::Fact(f) => Some(f),
            EntryRef::Project(_) => None,
        });
        let mut keys = Vec::new();
        for f in facts {
            keys.extend(self.state.cuts.contains_key(&f).then_some(SlotKey::Cut(f)));
            keys.extend(self.state.puts.contains_key(&f).then_some(SlotKey::Put(f)));
            keys.extend(self.hold_of(f).map(|_| SlotKey::Withheld(f)));
        }
        keys
    }

    /// The value of slot `key` now; none for a slot the model doesn't hold, which a writer deletes.
    pub fn slot(&self, key: SlotKey) -> Option<SlotOwned> {
        Some(match key {
            SlotKey::Head => SlotOwned::Head(HeadSlot {
                applied: self.applied,
                next: self.next_of(EntryTrack::Project),
                base: self.base(),
            }),
            SlotKey::Next(run) => SlotOwned::Next(NextSlot { next: self.next.get(&EntryTrack::Facts(run)).copied()? }),
            SlotKey::Run(run) => SlotOwned::Run(self.run_slot(run)?),
            SlotKey::Put(f) if self.hold_of(f).is_none() => SlotOwned::Put(self.put_slot(f)?),
            SlotKey::Withheld(f) => SlotOwned::Withheld(WithheldSlotOwned { hold: self.hold_of(f)?, put: self.put_slot(f)? }),
            SlotKey::Cut(f) => {
                let cut = self.state.cuts.get(&f)?;
                SlotOwned::Cut(CutSlotOwned {
                    by: self.mark(EntryRef::Fact(f))?,
                    stretches: cut.stretches.clone(),
                    keeps: cut.keeps.iter().map(|k| KeptOwned { stretches: k.clone() }).collect(),
                })
            }
            SlotKey::Item(id) => SlotOwned::Item(self.item_slot(id)?),
            SlotKey::Segment(k) => SlotOwned::Segment(self.segment_slot(k.from.into(), k.to.into(), k.a0)?),
            SlotKey::RunSegment(k) => SlotOwned::Segment(self.segment_slot(k.from, k.to, k.a0)?),
            SlotKey::Pin(k) => {
                let range = *self.state.pins.get(&(k.track, k.run))?;
                let by = self.mark(self.writer(&Subject::Pin(k.track, k.run))?)?;
                SlotOwned::Pin(PinSlot { range, by })
            }
            SlotKey::File(file) => SlotOwned::File(self.state.files.get(&file)?.clone()),
            SlotKey::Mirrors => SlotOwned::Mirrors(MirrorsSlotOwned {
                mirrors: self
                    .state
                    .mirrors
                    .iter()
                    .map(|(path, tracks)| SetMirrorOwned { path: path.clone(), tracks: tracks.clone() })
                    .collect(),
            }),
            SlotKey::Actor(id) => {
                // an actor defined in a referenced project is that project's to carry
                let own = self.own_actors.contains(&id).then_some(id)?;
                SlotOwned::Actor(self.state.actors.get(&own)?.clone())
            }
            SlotKey::Reference(project) => {
                let first = self.first_ref.get(&project).copied();
                let r = self.state.references.get(&project);
                if first.is_none() && r.is_none() {
                    return None;
                }
                let reference = r.map(|r| r.call(project));
                SlotOwned::Reference(ReferenceSlotOwned { reference, first })
            }
            SlotKey::Absorbed(project) => SlotOwned::Absorbed(AbsorbedSlotOwned {
                runs: self.state.absorbed.get(&project)?.runs.iter().copied().collect(),
            }),
            SlotKey::Needs if self.state.needs.is_empty() => return None,
            SlotKey::Needs => SlotOwned::Needs(NeedsSlotOwned { names: self.state.needs.iter().cloned().collect() }),
            SlotKey::Tracks(p) => SlotOwned::Tracks(self.tracks_slot(p)?),
            SlotKey::Track(k) => SlotOwned::Track(self.track_slot(k)?),
            SlotKey::Blob(hash) => SlotOwned::Blob(*self.state.blobs.get(&hash)?),
            SlotKey::Clocks(run) => {
                let kept = self.state.kept.get(&run)?;
                SlotOwned::Clocks(ClocksSlotOwned { clocks: kept.clocks.clone(), trimmed: kept.trimmed })
            }
            SlotKey::PathVersion(k) => SlotOwned::PathVersion(self.path_version_slot(k)?),
            SlotKey::KeepRules(_)
            | SlotKey::KeptStretch(_)
            | SlotKey::Hole(_)
            | SlotKey::NotKept(_)
            | SlotKey::Judges(_)
            | SlotKey::Overview(_)
            | SlotKey::InMemory(_) => self.keep_slot(key)?,
            SlotKey::Put(_) | SlotKey::Unknown(_) => return None,
        })
    }

    /// Every slot the model holds, by key.
    pub fn slots(&self) -> Vec<(SlotKey, SlotOwned)> {
        self.slot_keys().into_iter().filter_map(|k| Some((k, self.slot(k)?))).collect()
    }

    /// The keys of [Self::slots], and some more that [Self::slot] has no value for.
    pub fn slot_keys(&self) -> BTreeSet<SlotKey> {
        let mut keys = BTreeSet::from([SlotKey::Head, SlotKey::Mirrors, SlotKey::Needs]);
        for track in self.next.keys() {
            if let &EntryTrack::Facts(run) = track {
                keys.insert(SlotKey::Next(run));
            }
        }
        for (run, r) in &self.state.runs {
            keys.insert(SlotKey::Run(*run));
            keys.extend(r.tracks.iter().map(|track| SlotKey::Tracks(TrackPage::of(*run, *track))));
            let detailed = r.pruned.keys().chain(r.gaps.keys()).chain(r.evicted.keys()).chain(r.open_gaps.keys());
            keys.extend(detailed.map(|track| SlotKey::Track(RunTrackKey { run: *run, track: *track })));
        }
        keys.extend(self.keep_slot_keys());
        let puts = self.made.keys().chain(self.state.puts.keys()).chain(self.state.withheld.keys());
        keys.extend(puts.map(|f| self.hold_of(*f).map_or(SlotKey::Put(*f), |_| SlotKey::Withheld(*f))));
        keys.extend(self.state.cuts.keys().map(|f| SlotKey::Cut(*f)));
        keys.extend(self.touched.keys().filter_map(|s| match s {
            Subject::Item(_) | Subject::Segment(..) => slot_of(s),
            _ => None,
        }));
        keys.extend(self.state.pins.keys().map(|(track, run)| SlotKey::Pin(PinKey { track: *track, run: *run })));
        keys.extend(self.state.files.keys().map(|f| SlotKey::File(*f)));
        keys.extend(self.own_actors.iter().map(|a| SlotKey::Actor(*a)));
        keys.extend(self.first_ref.keys().chain(self.state.references.keys()).map(|p| SlotKey::Reference(*p)));
        keys.extend(self.state.absorbed.keys().map(|p| SlotKey::Absorbed(*p)));
        keys.extend(self.state.blobs.keys().map(|h| SlotKey::Blob(*h)));
        keys.extend(self.state.kept.keys().map(|run| SlotKey::Clocks(*run)));
        for (subject, entries) in &self.touched {
            if let Subject::Path(path) = subject {
                keys.extend(entries.iter().map(|by| SlotKey::PathVersion(PathVersionKey { path: *path, by: *by })));
            }
        }
        keys
    }

    /// Project `project`'s model from its slots: the state they hold, with no entry applied; undo stops at them. The
    /// projects beneath and referenced are offered to it as to a new one ([Self::offer]). Refused with the first key
    /// whose value is of another kind or a blob above the limits, or with a track's slot of a run that has none.
    pub fn from_slots(project: crate::ProjectId, slots: impl IntoIterator<Item = (SlotKey, SlotOwned)>) -> Result<Self, SlotKey> {
        let mut first = None;
        let m = Self::taking(project, slots, &mut |key| _ = first.get_or_insert(key));
        first.map_or(Ok(m), Err)
    }

    /// [Self::from_slots] of a file whose entries are gone, so that the slots are all there is of the state: a slot
    /// that would be refused is left out and counted ([Self::slots_left_out]), and the others are taken. A run left out
    /// takes its tracks along; of a path whose newest version is left out the one before it is there.
    pub fn from_held_slots(project: crate::ProjectId, slots: impl IntoIterator<Item = (SlotKey, SlotOwned)>) -> Self {
        let mut left_out = BTreeSet::new();
        let mut m = Self::taking(project, slots, &mut |key| _ = left_out.insert(key));
        left_out.retain(|key| !m.ahead.contains(key));
        m.left_out = left_out;
        m
    }

    /// How many slots [Self::from_held_slots] left out.
    pub fn slots_left_out(&self) -> u64 {
        (self.left_out.len() as u64)
            .saturating_add(self.slots_unread)
            .saturating_add(self.ahead.len() as u64)
    }

    /// Whether [Self::from_held_slots] left out the slot `key`: the only trace of what it holds, so a writer keeps it. Not
    /// for one that names an entry the project does not have yet: it is told, and a writer deletes it, or it would
    /// come to stand for that entry once it is made.
    pub fn is_slot_left_out(&self, key: SlotKey) -> bool {
        self.left_out.contains(&key)
    }

    /// `count` more slots were left out: those whose bytes did not decode, which [Self::from_held_slots] was not given.
    pub fn leave_out_slots(&mut self, count: u64) {
        self.slots_unread = self.slots_unread.saturating_add(count);
    }

    /// The model of those of `slots` that hold what their keys say, `left_out` told the key of each other.
    fn taking(project: crate::ProjectId, slots: impl IntoIterator<Item = (SlotKey, SlotOwned)>, left_out: &mut dyn FnMut(SlotKey)) -> Self {
        let mut m = Self::new(project);
        let slots: Vec<_> = slots.into_iter().collect();
        let head = slots.iter().find_map(|(k, v)| match (k, v) {
            (SlotKey::Head, SlotOwned::Head(h)) => Some(*h),
            _ => None,
        });
        let (mut runs, mut tracks) = (BTreeSet::new(), BTreeMap::<_, Vec<SlotKey>>::new());
        let (mut puts, mut withheld) = (BTreeSet::new(), BTreeSet::new());
        for (key, value) in slots {
            if head.is_some_and(|h| is_ahead(project, &h, &value)) {
                left_out(key);
                m.ahead.insert(key);
                continue;
            }
            match key {
                SlotKey::Run(run) => _ = runs.insert(run),
                SlotKey::Tracks(TrackPage { run, .. })
                | SlotKey::Track(RunTrackKey { run, .. })
                | SlotKey::KeepRules(RunTrackKey { run, .. })
                | SlotKey::NotKept(RunTrackKey { run, .. })
                | SlotKey::Judges(RunTrackKey { run, .. })
                | SlotKey::InMemory(RunTrackKey { run, .. })
                | SlotKey::Hole(HoleKey { run, .. })
                | SlotKey::Overview(OverviewKey { run, .. })
                | SlotKey::KeptStretch(FactRef { run, .. }) => {
                    tracks.entry(run).or_default().push(key);
                }
                SlotKey::Put(f) => _ = puts.insert(f),
                SlotKey::Withheld(f) => _ = withheld.insert(f),
                _ => {}
            }
            if m.take_slot(key, value).is_none() {
                left_out(key);
            }
        }
        for (run, keys) in tracks.into_iter().filter(|(run, _)| !runs.contains(run)) {
            m.state.runs.remove(&run);
            keys.into_iter().for_each(&mut *left_out);
        }
        // no writer leaves a put under both keys: it was shown once, so its run is none that an import left
        for f in puts.intersection(&withheld) {
            m.state.withheld.remove(f);
            m.prepared.remove(f);
            left_out(SlotKey::Withheld(*f));
        }
        m.settle_paths();
        m.horizon = m.next.clone();
        m.remerge();
        m
    }

    /// This model as its slots alone: what a reader from them makes of it, the projects it was offered kept.
    ///
    /// # Panics
    ///
    /// Never: a model's own slots are each of its key's kind.
    pub fn compacted(&self) -> Self {
        let mut m = Self::from_slots(self.project, self.slots()).expect("a model's own slots are each of its key's kind");
        m.offered = self.offered.clone();
        m.remerge();
        m
    }

    /// The place among the project's entries, from 0, of the next entry applied.
    pub fn next_place(&self) -> u64 {
        self.applied
    }

    /// Whether an entry that states `place` may be the next: not past [PLACE_MAX], nor more than [PLACE_STEP_MAX] after the
    /// one before it. Asked of an entry from a file before [Self::pass_to].
    pub fn check_place(&self, place: u64) -> Result<(), Refusal> {
        if place <= PLACE_MAX.min(self.applied.saturating_add(PLACE_STEP_MAX)) {
            Ok(())
        } else {
            Err(Refusal::Missing(Missing::EntriesBefore { place }))
        }
    }

    /// Pass over the places before `place`: the next entry applied takes `place` at least. A reader of entries that
    /// state their place ([Entry::place](crate::Entry)) passes to each before it applies it, so an entry it can't
    /// read or apply leaves its place taken and every later entry keeps the place its writer gave it.
    pub fn pass_to(&mut self, place: u64) {
        self.applied = self.applied.max(place);
    }

    /// Pass over the next ordinal of `track`: an entry in the file that this model can't take keeps its own, and every
    /// later entry of the track the one it has in the file.
    pub fn pass_over(&mut self, track: EntryTrack) {
        *self.next.entry(track).or_insert(0) += 1;
    }

    /// Whether the model started from slots and lacks the entries before them ([Self::from_slots]).
    pub fn starts_from_slots(&self) -> bool {
        !self.horizon.is_empty()
    }

    /// Whether entry `at` lies before the slots the model started from, so that its call is not held.
    pub fn is_before_slots(&self, at: EntryRef) -> bool {
        self.before_horizon(at)
    }

    /// The place of entry `at` among the project's entries, from 0; none for an entry neither applied nor carried.
    pub fn place_of(&self, at: EntryRef) -> Option<u64> {
        self.mark(at).map(|m| m.place)
    }

    /// Take `whole`, made of every entry of the project, in place of this model, which lacks those before its slots; the
    /// projects offered to this one are offered to it. False, and nothing changed, where it is not of the same state at
    /// the same place.
    pub fn take_history(&mut self, mut whole: Self) -> bool {
        whole.offered = self.offered.clone();
        whole.remerge();
        if whole.project != self.project || whole.applied != self.applied || whole.next != self.next || whole.slots() != self.slots() {
            return false;
        }
        *self = whole;
        true
    }

    /// Whether entry `at` lies before the slots the model started from: its call is not held.
    pub(crate) fn before_horizon(&self, at: EntryRef) -> bool {
        if self.entries.contains_key(&at) || self.entry_holder(at).is_some() {
            return false;
        }
        let ordinal = match at {
            EntryRef::Fact(f) => f.ordinal,
            EntryRef::Project(p) => p.ordinal,
        };
        self.horizon.get(&at.track()).is_some_and(|n| ordinal < *n)
    }

    /// The refusal of a call naming entry `at` the model doesn't hold.
    pub(crate) fn missing_entry(&self, at: EntryRef) -> Missing {
        if self.before_horizon(at) {
            Missing::BeforeSnapshot(at)
        } else {
            Missing::Entry(at)
        }
    }

    /// Item `id` as entry `at` put it; none when the entry doesn't put it, or put it before the slots the model
    /// started from and the slots keep only its newest version.
    pub fn put_of(&self, at: EntryRef, id: EntryRef) -> Option<&UserItemOwned> {
        match self.call_of(at) {
            Some(call) => put_by(call, id),
            None => self.carried_items.get(&id)?.puts.get(&at),
        }
    }

    /// The place among this project's entries of the first put of run `run`: where the project first showed a run of
    /// another one. None for a run never put.
    pub fn first_put(&self, run: crate::RunId) -> Option<u64> {
        let of_run = FactRef { run, ordinal: 0 }..=FactRef { run, ordinal: u64::MAX };
        self.made.range(of_run).find_map(|(f, _)| self.mark(EntryRef::Fact(*f))).map(|m| m.place)
    }

    /// The mark of entry `at`, applied or carried.
    pub(crate) fn mark(&self, at: EntryRef) -> Option<EntryMark> {
        match self.applied_entry(at) {
            Some((actor, wall, place)) => Some(EntryMark { at, actor, wall, place, in_force: self.in_force(at) }),
            None => self.carried.get(&at).copied(),
        }
    }

    /// The edit entry `at` takes back or brings back, along its chain of undos, redos and reverts; `at` for an edit.
    pub(crate) fn edit_root(&self, at: EntryRef) -> Option<EntryRef> {
        let mut x = at;
        while let Some(of) = self.call_and_inverse(x)?.0.of() {
            x = of;
        }
        Some(x)
    }

    fn next_of(&self, track: EntryTrack) -> u64 {
        self.next.get(&track).copied().unwrap_or(0)
    }

    fn segment_slot(&self, from: ClockRef, to: ClockRef, a0: Tick) -> Option<SegmentSlot> {
        self.touched.get(&Subject::Segment(from, to, a0))?;
        let s = self.state.segments.get(&(from, to, a0));
        Some(SegmentSlot {
            segment: s.map(|s| s.segment),
            one_way: s.is_some_and(|s| s.one_way),
        })
    }

    fn take_segment(&mut self, (from, to, a0): (ClockRef, ClockRef, Tick), s: SegmentSlot) {
        self.touched.entry(Subject::Segment(from, to, a0)).or_default();
        if let Some(segment) = s.segment {
            self.state.segments.insert((from, to, a0), ManualSegment { segment, one_way: s.one_way });
        }
    }

    fn run_slot(&self, run: crate::RunId) -> Option<RunSlotOwned> {
        if self.contributed.runs.contains(&run) {
            return None;
        }
        let r = self.state.runs.get(&run)?;
        Some(RunSlotOwned {
            abort: r.abort.clone(),
            aborted: r.aborted,
            closes: r.closes,
            recovered: r.recovered,
            hidden: r.hidden,
            removed: r.removed,
            began: r.began,
            opened: r.opened,
            last_closed: r.last_closed,
            clocks: r.clocks.clone(),
        })
    }

    fn tracks_slot(&self, p: TrackPage) -> Option<TracksSlotOwned> {
        if self.contributed.runs.contains(&p.run) {
            return None;
        }
        let r = self.state.runs.get(&p.run)?;
        let tracks: Vec<crate::TrackId> = r.tracks.iter().copied().filter(|t| TrackPage::of(p.run, *t) == p).collect();
        (!tracks.is_empty()).then_some(TracksSlotOwned { tracks })
    }

    fn track_slot(&self, k: RunTrackKey) -> Option<TrackSlotOwned> {
        if self.contributed.runs.contains(&k.run) {
            return None;
        }
        let r = self.state.runs.get(&k.run).filter(|r| r.tracks.contains(&k.track))?;
        let (pruned, gaps, evicted) = (r.pruned.get(&k.track).copied(), r.gaps.get(&k.track), r.evicted.get(&k.track));
        let open_gap = r.open_gaps.get(&k.track).copied();
        if pruned.is_none() && gaps.is_none() && evicted.is_none() && open_gap.is_none() {
            return None;
        }
        Some(TrackSlotOwned {
            pruned,
            gaps: gaps.cloned().unwrap_or_default(),
            evicted: evicted.cloned().unwrap_or_default(),
            open_gap,
        })
    }

    fn put_slot(&self, f: FactRef) -> Option<PutSlotOwned> {
        let made = self.made.get(&f);
        let shows = self.state.puts.get(&f).or_else(|| self.state.withheld.get(&f)).map(|p| PutShowsOwned {
            tracks: p.tracks.iter().copied().collect(),
            range: p.range,
            over: p.over.clone(),
            from: p.from,
        });
        if made.is_none() && shows.is_none() {
            return None;
        }
        Some(PutSlotOwned {
            by: self.mark(EntryRef::Fact(f))?,
            over: made.map(|m| m.over.clone()).unwrap_or_default(),
            range: made.and_then(|m| m.range),
            shows,
        })
    }

    fn item_slot(&self, id: EntryRef) -> Option<ItemSlotOwned> {
        let entries = self.touched.get(&Subject::Item(id))?;
        let item = self.state.items.get(&id).cloned();
        let comment = item.as_ref().is_some_and(|i| i.comment().is_some());
        let versions = if comment {
            let puts = entries.iter().filter(|at| self.in_force(**at));
            puts.filter_map(|at| Some(ItemVersionOwned { by: self.mark(*at)?, item: Some(self.put_of(*at, id)?.clone()) }))
                .collect()
        } else {
            let newest = self.writer(&Subject::Item(id)).and_then(|at| self.mark(at));
            newest.map(|by| ItemVersionOwned { by, item: None }).into_iter().collect()
        };
        Some(ItemSlotOwned {
            item,
            made: entries.first().and_then(|at| self.mark(*at)),
            credit: self.credit_of(id).map(str::to_owned),
            versions,
            gone_by: self.item_gone_by(id).and_then(|at| self.mark(at)),
        })
    }

    /// Take slot `key`'s value into a model being made; none when the value is of another kind than the key.
    fn take_slot(&mut self, key: SlotKey, value: SlotOwned) -> Option<()> {
        match (key, value) {
            (SlotKey::Head, SlotOwned::Head(h)) if h.applied <= PLACE_MAX && h.next <= PLACE_MAX => {
                self.applied = h.applied;
                self.next.insert(EntryTrack::Project, h.next);
                self.set_base(h.base);
            }
            (SlotKey::Next(run), SlotOwned::Next(n)) if n.next <= PLACE_MAX => _ = self.next.insert(EntryTrack::Facts(run), n.next),
            (SlotKey::Run(run), SlotOwned::Run(r)) => self.clocks_over += take_run_slot(self.state.runs.entry(run).or_default(), r),
            (SlotKey::Tracks(p), SlotOwned::Tracks(t)) => {
                let r = self.state.runs.entry(p.run).or_default();
                r.tracks.extend(t.tracks.into_iter().filter(|t| TrackPage::of(p.run, *t) == p));
            }
            (SlotKey::Track(k), SlotOwned::Track(t)) => self.take_track(k, t),
            (SlotKey::Put(f), SlotOwned::Put(p)) => {
                let shows = self.take_put(f, p);
                if let Some(shows) = shows {
                    self.state.puts.show(f, shows);
                }
            }
            (SlotKey::Withheld(f), SlotOwned::Withheld(w)) => self.take_withheld(f, w)?,
            (SlotKey::Cut(f), SlotOwned::Cut(c)) => {
                self.carried.insert(c.by.at, c.by);
                let keeps = c.keeps.into_iter().map(|k| k.stretches).collect();
                self.state.cuts.insert(f, CutState { stretches: c.stretches, keeps });
            }
            (SlotKey::Item(id), SlotOwned::Item(i)) => self.take_item(id, i),
            (SlotKey::Blob(hash), SlotOwned::Blob(b)) if b.blob.hash == hash && self.check_blob(&b.blob).is_ok() => {
                _ = self.state.blobs.insert(hash, b);
            }
            (SlotKey::Clocks(run), SlotOwned::Clocks(c)) => {
                let mut kept = KeptClocks { clocks: Vec::new(), trimmed: c.trimmed };
                for clock in c.clocks.into_iter().filter(|c| c.run == run) {
                    self.clocks_over += u64::from(!kept.keep(clock));
                }
                self.state.kept.insert(run, kept);
            }
            (SlotKey::Segment(k), SlotOwned::Segment(s)) => self.take_segment((k.from.into(), k.to.into(), k.a0), s),
            (SlotKey::RunSegment(k), SlotOwned::Segment(s)) => self.take_segment((k.from, k.to, k.a0), s),
            (SlotKey::Pin(k), SlotOwned::Pin(p)) => {
                self.carried.insert(p.by.at, p.by);
                self.touched.entry(Subject::Pin(k.track, k.run)).or_default().push(p.by.at);
                self.state.pins.insert((k.track, k.run), p.range);
                self.state.puts.change(k.track);
            }
            (SlotKey::File(file), SlotOwned::File(a)) if a.file == file => _ = self.state.files.insert(file, a),
            (SlotKey::Mirrors, SlotOwned::Mirrors(m)) => self.state.mirrors = m.mirrors.into_iter().map(|m| (m.path, m.tracks)).collect(),
            (SlotKey::Actor(id), SlotOwned::Actor(a)) if a.id == id => {
                self.own_actors.insert(id);
                self.state.actors.insert(id, a);
            }
            (SlotKey::Reference(project), SlotOwned::Reference(r)) => {
                if let Some(first) = r.first {
                    self.first_ref.insert(project, first);
                }
                if let Some(r) = r.reference.filter(|r| r.project == project) {
                    self.state
                        .references
                        .insert(project, ReferenceState { path: r.path, whole: r.whole, extents: r.extents });
                }
            }
            (SlotKey::Absorbed(project), SlotOwned::Absorbed(a)) => {
                self.state.absorbed.insert(project, AbsorbedState { runs: a.runs.into_iter().collect() });
            }
            (SlotKey::PathVersion(k), SlotOwned::PathVersion(v)) => self.take_path_version(k, v)?,
            (SlotKey::Needs, SlotOwned::Needs(n)) => {
                let fits = n.names.len() <= NEEDS_MAX && n.names.iter().all(|name| is_need_name(name));
                self.state.needs = fits.then(|| n.names.into_iter().collect())?;
            }
            (key, slot) => self.take_keep_slot(key, slot)?,
        }
        Some(())
    }

    /// Take what a track has beside its data.
    fn take_track(&mut self, k: RunTrackKey, t: TrackSlotOwned) {
        let r = self.state.runs.entry(k.run).or_default();
        r.tracks.insert(k.track);
        if let Some(head) = t.pruned {
            r.pruned.insert(k.track, head);
        }
        if !t.gaps.is_empty() {
            r.gaps.insert(k.track, t.gaps);
        }
        if !t.evicted.is_empty() {
            r.evicted.insert(k.track, t.evicted);
        }
        if let Some(from) = t.open_gap {
            r.open_gaps.insert(k.track, from);
        }
    }

    /// Take withheld put `f`; none, and nothing taken, where why it is held back is not known.
    fn take_withheld(&mut self, f: FactRef, w: WithheldSlotOwned) -> Option<()> {
        match w.hold {
            PutHold::Prepared => _ = self.prepared.insert(f),
            PutHold::Hidden => {}
            PutHold::Unknown(_) => return None,
        }
        let would_show = self.take_put(f, w.put);
        self.state.withheld.extend(would_show.map(|s| (f, s)));
        Some(())
    }

    /// Take put `f` as made; what it shows, or would.
    fn take_put(&mut self, f: FactRef, p: PutSlotOwned) -> Option<PutState> {
        self.carried.insert(p.by.at, p.by);
        self.made.insert(f, Made { over: p.over, range: p.range, wall: p.by.wall });
        p.shows.map(|s| PutState {
            tracks: s.tracks.into_iter().collect(),
            range: s.range,
            over: s.over,
            from: s.from,
        })
    }

    fn take_item(&mut self, id: EntryRef, i: ItemSlotOwned) {
        let mut marks: Vec<EntryMark> = i.made.into_iter().chain(i.versions.iter().map(|v| v.by)).collect();
        marks.sort_by_key(|m| m.place);
        marks.dedup_by_key(|m| m.at);
        for m in marks.iter().chain(&i.gone_by) {
            self.carried.insert(m.at, *m);
        }
        self.touched.insert(Subject::Item(id), marks.iter().map(|m| m.at).collect());
        let puts = i.versions.into_iter().filter_map(|v| Some((v.by.at, v.item?))).collect();
        self.carried_items
            .insert(id, CarriedItem { credit: i.credit, puts, gone_by: i.gone_by.map(|g| g.at) });
        if let Some(item) = i.item {
            self.state.items.insert(id, item);
        }
    }
}

/// The slot that holds what `subject` names; none for a path, whose versions have a slot each.
fn slot_of(subject: &Subject) -> Option<SlotKey> {
    Some(match subject {
        Subject::Item(id) => SlotKey::Item(*id),
        // a segment naming no run keeps the key it had before one could
        Subject::Segment(ClockRef { key: from, run: None }, ClockRef { key: to, run: None }, a0) => {
            SlotKey::Segment(SegmentKey { from: *from, to: *to, a0: *a0 })
        }
        Subject::Segment(from, to, a0) => SlotKey::RunSegment(RunSegmentKey { from: *from, to: *to, a0: *a0 }),
        Subject::Pin(track, run) => SlotKey::Pin(PinKey { track: *track, run: *run }),
        Subject::Put(f) => SlotKey::Put(*f),
        Subject::Cut(f) => SlotKey::Cut(*f),
        Subject::Run(run) => SlotKey::Run(*run),
        Subject::File(file) => SlotKey::File(*file),
        Subject::Mirror(_) => SlotKey::Mirrors,
        Subject::Reference(project) => SlotKey::Reference(*project),
        Subject::Path(_) => return None,
        Subject::KeepRule(run, track) => SlotKey::KeepRules(RunTrackKey { run: *run, track: *track }),
        Subject::KeptStretch(at) => SlotKey::KeptStretch(*at),
    })
}

/// Take a run's slot into its state, its tracks as their own slots give them; how many clocks it had no room for.
fn take_run_slot(state: &mut RunState, r: RunSlotOwned) -> u64 {
    state.abort = r.abort;
    state.aborted = r.aborted;
    state.closes = r.closes;
    state.recovered = r.recovered;
    state.hidden = r.hidden;
    state.removed = r.removed;
    state.began = r.began;
    state.opened = r.opened;
    state.last_closed = r.last_closed;
    state.take_clocks(r.clocks)
}

/// Item `id` as `call` puts it; none for a call that puts it not.
pub(crate) fn put_by(call: &CallOwned, id: EntryRef) -> Option<&UserItemOwned> {
    match call {
        CallOwned::PutItem(item) => (item.id == id).then_some(item),
        CallOwned::PutItems(batch) => batch.items.iter().map(|n| &n.item).find(|item| item.id == id),
        _ => call.item_edits().iter().rev().find_map(|e| match e {
            ItemEditOwned::Put(item) if item.id == id => Some(item),
            _ => None,
        }),
    }
}
