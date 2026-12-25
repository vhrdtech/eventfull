//! Comments on the clocks of runs that go and come back (CORE-235) as data: runs written, comments put, deleted and taken
//! back, trims, saves, discards, and a library shown, let go and trimmed itself ([MarkOp]), checked by [check_marks].
//!
//! What it holds whatever the operations: a comment that the project has is on the clock it was put on, of that rate and
//! origin. It is on no other clock of the same key, and never on none, whatever became of the clock's run.

#![expect(clippy::indexing_slicing, reason = "a run's and a comment's place in lists this check made itself")]

use std::convert::Infallible;
use std::path::{Path, PathBuf};

use eventfull_core::{
    Actor, ActorId, AnchorOwned, CallOwned, ClockRef, DeleteItem, EntryRef, OnOwned, Place, RunId, TrackId, TypedItemOwned, UserItemOwned,
    type_ref_owned,
};
use eventfull_store::{
    Aborted, CallMadeError, CloseAs, ProjectLayout, ProjectOptions, RunOptions, Storage, Store, StoreError, StoreOptions,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;

use crate::drive::{options, record, track_def};
use crate::ops::Bytes;

/// Runs of a sequence, of one id each in both projects.
pub const MARK_RUNS: usize = 3;

/// Most operations [decode_marks] makes from one input.
pub const MARK_OPS_MAX: usize = 48;

/// The keys that the runs define.
const KEYS: [ClockKey; 2] = [ClockKey(7), ClockKey(8)];
/// The clock of a run's track where it defines another for none.
const HOST: ClockKey = ClockKey(9);

/// How a run is written ([MarkOp::Write]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// Into the project, with a track on the clock.
    Saved,
    /// As an unsaved run.
    Unsaved,
    /// With no track on the clock: no file has it once the run is closed.
    Idle,
    /// As a module's run.
    Module,
}

/// One operation on two projects kept in folders, the second a library of the first; `library` says which it is done on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkOp {
    /// Begin a run, or take it again, define a clock, and close it.
    Write {
        library: bool,
        run: u8,
        key: bool,
        exponent: u8,
        how: Written,
    },
    /// Put a comment on a run's clock of a key, where the project knows it.
    Comment { library: bool, run: u8, key: bool },
    /// Delete a comment.
    Delete { library: bool, comment: u8 },
    /// Undo the last delete not undone.
    TakeBack { library: bool },
    /// Start another piece.
    Cut { library: bool },
    /// Remove the pieces before the one being written.
    Trim { library: bool },
    /// Refer to the library, whole or for single puts.
    Refer { whole: bool },
    /// Let the library go.
    LetGo,
    /// Show a run of the library.
    Show { run: u8 },
    /// Read on in the library.
    Refresh,
    /// Save an unsaved run.
    Save { run: u8 },
    /// Discard an unsaved run.
    Discard { run: u8 },
    /// Undo the newest edit.
    Undo { library: bool },
    /// Close the project and open it.
    Open { library: bool },
}

/// How often what the check is about happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarksSeen {
    /// Comments put.
    pub comments: u32,
    /// Operations a store refused.
    pub refused: u32,
    /// Trims that removed pieces.
    pub trims: u32,
    /// Comments found on their clock while the project did not have its run.
    pub runs_gone: u32,
}

/// What [check_marks] found wrong.
#[derive(Debug)]
pub enum MarksMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// A project did not open.
    Open { after: Option<MarkOp>, error: Box<StoreError> },
    /// A comment is on another clock than the one it was put on, or on none.
    Moved(Box<MarkMoved>),
}

/// A comment that is not on the clock it was put on.
#[derive(Debug)]
pub struct MarkMoved {
    /// The operation done last; none once both projects were opened again at the end.
    pub after: Option<MarkOp>,
    /// Whether it is a comment of the library.
    pub library: bool,
    /// The clock, as the comment names it.
    pub clock: ClockRef,
    /// What the clock was, rate and origin.
    pub was: (Option<Rate>, ClockOrigin),
    /// What it is now; none where it is not known.
    pub is: Option<(Option<Rate>, ClockOrigin)>,
}

/// What a clock is beyond its key.
type Means = (Option<Rate>, ClockOrigin);

/// Operations from `bytes`, at most [MARK_OPS_MAX]: four bytes each, missing ones read as 0.
pub fn decode_marks(bytes: &[u8]) -> Vec<MarkOp> {
    let mut r = Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < MARK_OPS_MAX {
        let (tag, at, run, more) = (r.byte(), r.byte(), r.byte(), r.byte());
        let (library, key) = (at & 1 == 1, at & 2 == 2);
        ops.push(match tag % 14 {
            0 => {
                let how = [Written::Saved, Written::Unsaved, Written::Idle, Written::Module];
                MarkOp::Write {
                    library,
                    run,
                    key,
                    exponent: more >> 2,
                    how: how[usize::from(more & 3)],
                }
            }
            1 => MarkOp::Comment { library, run, key },
            2 => MarkOp::Delete { library, comment: run },
            3 => MarkOp::TakeBack { library },
            4 => MarkOp::Cut { library },
            5 => MarkOp::Trim { library },
            6 => MarkOp::Refer { whole: library },
            7 => MarkOp::LetGo,
            8 => MarkOp::Show { run },
            9 => MarkOp::Refresh,
            10 => MarkOp::Save { run },
            11 => MarkOp::Discard { run },
            12 => MarkOp::Undo { library },
            _ => MarkOp::Open { library },
        });
    }
    ops
}

/// The bytes [decode_marks] makes `ops` from: a fuzz seed of a sequence written by hand.
pub fn encode_marks(ops: &[MarkOp]) -> Vec<u8> {
    let at = |library: bool, key: bool| u8::from(library) | u8::from(key) << 1;
    ops.iter()
        .flat_map(|op| match *op {
            MarkOp::Write { library, run, key, exponent, how } => [0, at(library, key), run, exponent << 2 | how as u8],
            MarkOp::Comment { library, run, key } => [1, at(library, key), run, 0],
            MarkOp::Delete { library, comment } => [2, at(library, false), comment, 0],
            MarkOp::TakeBack { library } => [3, at(library, false), 0, 0],
            MarkOp::Cut { library } => [4, at(library, false), 0, 0],
            MarkOp::Trim { library } => [5, at(library, false), 0, 0],
            MarkOp::Refer { whole } => [6, at(whole, false), 0, 0],
            MarkOp::LetGo => [7, 0, 0, 0],
            MarkOp::Show { run } => [8, 0, run, 0],
            MarkOp::Refresh => [9, 0, 0, 0],
            MarkOp::Save { run } => [10, 0, run, 0],
            MarkOp::Discard { run } => [11, 0, run, 0],
            MarkOp::Undo { library } => [12, at(library, false), 0, 0],
            MarkOp::Open { library } => [13, at(library, false), 0, 0],
        })
        .collect()
}

/// Apply `ops` to a project and its library; the first comment that is not on the clock it was put on. A store may refuse
/// an operation: that changes nothing.
pub fn check_marks(ops: &[MarkOp]) -> Result<MarksSeen, MarksMismatch> {
    let dir = tempfile::tempdir().map_err(MarksMismatch::Scratch)?;
    let open = |name: &str| Side::open(&dir.path().join(name)).map_err(|error| MarksMismatch::Open { after: None, error });
    let mut sides = [open("p.wwt")?, open("lib.wwt")?];
    let mut seen = MarksSeen::default();
    for op in ops {
        if let MarkOp::Open { library } = op {
            let side = &mut sides[usize::from(*library)];
            _ = side.store.close();
            side.store = Side::store(&side.path).map_err(|error| MarksMismatch::Open { after: Some(*op), error })?;
        } else if step(&mut sides, *op, &mut seen).is_err() {
            seen.refused += 1;
        }
        for (library, side) in [false, true].into_iter().zip(&sides) {
            side.check(Some(*op), library, &mut seen)?;
        }
    }
    for (library, side) in [false, true].into_iter().zip(&mut sides) {
        _ = side.store.close();
        side.store = Side::store(&side.path).map_err(|error| MarksMismatch::Open { after: None, error })?;
        side.check(None, library, &mut seen)?;
    }
    Ok(seen)
}

/// A project with the comments put into it.
struct Side {
    path: PathBuf,
    store: Store,
    /// Each comment, with the clock it was put on
    comments: Vec<(EntryRef, Means)>,
    /// Deletes not undone
    deletes: Vec<EntryRef>,
}

impl Side {
    fn open(path: &Path) -> Result<Self, Box<StoreError>> {
        let store = Self::store(path)?;
        Ok(Self {
            path: path.to_owned(),
            store,
            comments: Vec::new(),
            deletes: Vec::new(),
        })
    }

    fn store(path: &Path) -> Result<Store, Box<StoreError>> {
        // ids of their own for the two projects
        let project = ProjectOptions {
            deterministic: false,
            layout: ProjectLayout::Pieces,
            ..ProjectOptions::deterministic()
        };
        Store::open(path, StoreOptions::new(project)).map_err(Box::new)
    }

    /// Hold each comment of the project against the clock it was put on.
    fn check(&self, after: Option<MarkOp>, library: bool, seen: &mut MarksSeen) -> Result<(), MarksMismatch> {
        let (names, state) = (self.store.clock_names(), self.store.project().state());
        for (id, was) in &self.comments {
            let Some(clock) = state.items.get(id).and_then(|i| i.anchor()).map(AnchorOwned::clock_ref) else {
                continue;
            };
            let is = names.said(clock);
            if is != Some(*was) {
                return Err(MarksMismatch::Moved(Box::new(MarkMoved { after, library, clock, was: *was, is })));
            }
            seen.runs_gone += u32::from(clock.run.is_some_and(|run| !state.runs.contains_key(&run)));
        }
        Ok(())
    }

    fn comment(&mut self, run: RunId, key: ClockKey) -> Result<bool, StoreError> {
        let names = self.store.clock_names();
        let name = names.name(run, key);
        let clock = names.saved(name);
        let Some(means) = names.said(clock).filter(|_| clock.run.is_some()) else {
            return Ok(false);
        };
        let made = self.store.call_made_as(Actor { id: ActorId(7), session: 1 }, |_, id| {
            Ok::<_, Infallible>(CallOwned::PutItem(UserItemOwned {
                id,
                anchors: vec![AnchorOwned {
                    clock: name,
                    place: Place::At(Tick(1)),
                    on: OnOwned::Time,
                    run: None,
                }],
                parent: None,
                payload: TypedItemOwned { ty: type_ref_owned("Marker"), value: Vec::new() },
                based_on: None,
                attachments: Vec::new(),
            }))
        });
        match made {
            Ok(id) => self.comments.push((id, means)),
            Err(CallMadeError::Store(e)) => return Err(e),
            Err(CallMadeError::Maker(never)) => match never {},
        }
        Ok(true)
    }

    /// Write run `n`, or write on it, with a clock of key `key`.
    fn write(&self, n: usize, key: ClockKey, exponent: u8, how: Written) -> Result<(), StoreError> {
        let storage = if how == Written::Unsaved {
            Storage::unsaved()
        } else {
            Storage::default()
        };
        let options = RunOptions { storage, ..options() };
        let mut w = match self.store.begin_run(&record(n), options.clone()) {
            Ok(w) => w,
            Err(StoreError::Project(_)) => self.store.reopen(id_of(n), options)?,
            Err(e) => return Err(e),
        };
        if how == Written::Module {
            w.mark_by_module()?;
        }
        let number = w.add_clock(&clock(key, exponent))?;
        let on = if how == Written::Idle {
            w.clock_number(&clock(HOST, 0)).map_or_else(|| w.add_clock(&clock(HOST, 0)), Ok)?
        } else {
            number
        };
        // a track of its own for each clock, as a run taken again has those it had
        let def = track_def(n, usize::from(exponent % 3), (w.next_track_number()?, on), false);
        let mut t = w.add_events_track(&def)?;
        t.push(Tick(1), Tick(1), 0, b"x")?;
        drop(t);
        w.close(CloseAs::Closed).map(drop)
    }
}

/// The id of run `n`, one in both projects: a copy of a run in a library may be shown where the run left.
fn id_of(n: usize) -> RunId {
    eventfull_store::run_id(&record(n), 0).expect("the record of a run encodes")
}

/// Do `op`, which is no [MarkOp::Open].
fn step(sides: &mut [Side; 2], op: MarkOp, seen: &mut MarksSeen) -> Result<(), StoreError> {
    let run = |n: u8| usize::from(n) % MARK_RUNS;
    let library = sides[1].store.project().id();
    let main = &sides[0].store;
    match op {
        MarkOp::Write { library, run: n, key, exponent, how } => {
            sides[usize::from(library)].write(run(n), KEYS[usize::from(key)], exponent, how)
        }
        MarkOp::Comment { library, run: n, key } => {
            let put = sides[usize::from(library)].comment(id_of(run(n)), KEYS[usize::from(key)])?;
            seen.comments += u32::from(put);
            Ok(())
        }
        MarkOp::Delete { library, comment } => {
            let side = &mut sides[usize::from(library)];
            let Some((id, _)) = side.comments.get(usize::from(comment) % side.comments.len().max(1)) else {
                return Ok(());
            };
            side.deletes.push(side.store.call(CallOwned::DeleteItem(DeleteItem { id: *id }))?);
            Ok(())
        }
        MarkOp::TakeBack { library } => {
            let side = &mut sides[usize::from(library)];
            side.deletes.pop().map_or(Ok(()), |of| side.store.undo_entry(of).map(drop))
        }
        MarkOp::Cut { library } => sides[usize::from(library)].store.cut(),
        MarkOp::Trim { library } => {
            let project = sides[usize::from(library)].store.project();
            let written = project.piece_written()?.map_or(0, |p| p.seq);
            seen.trims += u32::from(project.trim(written)?.removed > 0);
            Ok(())
        }
        MarkOp::Refer { whole } => main.refer(library, "lib.wwt", whole),
        MarkOp::LetGo => main.dereference(library),
        MarkOp::Show { run: n } => {
            let id = id_of(run(n));
            let tracks: Vec<TrackId> = sides[1].store.described(id)?.tracks.values().map(eventfull_store::describe::track_def_id).collect();
            main.put_from(library, id, &tracks, None, Aborted::Allow).map(drop)
        }
        MarkOp::Refresh => {
            sides[1].store.project().flush()?;
            main.refresh_references().map(drop)
        }
        MarkOp::Save { run: n } => main.save_run(id_of(run(n))).map(drop),
        MarkOp::Discard { run: n } => main.discard_run(id_of(run(n))),
        MarkOp::Undo { library } => sides[usize::from(library)].store.undo().map(drop),
        MarkOp::Open { .. } => Ok(()),
    }
}

fn clock(key: ClockKey, exponent: u8) -> Clock {
    let rate = Rate::new(Magnitude::pow10([9, 6, 3][usize::from(exponent % 3)]));
    Clock::with_tick_resolution(key, ClockOrigin::Boot, rate, "device".into()).expect("a clock of a power of ten is valid")
}
