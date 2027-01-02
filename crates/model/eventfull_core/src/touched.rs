//! The tracks an entry touched (CORE-286): those of which the project says something else after it.
//!
//! That is what shows on a track and what is known of it: its layers, the user items anchored on it, its cuts, holes, keep
//! rules and kept stretches, whether its runs are there, closed or hidden, and the settings at a path that its id names.
//! The items and samples a run records are not entries: their track is not touched by them.
//!
//! An item touches the tracks of its anchors, and of the items it points at or belongs to: a reply those of its thread. One
//! moved touches the tracks it left and those it came to. One on a time alone is on no track. A clip touches the edit
//! tracks it lies on, not the sources it plays, and a value at a path not the runs it needs. An actor renamed, a mirror and
//! an attachment's bytes are no track's.
//!
//! An entry may touch any track: one that changes a clock map, which moves every track on it, which projects lie beneath
//! this one, or what is known of the clocks of a run that is gone, by which clocks are named. It says all
//! ([TouchedTracks::All]), as does one that touches more than [TOUCHED_TRACKS_MAX].

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use crate::entry::{CallOwned, EntryRef, FactRef, RunOnly};
use crate::ids::{RunId, TrackId};
use crate::model::{ProjectModel, facts_of};
use crate::paths::PathRoot;
use crate::user::{OnOwned, UserItemOwned};

/// Most tracks named one by one: past them every track counts as touched.
///
/// Far more than a view shows at once, and a set of them takes some 16 kB.
pub const TOUCHED_TRACKS_MAX: usize = 1024;

/// The tracks one or more entries touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TouchedTracks {
    /// These, each once; none of them for entries that touched no track. At most [TOUCHED_TRACKS_MAX].
    Named(BTreeSet<TrackId>),
    /// Any track may be: there are more than [TOUCHED_TRACKS_MAX], or what changed is not a track's own.
    All,
}

impl Default for TouchedTracks {
    fn default() -> Self {
        Self::NONE
    }
}

impl TouchedTracks {
    /// No track.
    pub const NONE: Self = Self::Named(BTreeSet::new());

    /// Whether `track` is, or may be, one of them.
    pub fn has(&self, track: TrackId) -> bool {
        match self {
            Self::Named(tracks) => tracks.contains(&track),
            Self::All => true,
        }
    }

    /// Whether no track was touched.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::Named(tracks) if tracks.is_empty())
    }

    /// Add `tracks`; all of them past [TOUCHED_TRACKS_MAX].
    pub fn add(&mut self, tracks: impl IntoIterator<Item = TrackId>) {
        for track in tracks {
            let Self::Named(named) = self else { return };
            named.insert(track);
            if named.len() > TOUCHED_TRACKS_MAX {
                *self = Self::All;
            }
        }
    }

    /// Add those of `other`.
    pub fn join(&mut self, other: &Self) {
        match other {
            Self::Named(tracks) => self.add(tracks.iter().copied()),
            Self::All => *self = Self::All,
        }
    }
}

impl FromIterator<TrackId> for TouchedTracks {
    fn from_iter<I: IntoIterator<Item = TrackId>>(tracks: I) -> Self {
        let mut named = Self::NONE;
        named.add(tracks);
        named
    }
}

/// What one entry touched ([ProjectModel::touched]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Touched {
    /// The tracks the project's entries name.
    pub tracks: TouchedTracks,
    /// The runs it shows, hides, closes or changes otherwise, whichever of their tracks it names: a track that no entry
    /// names, one a store keeps in memory only, shows wherever its run does ([ProjectModel::run_layers]).
    pub runs: BTreeSet<RunId>,
}

impl Touched {
    /// Any track may be touched.
    pub fn all() -> Self {
        Self { tracks: TouchedTracks::All, runs: BTreeSet::new() }
    }
}

impl ProjectModel {
    /// What the newest entry, the one at `at` making `call`, touched: to be asked right after it was applied, with the calls
    /// that undo it as [Self::apply] gave them. Of an older entry the answer may lack tracks.
    pub fn touched(&self, at: EntryRef, call: &CallOwned, inverse: &[CallOwned]) -> Touched {
        let mut g = Gather {
            model: self,
            touched: Touched::default(),
            before: BTreeMap::new(),
        };
        g.touched.tracks.join(&self.tracks_aside);
        g.call(call);
        if call.of().is_some()
            && let Some((_, applied)) = self.turns.applied_by(at).and_then(|from| self.call_and_inverse(from))
        {
            for c in applied {
                g.call(c);
            }
        }
        for c in inverse {
            g.call(c);
            g.item_before(c);
        }
        g.items();
        g.touched
    }

    /// A put named run `run` `from` another project, which changed whose data the run is or brought its state: every track of
    /// it is touched, and those another put or a pin shows it on.
    pub(crate) fn run_came(&mut self, run: RunId) {
        let held = self.state.runs.get(&run).into_iter().flat_map(|r| &r.tracks);
        let put = self.state.puts.range(facts_of(run)).flat_map(|(_, p)| &p.tracks);
        let pinned = self.state.pins.keys().filter(|(_, r)| *r == run).map(|(track, _)| track);
        let tracks: BTreeSet<TrackId> = held.chain(put).chain(pinned).copied().collect();
        for track in &tracks {
            self.state.puts.change(*track);
        }
        self.tracks_aside.add(tracks);
    }
}

/// The tracks of one entry, gathered from its calls and the state it left.
struct Gather<'m> {
    model: &'m ProjectModel,
    touched: Touched,
    /// The items it changed as they were before it, none for one that is new
    before: BTreeMap<EntryRef, Option<&'m UserItemOwned>>,
}

impl<'m> Gather<'m> {
    fn add(&mut self, tracks: impl IntoIterator<Item = TrackId>) {
        self.touched.tracks.add(tracks);
    }

    /// Every track of `run`, whose own state changed.
    fn run(&mut self, run: RunId) {
        if let Some(r) = self.model.state.runs.get(&run) {
            self.add(r.tracks.iter().copied());
        }
        self.touched.runs.insert(run);
    }

    /// The tracks of put `at`, shown or withheld now.
    fn put(&mut self, at: FactRef) {
        let state = &self.model.state;
        if let Some(put) = state.puts.get(&at).or_else(|| state.withheld.get(&at)) {
            self.add(put.tracks.iter().copied());
        }
        self.touched.runs.insert(at.run);
    }

    /// The tracks of the kept stretch that entry `of` named.
    fn kept(&mut self, of: FactRef) {
        let now = self.model.state.runs.get(&of.run).and_then(|r| r.keep.kept.get(&of));
        if let Some(kept) = now {
            self.add(kept.spans.iter().map(|s| s.track));
        } else if let Some(CallOwned::KeptStretch(k)) = self.model.call_of(EntryRef::Fact(of)) {
            self.add(k.spans.iter().map(|s| s.track));
        }
    }

    /// What `call`, one of those the entry made or one that undoes it, touches but by its items.
    fn call(&mut self, call: &CallOwned) {
        match call {
            CallOwned::Began(t) | CallOwned::TracksAdded(t) => self.add(t.tracks.iter().copied()),
            CallOwned::Put(p) => {
                self.add(p.tracks.iter().copied());
                self.touched.runs.insert(p.run);
            }
            CallOwned::Withdraw(w) => {
                self.add(w.tracks.iter().copied());
                self.touched.runs.insert(w.put.run);
            }
            CallOwned::ShowPuts(s) => s.show.iter().chain(&s.hide).for_each(|put| self.put(*put)),
            CallOwned::Cut(c) => self.add(c.stretches.iter().map(|s| s.track)),
            CallOwned::Keep(k) => self.add(k.stretches.iter().map(|s| s.track)),
            CallOwned::Abort(a) => self.run(a.run),
            CallOwned::Closed(RunOnly { run })
            | CallOwned::Recovered(RunOnly { run })
            | CallOwned::Reopened(RunOnly { run })
            | CallOwned::DeleteRun(RunOnly { run })
            | CallOwned::RestoreRun(RunOnly { run }) => self.run(*run),
            CallOwned::Compact(c) => c.runs.iter().for_each(|run| self.run(*run)),
            // the puts of its runs are gone, through which other puts of any track lay over each other
            CallOwned::Prune(p) if p.runs.as_ref().is_some_and(|runs| !runs.is_empty()) => self.touched.tracks = TouchedTracks::All,
            CallOwned::PruneTrack(p) => self.add([p.track]),
            CallOwned::Gap(g) => self.add([g.track]),
            CallOwned::GapFrom(g) => self.add([g.track]),
            CallOwned::Evicted(e) => self.add(e.tracks.iter().map(|t| t.track)),
            CallOwned::Pin(p) => self.add([p.track]),
            CallOwned::Unpin(u) => self.add([u.track]),
            CallOwned::Attach(a) => self.add(a.tracks.iter().copied()),
            CallOwned::Relink(l) => {
                let file = self.model.state.files.get(&l.file);
                self.add(file.into_iter().flat_map(|a| a.tracks.iter().copied()));
            }
            CallOwned::SetKeepRule(s) => self.add([s.track]),
            CallOwned::KeepRuleFrom(f) => self.add([f.track]),
            CallOwned::KeptStretch(k) => self.add(k.spans.iter().map(|s| s.track)),
            CallOwned::HoldKept(h) => self.kept(h.of),
            CallOwned::NotKept(n) => self.add([n.track]),
            CallOwned::Dropped(d) => self.add([d.track]),
            CallOwned::JudgeMarks(j) => self.add([j.track]),
            CallOwned::HeldInMemory(h) => self.add([h.track]),
            // a clock map moves every track on its clocks, and the entries do not say which those are
            CallOwned::PutMapSegment(_) | CallOwned::DropMapSegment(_)
            // whose files and runs lie beneath, or in, this project
            | CallOwned::Create(_)
            | CallOwned::Reference(_)
            | CallOwned::Dereference(_)
            | CallOwned::Absorb(_)
            | CallOwned::Unknown(_) => self.touched.tracks = TouchedTracks::All,
            // a file detached: the call that undoes it has its tracks
            CallOwned::Detach(_)
            // items: taken from the inverse, which has each that changed
            | CallOwned::PutItem(_)
            | CallOwned::PutItems(_)
            | CallOwned::EditItems(_)
            | CallOwned::DeleteItem(_)
            // those an undo applied are gathered apart
            | CallOwned::Undo(_)
            | CallOwned::Redo(_)
            | CallOwned::Revert(_)
            // below
            | CallOwned::EditPaths(_)
            // no track's
            | CallOwned::Prune(_)
            | CallOwned::Opened(_)
            | CallOwned::SavedAs(_)
            | CallOwned::Combine(_)
            | CallOwned::DefineActor(_)
            | CallOwned::StoreTransaction(_)
            | CallOwned::RestorePoint(_)
            | CallOwned::PieceCut(_)
            | CallOwned::SetMirror(_)
            | CallOwned::MirrorFailed(_)
            | CallOwned::EndMirror(_)
            | CallOwned::PutBlob(_)
            | CallOwned::DropBlobs(_)
            | CallOwned::Need(_) => {}
        }
        self.add(call.path_edits().iter().filter_map(|e| track_of_path(e.path()?)));
    }

    /// The item that `undo`, a call undoing the entry, puts back or deletes, as it was before the entry. The calls come the
    /// newest change first, so the last one of an item says what was there.
    fn item_before(&mut self, undo: &'m CallOwned) {
        match undo {
            CallOwned::PutItem(item) => _ = self.before.insert(item.id, Some(item)),
            CallOwned::DeleteItem(d) => _ = self.before.insert(d.id, None),
            _ => {}
        }
    }

    /// The tracks of the items changed, as they were and as they are, and of the items each leads to.
    fn items(&mut self) {
        let mut due: Vec<EntryRef> = self.before.keys().copied().collect();
        let mut seen: BTreeSet<EntryRef> = BTreeSet::new();
        // items may point at each other for as long as there are items
        let seen_max = self.before.len().saturating_add(TOUCHED_TRACKS_MAX);
        while let Some(id) = due.pop() {
            if !seen.insert(id) {
                continue;
            }
            if seen.len() > seen_max {
                self.touched.tracks = TouchedTracks::All;
                return;
            }
            let now = self.model.state.items.get(&id);
            let was = self.before.get(&id).copied().flatten();
            for item in now.into_iter().chain(was) {
                self.add(item.anchors.iter().filter_map(|a| a.on.track()));
                due.extend(item.parent);
                due.extend(item.anchors.iter().filter_map(|a| match &a.on {
                    OnOwned::User(of) => Some(*of),
                    _ => None,
                }));
            }
        }
    }
}

/// The track that a setting at `path` is about: a part of the path below `settings/` is its id in 16 hex digits.
fn track_of_path(path: &str) -> Option<TrackId> {
    if !matches!(PathRoot::of(path), Ok(PathRoot::Settings)) {
        return None;
    }
    let is_id = |part: &&str| part.len() == 16 && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let id = path.split('/').skip(1).find(is_id)?;
    u64::from_str_radix(id, 16).ok().map(TrackId)
}
