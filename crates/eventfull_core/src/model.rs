//! What the calls of a project mean, as a model held in memory: [ProjectModel::apply] checks a call against the state,
//! applies it and gives the calls that undo it, as a writer stores them in [Entry::inverse](crate::Entry::inverse).
//!
//! It is the reference a store's own state is checked against, not a store: it keeps no items, chunks or clocks, so it
//! checks no clock of a put's range ([Refusal::OtherClock]) and knows no other process ([Refusal::WrittenElsewhere]).

use std::collections::{BTreeMap, BTreeSet};
use std::string::String;
use std::vec::Vec;

use eventfull_time::{ClockKey, ClockSpan, MapSegment, Tick, TickSpan};

use crate::entry::{
    AttachOwned, CallOwned, CutOwned, DeleteItem, DropMapSegment, EndMirrorOwned, EntryRef, EntryTrack, FactRef, FileId, KeepOwned, Pin,
    ProjectId, ProjectRef, PutMapSegment, PutOwned, Reach, Redo, RelinkOwned, Revert, RunOnly, SetMirrorOwned, Stretch, Undo, Unpin,
    WithdrawOwned,
};
use crate::ids::{RunId, TrackId};
use crate::layers::Made;
use crate::project::{Missing, Refusal};
use crate::user::UserItemOwned;

/// What a project's calls have made of it: the part of a [ProjectModel] two models compare by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectState {
    /// Runs by id.
    pub runs: BTreeMap<RunId, RunState>,
    /// Puts showing at least one track, with the tracks they still show.
    pub puts: BTreeMap<FactRef, PutState>,
    /// Cuts with the keeps carved out of them, in order.
    pub cuts: BTreeMap<FactRef, CutState>,
    /// User items by id.
    pub items: BTreeMap<EntryRef, UserItemOwned>,
    /// Manual map segments by (from, to, start).
    pub segments: BTreeMap<(ClockKey, ClockKey, Tick), MapSegment>,
    /// Pins by (track, run), with their spans.
    pub pins: BTreeMap<(TrackId, RunId), Option<TickSpan>>,
    /// Attached files by id, at their current path.
    pub files: BTreeMap<FileId, AttachOwned>,
    /// Mirrors by path, with their tracks (none for the whole file).
    pub mirrors: BTreeMap<String, Option<Vec<TrackId>>>,
}

/// One run of a [ProjectState].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunState {
    pub tracks: BTreeSet<TrackId>,
    /// Why it was last aborted; None for a run never aborted.
    pub abort: Option<String>,
    /// Sessions closed on it.
    pub closes: u64,
    pub recovered: bool,
    pub hidden: bool,
    /// A compact or a prune removed its bytes.
    pub removed: bool,
    /// The place of its [Began](crate::Call::Began) entry among all the project's entries, from 0.
    pub began: u64,
    /// The place of its last [Began](crate::Call::Began) or [Reopened](crate::Call::Reopened) entry among all the
    /// project's entries: the start of its last session.
    pub opened: u64,
    /// The place of its last [Closed](crate::Call::Closed) entry among all the project's entries; none before one.
    pub last_closed: Option<u64>,
}

impl RunState {
    /// Whether its last session is closed: a [Closed](crate::Call::Closed) entry after its last
    /// [Began](crate::Call::Began) or [Reopened](crate::Call::Reopened).
    pub fn is_closed(&self) -> bool {
        self.last_closed.is_some_and(|c| c > self.opened)
    }
}

/// One put of a [ProjectState].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutState {
    /// The tracks it still shows, never empty.
    pub tracks: BTreeSet<TrackId>,
    pub range: Option<ClockSpan>,
    pub over: Vec<FactRef>,
}

/// One cut of a [ProjectState].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutState {
    pub stretches: Vec<Stretch>,
    /// The keeps of the cut, in order.
    pub keeps: Vec<Vec<Stretch>>,
}

impl ProjectState {
    /// The cut that removes the item numbered `ordinal` starting at `tick` of `track` of `run`, the first in order;
    /// none when it is kept.
    pub fn removed(&self, run: RunId, track: TrackId, tick: Tick, ordinal: u64) -> Option<FactRef> {
        let reaches = |r: &Reach| r.start <= tick && r.end.is_none_or(|e| tick <= e);
        self.cuts.iter().filter(|(c, _)| c.run == run).find_map(|(c, cut)| {
            let s = cut.stretches.iter().find(|s| s.track == track && reaches(&s.reach))?;
            let kept = cut.keeps.iter().flatten().filter(|k| k.track == track);
            let mut frontier = s.frontier;
            for k in kept.clone() {
                frontier = frontier.or(k.frontier);
            }
            let below = frontier.is_none_or(|f| ordinal < f.next);
            (below && !kept.clone().any(|k| reaches(&k.reach))).then_some(*c)
        })
    }
}

/// A project's state with the bookkeeping its calls need: entry numbers, the inverse of each entry, what is undone.
#[derive(Debug, Clone)]
pub struct ProjectModel {
    pub project: ProjectId,
    pub state: ProjectState,
    /// The next ordinal of each track.
    next: BTreeMap<EntryTrack, u64>,
    /// Each entry applied: its call and its inverse.
    entries: BTreeMap<EntryRef, (CallOwned, Vec<CallOwned>)>,
    /// Entries in force no more: undone by an undo or a revert and not redone, or undos a redo undid.
    undone: BTreeSet<EntryRef>,
    /// Every put made, withdrawn ones included: the order of a track's layers runs through them.
    pub(crate) made: BTreeMap<FactRef, Made>,
    /// The wall time of the entry being applied.
    wall: Tick,
    /// Entries applied so far: the place of the next among all the project's entries.
    applied: u64,
    /// An undo or a redo applies an entry's inverse: a put of a withdrawn put's tracks puts them back on that put.
    replaying: bool,
}

/// The result of one call: the inverse, or a refusal.
type Applied = Result<Vec<CallOwned>, Refusal>;

impl ProjectModel {
    /// An empty project.
    pub fn new(project: ProjectId) -> Self {
        Self {
            project,
            state: ProjectState::default(),
            next: BTreeMap::new(),
            entries: BTreeMap::new(),
            undone: BTreeSet::new(),
            made: BTreeMap::new(),
            wall: Tick(0),
            applied: 0,
            replaying: false,
        }
    }

    /// Apply `call`, written at `wall`, as the next entry of its track: the entry and the calls that undo it. Nothing
    /// changes when it is refused.
    pub fn apply(&mut self, wall: Tick, call: &CallOwned) -> Result<(EntryRef, Vec<CallOwned>), Refusal> {
        let track = call.track();
        let ordinal = self.next.get(&track).copied().unwrap_or(0);
        let at = match track {
            EntryTrack::Facts(run) => EntryRef::Fact(FactRef { run, ordinal }),
            EntryTrack::Project => EntryRef::Project(ProjectRef { project: self.project, ordinal }),
        };
        // every call checks before it changes anything: a refused call leaves the model as it was
        let wall_before = core::mem::replace(&mut self.wall, wall);
        let inverse = self.take(at, call).inspect_err(|_| self.wall = wall_before)?;
        self.applied += 1;
        self.next.insert(track, ordinal + 1);
        self.entries.insert(at, (call.clone(), inverse.clone()));
        Ok((at, inverse))
    }

    /// Apply `call` at `at`, in whichever group it belongs to.
    fn take(&mut self, at: EntryRef, call: &CallOwned) -> Applied {
        if let Some(r) = self.run_call(at, call) {
            return r;
        }
        if let Some(r) = self.file_call(call) {
            return r;
        }
        if let Some(r) = self.user_call(call) {
            return r;
        }
        if let Some(r) = self.undo_call(call) {
            return r;
        }
        // create, opened, saved as, store transactions, restore points, combine: recorded, nothing undoes them
        Ok(Vec::new())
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
                    r.opened = at;
                    Ok(Vec::new())
                })
            }
            CallOwned::DeleteRun(RunOnly { run }) => self.delete_run(*run),
            CallOwned::RestoreRun(RunOnly { run }) => self.restore_run(*run),
            _ => return None,
        })
    }

    fn put(&mut self, at: EntryRef, p: &PutOwned) -> Applied {
        let EntryRef::Fact(at) = at else {
            unreachable!("a put goes on its run's facts track")
        };
        let r = self.state.runs.get(&p.run).ok_or(Refusal::Missing(Missing::Run(p.run)))?;
        if r.hidden {
            return Err(Refusal::Hidden { run: p.run });
        }
        self.has_tracks(p.run, &p.tracks)?;
        if let Some(missing) = p.over.iter().find(|o| !self.entries.contains_key(&EntryRef::Fact(**o))) {
            return Err(Refusal::Missing(Missing::Entry(EntryRef::Fact(*missing))));
        }
        let tracks: BTreeSet<TrackId> = p.tracks.iter().copied().collect();
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        let back = self.replaying.then(|| self.withdrawn(p)).flatten();
        if back.is_none() {
            self.made.insert(at, Made { over: p.over.clone(), range: p.range, wall: self.wall });
        }
        let at = back.unwrap_or(at);
        let empty = || PutState { tracks: BTreeSet::new(), range: p.range, over: p.over.clone() };
        self.state.puts.entry(at).or_insert_with(empty).tracks.extend(tracks.iter().copied());
        Ok(vec![CallOwned::Withdraw(WithdrawOwned { put: at, tracks: tracks.into_iter().collect() })])
    }

    /// The newest put made of `p`'s run, range and over-references that shows none of its tracks: the put an undone
    /// withdrawal puts them back on, so it keeps its place among the layers.
    fn withdrawn(&self, p: &PutOwned) -> Option<FactRef> {
        let fits = |m: &Made| m.over == p.over && m.range == p.range;
        let shows_none = |at: &FactRef| self.state.puts.get(at).is_none_or(|s| p.tracks.iter().all(|t| !s.tracks.contains(t)));
        self.made
            .iter()
            .rev()
            .find(|(at, m)| at.run == p.run && fits(m) && shows_none(at))
            .map(|(at, _)| *at)
    }

    /// A withdrawal; a new put of the tracks withdrawn, with the put's range and the puts it went over, undoes it.
    fn withdraw(&mut self, w: &WithdrawOwned) -> Applied {
        let put = self.state.puts.get_mut(&w.put).ok_or(Refusal::Missing(Missing::Entry(EntryRef::Fact(w.put))))?;
        if let Some(&track) = w.tracks.iter().find(|t| !put.tracks.contains(t)) {
            return Err(Refusal::Missing(Missing::Track { run: w.put.run, track }));
        }
        let again = PutOwned {
            run: w.put.run,
            tracks: w.tracks.clone(),
            range: put.range,
            over: put.over.clone(),
        };
        for t in &w.tracks {
            put.tracks.remove(t);
        }
        if put.tracks.is_empty() {
            self.state.puts.remove(&w.put);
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
    /// where the keep fixed an open frontier, of all the cut still removed.
    fn keep(&mut self, k: &KeepOwned) -> Applied {
        let cut = self.state.cuts.get_mut(&k.of).ok_or(Refusal::Missing(Missing::Entry(EntryRef::Fact(k.of))))?;
        let mut again = Vec::new();
        for kept in &k.stretches {
            for s in cut.stretches.iter().filter(|s| s.track == kept.track) {
                let earlier: Vec<&Stretch> = cut.keeps.iter().flatten().filter(|o| o.track == s.track).collect();
                let frontier = s.frontier.or_else(|| earlier.iter().find_map(|o| o.frontier));
                let fixes = frontier.is_none() && kept.frontier.is_some();
                let mut pieces: Vec<Reach> = if fixes {
                    vec![s.reach]
                } else {
                    overlap(s.reach, kept.reach).into_iter().collect()
                };
                for o in &earlier {
                    pieces = pieces.into_iter().flat_map(|p| minus(p, o.reach)).collect();
                }
                again.extend(pieces.into_iter().map(|reach| Stretch { track: s.track, reach, frontier }));
            }
        }
        cut.keeps.push(k.stretches.clone());
        if again.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![CallOwned::Cut(CutOwned { run: k.of.run, stretches: again, why: None })])
    }

    fn delete_run(&mut self, run: RunId) -> Applied {
        if self.state.puts.keys().any(|p| p.run == run) {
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
            CallOwned::Compact(c) => self.compact(&c.runs),
            CallOwned::Prune(_) => Ok(Vec::new()),
            _ => return None,
        })
    }

    /// Hidden runs whose bytes a compact removed: no restore brings them back.
    fn compact(&mut self, runs: &[RunId]) -> Applied {
        if let Some(&run) = runs.iter().find(|r| self.state.runs.get(r).is_some_and(|r| !r.hidden)) {
            return Err(Refusal::NotHidden { run });
        }
        for run in runs {
            self.run(*run)?.removed = true;
        }
        Ok(Vec::new())
    }

    /// The calls on user items, map segments and pins; none for another call.
    fn user_call(&mut self, call: &CallOwned) -> Option<Applied> {
        let s = &mut self.state;
        Some(match call {
            CallOwned::PutItem(item) => Ok(vec![match s.items.insert(item.id, item.clone()) {
                Some(old) => CallOwned::PutItem(old),
                None => CallOwned::DeleteItem(DeleteItem { id: item.id }),
            }]),
            CallOwned::DeleteItem(DeleteItem { id }) => match s.items.remove(id) {
                Some(old) => Ok(vec![CallOwned::PutItem(old)]),
                None => Err(Refusal::Missing(Missing::Entry(*id))),
            },
            CallOwned::PutMapSegment(p) => {
                let key = (p.from, p.to, p.segment.a0());
                Ok(vec![match s.segments.insert(key, p.segment) {
                    Some(old) => CallOwned::PutMapSegment(PutMapSegment { segment: old, ..*p }),
                    None => CallOwned::DropMapSegment(DropMapSegment { from: p.from, to: p.to, a0: p.segment.a0() }),
                }])
            }
            CallOwned::DropMapSegment(d) => match s.segments.remove(&(d.from, d.to, d.a0)) {
                Some(segment) => Ok(vec![CallOwned::PutMapSegment(PutMapSegment { from: d.from, to: d.to, segment })]),
                None => Ok(Vec::new()),
            },
            CallOwned::Pin(p) => Ok(vec![match s.pins.insert((p.track, p.run), p.span) {
                Some(span) => CallOwned::Pin(Pin { span, ..*p }),
                None => CallOwned::Unpin(Unpin { track: p.track, run: p.run }),
            }]),
            CallOwned::Unpin(u) => Ok(match s.pins.remove(&(u.track, u.run)) {
                Some(span) => vec![CallOwned::Pin(Pin { track: u.track, run: u.run, span })],
                None => Vec::new(),
            }),
            _ => return None,
        })
    }

    /// Undo, redo and revert; none for another call. An undo applies the entry's inverse, and its own inverse is what
    /// undoes that, which a redo of the undo applies.
    fn undo_call(&mut self, call: &CallOwned) -> Option<Applied> {
        Some(match call {
            CallOwned::Undo(Undo { of }) | CallOwned::Revert(Revert { of }) => self.undo(*of),
            CallOwned::Redo(Redo { of }) => self.redo(*of),
            _ => return None,
        })
    }

    fn undo(&mut self, of: EntryRef) -> Applied {
        let (_, inverse) = self.entries.get(&of).ok_or(Refusal::Missing(Missing::Entry(of)))?;
        if inverse.is_empty() || self.undone.contains(&of) {
            return Err(Refusal::NotUndoable { of });
        }
        let undoes = self.apply_all(of, &inverse.clone())?;
        self.undone.insert(of);
        Ok(undoes)
    }

    /// A redo of the undo or revert `of`: what undoes that undo applied, the entry it undid in force again.
    fn redo(&mut self, of: EntryRef) -> Applied {
        let (call, inverse) = self.entries.get(&of).ok_or(Refusal::Missing(Missing::Entry(of)))?;
        let target = match call {
            CallOwned::Undo(Undo { of: t }) | CallOwned::Revert(Revert { of: t }) => *t,
            _ => return Err(Refusal::NotUndoable { of }),
        };
        if self.undone.contains(&of) || !self.undone.contains(&target) {
            return Err(Refusal::NotUndoable { of });
        }
        let undoes = self.apply_all(of, &inverse.clone())?;
        self.undone.remove(&target);
        self.undone.insert(of);
        Ok(undoes)
    }

    /// Apply `calls` in order as parts of the entry at `at`; the calls that undo them all, in the order to apply.
    fn apply_all(&mut self, at: EntryRef, calls: &[CallOwned]) -> Applied {
        let replaying = core::mem::replace(&mut self.replaying, true);
        let mut undoes = Vec::new();
        for c in calls {
            let mut u = match self.take(at, c) {
                Ok(u) => u,
                Err(r) => {
                    self.replaying = replaying;
                    return Err(r);
                }
            };
            u.append(&mut undoes);
            undoes = u;
        }
        self.replaying = replaying;
        Ok(undoes)
    }
}

/// The ticks of `a` that are not in `b`: none, one or two reaches.
fn minus(a: Reach, b: Reach) -> Vec<Reach> {
    let Some(shared) = overlap(a, b) else { return vec![a] };
    let mut out = Vec::new();
    if a.start < shared.start {
        out.push(Reach { start: a.start, end: Some(Tick(shared.start.0 - 1)) });
    }
    if let Some(end) = shared.end
        && a.end.is_none_or(|e| end < e)
    {
        out.push(Reach { start: Tick(end.0 + 1), end: a.end });
    }
    out
}

/// The ticks two reaches share; none when they share none.
fn overlap(a: Reach, b: Reach) -> Option<Reach> {
    let start = a.start.max(b.start);
    let end = match (a.end, b.end) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) => x,
        (None, y) => y,
    };
    end.is_none_or(|e| start <= e).then_some(Reach { start, end })
}
