//! Puts prepared, shown and hidden by one entry with an item and a path (CORE-259), as data: runs written and put, that
//! entry with any runs, undo and redo, somebody else's edits, compactions, trims and opens ([ShowOp]), checked by
//! [check_shows] against a naive model.
//!
//! The model keeps every edit and whether it is in force, and makes the state anew from them each time. After each
//! operation the project shows, holds back, names and finds left over what the model says, and refuses what it refuses.

#![expect(clippy::indexing_slicing, reason = "a run's and an edit's place in lists this check made itself")]

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::path::PathBuf;

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, DeleteItem, EntryRef, FactRef, ItemEditOwned, OnOwned, PathContentOwned, PathEditOwned,
    PathValueOwned, Place, PutPathOwned, RemovePathOwned, RunId, RunOnly, ShowPutsOwned, TrackId, TypedItemOwned, UserItemOwned,
    type_ref_owned,
};
use eventfull_store::check::{Check, Verdict, check};
use eventfull_store::{
    Aborted, CallMadeError, CloseAs, LaneTrack, PreparedPut, ProjectLayout, ProjectOptions, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::drive::{host, options, record, track_def};
use crate::lanes::LaneAsker;
use crate::ops::Bytes;

/// Runs of a sequence, a bit of a byte each.
pub const SHOW_RUNS: usize = 8;

/// Most operations [decode_shows] makes from one input.
pub const SHOW_OPS_MAX: usize = 48;

/// The bit that makes [ShowOp::EndUndo] of the bytes of a cut.
const END_UNDO: u8 = 128;

/// Who shows, undoes and redoes.
const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
/// Whoever does the rest.
const OTHER: Actor = Actor { id: ActorId(2), session: 0 };
const PATH: &str = "data/table";

/// What becomes of a run once it is written ([ShowOp::Write]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutAs {
    /// No put names it.
    Unput,
    /// A put prepared: it shows nothing yet.
    Withheld,
    /// A put that shows it.
    Shown,
}

/// A change of the item or of the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// As it is.
    Keep,
    /// Put with a new value.
    Put,
    /// Removed; refused where it is not there.
    Remove,
}

/// One operation on a project in one file, and on one in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowOp {
    /// Write the next run, and put it.
    Write { put: PutAs },
    /// Show and hide the puts of the runs whose bits are set, change the item and the path, and add a new item.
    Show {
        show: u8,
        hide: u8,
        item: Change,
        path: Change,
        new_item: bool,
    },
    /// The person's undo.
    Undo,
    /// The person's redo.
    Redo,
    /// Somebody else withdraws a run's put.
    Withdraw { run: u8 },
    /// Somebody else changes the item.
    Item { change: Change },
    /// Somebody else changes the path.
    Path { change: Change },
    /// Delete a run.
    Delete { run: u8 },
    /// Start another piece: in a folder, no edit made before is undone until the next open.
    Cut,
    /// End undo: no edit made before is undone until the next open.
    EndUndo,
    /// Remove the runs deleted, of the project in one file.
    Compact,
    /// Remove one run by name, hidden or withheld, of the project in one file.
    CompactRun { run: u8 },
    /// Start another piece, remove those before it from the folder with the runs in them, and open the project from what the new one carries.
    Trim,
    /// Close the project, hold its state against its entries, and open it: the folder from a new piece, whose slots are all
    /// it reads.
    Open,
}

/// How often what the check is about happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShowsSeen {
    /// Calls that showed or hid puts.
    pub shown: u32,
    /// Undos and redos done.
    pub turned: u32,
    /// Operations refused, by the store as by the model.
    pub refused: u32,
    /// Trims that removed pieces.
    pub trims: u32,
}

/// What a project shows and keeps, by the numbers of runs and edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    /// Runs whose put shows
    pub shown: BTreeSet<usize>,
    /// Runs whose put is withheld
    pub withheld: BTreeSet<usize>,
    /// The value of each item, by the edit that made it
    pub items: BTreeMap<usize, u8>,
    /// The value at the path
    pub path: Option<u8>,
    /// Runs no entry ever showed
    pub left_over: BTreeSet<usize>,
}

/// What [check_shows] found wrong.
#[derive(Debug)]
pub enum ShowsMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// The project was not written, opened or closed.
    Store { after: Option<ShowOp>, error: Box<StoreError> },
    /// The project refused what the model does.
    Refused { op: ShowOp, error: Box<StoreError> },
    /// The project did what the model refuses.
    Taken { op: ShowOp },
    /// The project is not as the model.
    Differs { after: ShowOp, is: Box<Look>, want: Box<Look> },
    /// The project's state is not what its entries make.
    State { after: Option<ShowOp>, check: Box<Check> },
    /// The items of lanes are not the timeline's, or a stamp stood for others.
    Lanes { after: ShowOp, why: String },
}

/// Operations from `bytes`, at most [SHOW_OPS_MAX]: four bytes each, missing ones read as 0.
pub fn decode_shows(bytes: &[u8]) -> Vec<ShowOp> {
    let change = |n: u8| [Change::Keep, Change::Put, Change::Remove][usize::from(n % 3)];
    let mut r = Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < SHOW_OPS_MAX {
        let (tag, a, b, more) = (r.byte(), r.byte(), r.byte(), r.byte());
        ops.push(match tag % 13 {
            0 => ShowOp::Write {
                put: [PutAs::Unput, PutAs::Withheld, PutAs::Shown][usize::from(a % 3)],
            },
            1 => ShowOp::Show {
                show: a,
                hide: b,
                item: change(more & 3),
                path: change(more >> 2 & 3),
                new_item: more & 16 != 0,
            },
            2 => ShowOp::Undo,
            3 => ShowOp::Redo,
            4 => ShowOp::Withdraw { run: a },
            5 => ShowOp::Item { change: change(a) },
            6 => ShowOp::Path { change: change(a) },
            7 => ShowOp::Delete { run: a },
            // one tag for both: a tag more would change what each seed says
            8 if a & END_UNDO != 0 => ShowOp::EndUndo,
            8 => ShowOp::Cut,
            9 => ShowOp::Compact,
            10 => ShowOp::Trim,
            11 => ShowOp::Open,
            _ => ShowOp::CompactRun { run: a },
        });
    }
    ops
}

/// The bytes [decode_shows] makes `ops` from: a fuzz seed of a sequence written by hand.
pub fn encode_shows(ops: &[ShowOp]) -> Vec<u8> {
    ops.iter()
        .flat_map(|op| match *op {
            ShowOp::Write { put } => [0, put as u8, 0, 0],
            ShowOp::Show { show, hide, item, path, new_item } => [1, show, hide, item as u8 | (path as u8) << 2 | u8::from(new_item) << 4],
            ShowOp::Undo => [2, 0, 0, 0],
            ShowOp::Redo => [3, 0, 0, 0],
            ShowOp::Withdraw { run } => [4, run, 0, 0],
            ShowOp::Item { change } => [5, change as u8, 0, 0],
            ShowOp::Path { change } => [6, change as u8, 0, 0],
            ShowOp::Delete { run } => [7, run, 0, 0],
            ShowOp::Cut => [8, 0, 0, 0],
            ShowOp::EndUndo => [8, END_UNDO, 0, 0],
            ShowOp::Compact => [9, 0, 0, 0],
            ShowOp::Trim => [10, 0, 0, 0],
            ShowOp::Open => [11, 0, 0, 0],
            ShowOp::CompactRun { run } => [12, run, 0, 0],
        })
        .collect()
}

/// Apply `ops` to a project in one file and to one in a folder, each beside the model; the first place where they differ.
/// What was seen in the file, then in the folder.
pub fn check_shows(ops: &[ShowOp]) -> Result<[ShowsSeen; 2], ShowsMismatch> {
    Ok([check_in(ProjectLayout::File, ops)?, check_in(ProjectLayout::Pieces, ops)?])
}

fn check_in(layout: ProjectLayout, ops: &[ShowOp]) -> Result<ShowsSeen, ShowsMismatch> {
    let dir = tempfile::tempdir().map_err(ShowsMismatch::Scratch)?;
    let mut project = Project::new(dir.path().join("p.wwt"), layout).map_err(|error| ShowsMismatch::Store { after: None, error })?;
    let mut model = Model { layout, ..Model::default() };
    let mut seen = ShowsSeen::default();
    for &op in ops {
        let Some(taken) = step(op, &mut project, &mut model, &mut seen)? else {
            continue;
        };
        match op {
            _ if !taken => seen.refused += 1,
            ShowOp::Show { .. } => seen.shown += 1,
            ShowOp::Undo | ShowOp::Redo => seen.turned += 1,
            _ => {}
        }
        let is = project.look().map_err(|error| ShowsMismatch::Store { after: Some(op), error: Box::new(error) })?;
        let want = model.look();
        if is != want {
            return Err(ShowsMismatch::Differs { after: op, is: Box::new(is), want: Box::new(want) });
        }
        let pinned: Vec<LaneTrack> = project.runs.iter().map(|(run, _)| LaneTrack::of(the_track()).pinned(*run)).collect();
        let asked = project.asker.check(&project.store, &pinned);
        asked.map_err(|why| ShowsMismatch::Lanes { after: op, why })?;
    }
    project.reopen(None)?;
    Ok(seen)
}

/// Do `op` in the project and in the model; whether both took it, and none for a run written, which nothing changes yet.
fn step(op: ShowOp, project: &mut Project, model: &mut Model, seen: &mut ShowsSeen) -> Result<Option<bool>, ShowsMismatch> {
    let failed = |error| ShowsMismatch::Store { after: Some(op), error: Box::new(error) };
    match op {
        ShowOp::Write { put } => {
            if project.runs.len() < SHOW_RUNS {
                project.write(put).map_err(failed)?;
                model.write(put);
            }
            Ok(None)
        }
        // a folder's pieces are never compacted
        ShowOp::Compact | ShowOp::CompactRun { .. } if project.layout == ProjectLayout::Pieces => Ok(None),
        ShowOp::Trim | ShowOp::Open => {
            let trims = op == ShowOp::Trim;
            seen.trims += u32::from(project.cut_off(trims).map_err(failed)?);
            project.reopen(Some(op))?;
            model.reopen(trims);
            Ok(Some(true))
        }
        _ => {
            let edit = model.edits.len();
            let wanted = model.apply(op);
            match (project.apply(op, edit), wanted) {
                (Ok(()), true) => Ok(Some(true)),
                (Err(_), false) => Ok(Some(false)),
                (Ok(()), false) => Err(ShowsMismatch::Taken { op }),
                (Err(error), true) => Err(ShowsMismatch::Refused { op, error: Box::new(error) }),
            }
        }
    }
}

/// The puts whose bits are set in `mask`, of `runs` runs written.
fn picked(mask: u8, runs: usize) -> Vec<usize> {
    (0..runs).filter(|n| mask >> n & 1 == 1).collect()
}

/// An edit of the model.
#[derive(Debug, Clone, Default)]
struct Edit {
    /// Whether it is in force
    on: bool,
    /// Whether the person made it: only theirs are undone
    of_person: bool,
    show: Vec<usize>,
    hide: Vec<usize>,
    withdraw: Option<usize>,
    item: Option<Change>,
    path: Option<Change>,
    new_item: bool,
}

impl Edit {
    /// Whether both change the same put, item or path.
    fn meets(&self, other: &Self) -> bool {
        let puts = |e: &Self| e.show.iter().chain(&e.hide).chain(&e.withdraw).copied().collect::<BTreeSet<_>>();
        !puts(self).is_disjoint(&puts(other))
            || (self.item.is_some() && other.item.is_some())
            || (self.path.is_some() && other.path.is_some())
    }

    /// Whether it changes the put of a run of `runs`.
    fn changes_put_of(&self, runs: &BTreeSet<usize>) -> bool {
        self.show.iter().chain(&self.hide).chain(&self.withdraw).any(|run| runs.contains(run))
    }

    /// What it finds other than it needs in `made`, each as an edit of that alone.
    fn finds_wrong_in(&self, made: &Made) -> Vec<Self> {
        let needs = self.hide.iter().map(|run| (*run, true)).chain(self.show.iter().map(|run| (*run, false)));
        let puts = needs.filter(|(run, shows)| made.puts[*run] != Some(*shows));
        let mut wrong: Vec<Self> = puts.map(|(run, _)| Self { show: vec![run], ..Self::default() }).collect();
        if self.item == Some(Change::Remove) && !made.items.contains_key(&0) {
            wrong.push(Self { item: self.item, ..Self::default() });
        }
        if self.path == Some(Change::Remove) && made.path.is_none() {
            wrong.push(Self { path: self.path, ..Self::default() });
        }
        wrong
    }
}

/// What the edits in force make, from what was there before them.
#[derive(Debug, Clone, Default)]
struct Made {
    /// Whether each run's put shows; none for a run with no put
    puts: Vec<Option<bool>>,
    items: BTreeMap<usize, u8>,
    path: Option<u8>,
}

#[derive(Debug, Default)]
struct Model {
    layout: ProjectLayout,
    /// What there was before the first edit kept
    base: Made,
    edits: Vec<Edit>,
    /// Runs an entry showed, in force or not
    ever_shown: BTreeSet<usize>,
    deleted: BTreeSet<usize>,
    /// Runs whose bytes a compact removed: no edit that changes their puts is turned again
    removed: BTreeSet<usize>,
    /// The person's edits undone since their last one, the last undone last
    undone: Vec<usize>,
    /// The first of the edits and of those undone that can still be turned: the others are from before undo was ended, or
    /// before a cut in a folder
    held: [usize; 2],
}

impl Model {
    fn write(&mut self, put: PutAs) {
        // no edit made before names it, so it may as well have been there before them all
        self.base.puts.push(match put {
            PutAs::Unput => None,
            PutAs::Withheld => Some(false),
            PutAs::Shown => Some(true),
        });
        if put == PutAs::Shown {
            self.ever_shown.insert(self.base.puts.len() - 1);
        }
    }

    /// The state the edits in force make; none where one of them can't be done.
    fn made(&self) -> Option<Made> {
        let mut m = self.base.clone();
        for (n, e) in self.edits.iter().enumerate().filter(|(_, e)| e.on) {
            for (runs, shows) in [(&e.hide, true), (&e.show, false)] {
                for &run in runs {
                    if m.puts[run] != Some(shows) {
                        return None;
                    }
                    m.puts[run] = Some(!shows);
                }
            }
            if let Some(run) = e.withdraw {
                m.puts[run].take()?;
            }
            let value = value_of(n);
            match e.item {
                Some(Change::Put) => _ = m.items.insert(0, value),
                Some(Change::Remove) => _ = m.items.remove(&0)?,
                Some(Change::Keep) | None => {}
            }
            if e.new_item {
                m.items.insert(n + 1, value);
            }
            match e.path {
                Some(Change::Put) => m.path = Some(value),
                Some(Change::Remove) => _ = m.path.take()?,
                Some(Change::Keep) | None => {}
            }
        }
        let shows_deleted = |(run, put): (usize, &Option<bool>)| *put == Some(true) && self.deleted.contains(&run);
        (!m.puts.iter().enumerate().any(shows_deleted)).then_some(m)
    }

    /// Keep `edit` if it can be done.
    fn add(&mut self, edit: Edit) -> bool {
        self.edits.push(Edit { on: true, ..edit });
        let fits = self.made().is_some();
        if !fits {
            self.edits.pop();
        }
        fits
    }

    /// Put edit `n` in force or out of it, where no later one in force changed the same.
    fn turn(&mut self, n: usize, on: bool) -> bool {
        if self.edits[n + 1..].iter().any(|later| later.on && later.meets(&self.edits[n])) {
            return false;
        }
        self.edits[n].on = on;
        let fits = self.made().is_some();
        if !fits {
            self.edits[n].on = !on;
        }
        fits
    }

    /// Whether edit `n` stays as it is for good: it changes the put of a removed run, or it waits on an edit that stays, a later
    /// one of the same or the one that would make what it needs.
    fn stays(&self, n: usize) -> bool {
        let e = &self.edits[n];
        if e.changes_put_of(&self.removed) {
            return true;
        }
        let mut later = (n + 1..self.edits.len()).filter(|l| self.edits[*l].on && self.edits[*l].meets(e));
        if later.any(|l| self.stays(l)) {
            return true;
        }
        let wrong = if e.on {
            Vec::new()
        } else {
            e.finds_wrong_in(&self.made().expect("made after each edit"))
        };
        wrong.iter().any(|w| {
            let same = |m: &usize| self.edits[*m].meets(w);
            let after = (0..self.edits.len()).rev().filter(same).find(|m| self.edits[*m].on).map_or(0, |m| m + 1);
            // what was let go of is not known
            (after.max(self.held[0])..n).find(same).is_some_and(|m| self.stays(m))
        })
    }

    /// Do `op`; whether it is one the project takes.
    fn apply(&mut self, op: ShowOp) -> bool {
        match op {
            ShowOp::Show { show, hide, item, path, new_item } => {
                let runs = self.base.puts.len();
                self.show(Edit {
                    of_person: true,
                    show: picked(show, runs),
                    hide: picked(hide, runs),
                    item: changed(item),
                    path: changed(path),
                    new_item,
                    ..Edit::default()
                })
            }
            ShowOp::Undo => self.undo(),
            ShowOp::Redo => self.redo(),
            ShowOp::Withdraw { run } => {
                let run = usize::from(run);
                run < self.base.puts.len() && self.add(Edit { withdraw: Some(run), ..Edit::default() })
            }
            ShowOp::Item { change } => self.add(Edit { item: changed(change), ..Edit::default() }),
            ShowOp::Path { change } => self.add(Edit { path: changed(change), ..Edit::default() }),
            ShowOp::Delete { run } => self.delete(usize::from(run)),
            ShowOp::Cut if self.layout == ProjectLayout::File => true,
            ShowOp::Cut | ShowOp::EndUndo => {
                self.held = [self.edits.len(), self.undone.len()];
                true
            }
            ShowOp::Compact => {
                self.removed.clone_from(&self.deleted);
                true
            }
            ShowOp::CompactRun { run } => {
                let run = usize::from(run);
                let is_hidden = self.made().is_some_and(|m| m.puts.get(run).is_some_and(|put| *put != Some(true)));
                let done = is_hidden && self.removed.insert(run);
                if done {
                    self.deleted.insert(run);
                }
                done
            }
            ShowOp::Write { .. } | ShowOp::Trim | ShowOp::Open => true,
        }
    }

    fn show(&mut self, edit: Edit) -> bool {
        let shows = edit.show.clone();
        if shows.is_empty() && edit.hide.is_empty() && edit.item.is_none() && edit.path.is_none() && !edit.new_item {
            // it changes nothing, so it is no step to undo
            return true;
        }
        let done = shows.iter().all(|r| !edit.hide.contains(r)) && self.add(edit);
        if done {
            self.ever_shown.extend(shows);
            self.undone.clear();
            self.held[1] = 0;
        }
        done
    }

    fn undo(&mut self) -> bool {
        let held = (self.held[0]..self.edits.len()).rev().filter(|n| self.edits[*n].on && self.edits[*n].of_person);
        let newest = held.into_iter().find(|n| !self.stays(*n));
        let done = newest.filter(|n| self.turn(*n, false));
        self.undone.extend(done);
        done.is_some()
    }

    fn redo(&mut self) -> bool {
        let last = (self.held[1]..self.undone.len()).rev().find(|at| !self.stays(self.undone[*at]));
        let done = last.filter(|at| self.turn(self.undone[*at], true));
        if let Some(at) = done {
            self.undone.remove(at);
        }
        done.is_some()
    }

    /// Delete run `run`, where nothing shows it.
    fn delete(&mut self, run: usize) -> bool {
        if run >= self.base.puts.len() || !self.deleted.insert(run) {
            return false;
        }
        let unseen = self.made().is_some();
        if !unseen {
            self.deleted.remove(&run);
        }
        unseen
    }

    /// The project was opened anew: a file's entries are read again, a folder starts from its slots.
    fn reopen(&mut self, trims: bool) {
        self.held = [0; 2];
        if self.layout == ProjectLayout::Pieces {
            self.forget_edits();
            if trims {
                self.lose_runs();
            }
        }
    }

    /// The state stays, the edits that made it are gone: none is undone from here on.
    fn forget_edits(&mut self) {
        self.base = self.made().expect("the state was made after each edit");
        for e in &mut self.edits {
            *e = Edit::default();
        }
        self.undone.clear();
    }

    /// The pieces removed held every run: with its data each run goes, and its put.
    fn lose_runs(&mut self) {
        self.deleted.extend(0..self.base.puts.len());
        self.base.puts.fill(None);
    }

    fn look(&self) -> Look {
        let made = self.made().expect("the state was made after each edit");
        let with = |shows: bool| made.puts.iter().enumerate().filter(move |(_, p)| **p == Some(shows)).map(|(n, _)| n);
        let left = (0..made.puts.len()).filter(|n| !self.ever_shown.contains(n) && !self.deleted.contains(n));
        Look {
            shown: with(true).collect(),
            withheld: with(false).collect(),
            items: made.items,
            path: made.path,
            left_over: left.collect(),
        }
    }
}

/// The change `c` makes; none for one that keeps things.
fn changed(c: Change) -> Option<Change> {
    Some(c).filter(|c| *c != Change::Keep)
}

/// The value edit `n` gives an item or a path.
fn value_of(n: usize) -> u8 {
    u8::try_from(n).expect("SHOW_OPS_MAX edits fit in a byte")
}

/// The track every run writes.
fn the_track() -> TrackId {
    eventfull_store::describe::track_def_id(&track_def(0, 0, (1, 1), false))
}

/// A project with the runs written into it.
struct Project {
    layout: ProjectLayout,
    path: PathBuf,
    store: Store,
    runs: Vec<(RunId, Option<FactRef>)>,
    /// The id of each item, by the edit that made it; the first is made by an edit of its own
    items: BTreeMap<EntryRef, usize>,
    asker: LaneAsker,
}

impl Project {
    fn options(layout: ProjectLayout) -> StoreOptions {
        let project = ProjectOptions { layout, ..ProjectOptions::deterministic() };
        StoreOptions::new(project)
    }

    /// A project with the item made and deleted, so that every edit of it names an id that was given.
    fn new(path: PathBuf, layout: ProjectLayout) -> Result<Self, Box<StoreError>> {
        let store = Store::open(&path, Self::options(layout))?;
        let made = store.call_made_as(OTHER, |_, id| Ok::<_, Infallible>(CallOwned::PutItem(item(id, 0))));
        let id = match made {
            Ok(id) => id,
            Err(CallMadeError::Store(e)) => return Err(Box::new(e)),
            Err(CallMadeError::Maker(never)) => match never {},
        };
        store.call_as(OTHER, CallOwned::DeleteItem(DeleteItem { id }))?;
        Ok(Self {
            layout,
            path,
            asker: LaneAsker::new(&store, 1),
            store,
            runs: Vec::new(),
            items: BTreeMap::from([(id, 0)]),
        })
    }

    fn the_item(&self) -> EntryRef {
        *self.items.iter().find(|(_, n)| **n == 0).expect("made with the project").0
    }

    fn write(&mut self, put: PutAs) -> Result<(), StoreError> {
        let mut w = self.store.begin_run(&record(self.runs.len()), options())?;
        let run = w.id();
        let clock = w.add_clock(&host())?;
        let def = track_def(0, 0, (w.next_track_number()?, clock), false);
        let mut t = w.add_events_track(&def)?;
        t.push(Tick(1), Tick(1), 0, b"x")?;
        drop(t);
        w.close(CloseAs::Closed)?;
        let tracks: Vec<TrackId> = vec![eventfull_store::describe::track_def_id(&def)];
        let put = match put {
            PutAs::Unput => None,
            PutAs::Shown => Some(self.store.put(run, &tracks, None, Aborted::Refuse)?),
            PutAs::Withheld => {
                let put = PreparedPut { run, tracks, range: None, over: Vec::new() };
                Some(self.store.prepare_put(OTHER, put, Aborted::Refuse)?)
            }
        };
        self.runs.push((run, put));
        Ok(())
    }

    /// Do `op`, which makes edit `edit` of the model if it makes one.
    fn apply(&mut self, op: ShowOp, edit: usize) -> Result<(), StoreError> {
        let value = value_of(edit);
        let put_of = |n: usize| self.runs[n].1.unwrap_or(FactRef { run: self.runs[n].0, ordinal: u64::MAX });
        let the_item = self.the_item();
        let item_edit = |change| match change {
            Change::Keep => None,
            Change::Put => Some(ItemEditOwned::Put(item(the_item, value))),
            Change::Remove => Some(ItemEditOwned::Delete(DeleteItem { id: the_item })),
        };
        match op {
            ShowOp::Show { show, hide, item: change, path, new_item } => {
                let puts = |mask| picked(mask, self.runs.len()).into_iter().map(put_of).collect();
                let call = ShowPutsOwned {
                    show: puts(show),
                    hide: puts(hide),
                    items: item_edit(change).into_iter().collect(),
                    paths: path_edit(path, value).into_iter().collect(),
                };
                self.show(call, new_item, edit)
            }
            ShowOp::Undo => self.store.undo_as(PERSON).map(drop),
            ShowOp::Redo => self.store.redo_as(PERSON).map(drop),
            ShowOp::Withdraw { run } => {
                let Some((_, put)) = self.runs.get(usize::from(run)) else {
                    return Err(StoreError::Refused(eventfull_store::Refused::NothingToUndo));
                };
                let put = put.ok_or(StoreError::Refused(eventfull_store::Refused::NothingToUndo))?;
                self.store.withdraw(put, &[the_track()])
            }
            ShowOp::Item { change } => match change {
                Change::Keep => Ok(()),
                Change::Put => self.store.call_as(OTHER, CallOwned::PutItem(item(the_item, value))).map(drop),
                Change::Remove => self.store.call_as(OTHER, CallOwned::DeleteItem(DeleteItem { id: the_item })).map(drop),
            },
            ShowOp::Path { change } => match path_edit(change, value) {
                None => Ok(()),
                Some(e) => self.store.edit_paths(vec![e]).map(drop),
            },
            ShowOp::Delete { run } => match self.runs.get(usize::from(run)) {
                Some((run, _)) => self.store.call_as(OTHER, CallOwned::DeleteRun(RunOnly { run: *run })).map(drop),
                None => Err(StoreError::Refused(eventfull_store::Refused::NothingToUndo)),
            },
            ShowOp::Cut => self.store.cut(),
            ShowOp::EndUndo => self.store.end_undo(),
            ShowOp::Compact => self.store.compact().map(drop),
            ShowOp::CompactRun { run } => match self.runs.get(usize::from(run)) {
                Some((run, _)) => self.store.compact_runs(&[*run]).map(drop),
                None => Err(StoreError::Refused(eventfull_store::Refused::NothingToUndo)),
            },
            ShowOp::Write { .. } | ShowOp::Trim | ShowOp::Open => Ok(()),
        }
    }

    /// Make `call` as the person, with a new item of edit `edit` where `new_item`.
    fn show(&mut self, mut call: ShowPutsOwned, new_item: bool, edit: usize) -> Result<(), StoreError> {
        let place = call.items.len();
        let made = self.store.call_made_as(PERSON, |_, at| {
            if new_item {
                let id = at.item_id(place).expect("an item more fits in an entry");
                call.items.push(ItemEditOwned::Put(item(id, value_of(edit))));
            }
            Ok::<_, Infallible>(CallOwned::ShowPuts(call))
        });
        let at = match made {
            Ok(at) => at,
            Err(CallMadeError::Store(e)) => return Err(e),
            Err(CallMadeError::Maker(never)) => match never {},
        };
        if new_item {
            self.items.insert(at.item_id(place).expect("it was given one"), edit + 1);
        }
        Ok(())
    }

    /// Start another piece where `trims` or the project is in a folder, and remove those before it from the folder where
    /// `trims`; whether some were.
    fn cut_off(&self, trims: bool) -> Result<bool, StoreError> {
        let in_folder = self.layout == ProjectLayout::Pieces;
        if trims || in_folder {
            self.store.cut()?;
        }
        if !(trims && in_folder) {
            return Ok(false);
        }
        let project = self.store.project();
        let written = project.piece_written()?.map_or(0, |p| p.seq);
        Ok(project.trim(written)?.removed > 0)
    }

    fn reopen(&mut self, after: Option<ShowOp>) -> Result<(), ShowsMismatch> {
        let failed = |error| ShowsMismatch::Store { after, error: Box::new(error) };
        self.store.close().map_err(failed)?;
        let check = check(&self.path, &Self::options(self.layout)).map_err(failed)?;
        if matches!(check.verdict(), Verdict::Damaged { .. }) {
            return Err(ShowsMismatch::State { after, check: Box::new(check) });
        }
        self.store = Store::open(&self.path, Self::options(self.layout)).map_err(failed)?;
        self.asker = LaneAsker::new(&self.store, 1);
        Ok(())
    }

    fn look(&self) -> Result<Look, StoreError> {
        let state = self.store.project().state();
        let number = |run: RunId| self.runs.iter().position(|(r, _)| *r == run).unwrap_or(usize::MAX);
        let of = |puts: Vec<&FactRef>| puts.into_iter().map(|f| number(f.run)).collect();
        let first = |bytes: &[u8]| bytes.first().copied().unwrap_or(u8::MAX);
        let path = self.store.path_value(PATH).map(|v| match v.content {
            PathContentOwned::Typed(t) => first(&t.value),
            _ => u8::MAX,
        });
        let items = state
            .items
            .iter()
            .map(|(id, i)| (self.items.get(id).copied().unwrap_or(usize::MAX), first(&i.payload.value)));
        Ok(Look {
            shown: of(state.puts.keys().collect()),
            withheld: of(state.withheld.keys().collect()),
            items: items.collect(),
            path,
            left_over: self.store.never_shown(|_| true)?.into_iter().map(number).collect(),
        })
    }
}

fn marker(value: u8) -> TypedItemOwned {
    TypedItemOwned { ty: type_ref_owned("Marker"), value: vec![value] }
}

fn item(id: EntryRef, value: u8) -> UserItemOwned {
    let anchor = AnchorOwned {
        clock: host().key(),
        place: Place::At(Tick(1)),
        on: OnOwned::Time,
        run: None,
    };
    UserItemOwned {
        id,
        anchors: vec![anchor],
        parent: None,
        payload: marker(value),
        based_on: None,
        attachments: Vec::new(),
    }
}

fn path_edit(change: Change, value: u8) -> Option<PathEditOwned> {
    let content = PathContentOwned::Typed(marker(value));
    match change {
        Change::Keep => None,
        Change::Put => Some(PathEditOwned::Put(PutPathOwned {
            path: PATH.into(),
            value: PathValueOwned { content, runs: Vec::new(), blobs: Vec::new() },
            moved_from: None,
        })),
        Change::Remove => Some(PathEditOwned::Remove(RemovePathOwned { path: PATH.into() })),
    }
}
