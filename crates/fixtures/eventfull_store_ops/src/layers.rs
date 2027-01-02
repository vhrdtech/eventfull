//! The layers a store keeps from entry to entry (CORE-289) as data: puts, withdrawals, pins, undos, unsaved runs, runs of
//! other projects and memory-only tracks ([LayerOp]), checked by [check_layers] after each operation against the layers made
//! from nothing, in the store that writes and in one that follows its file, with a project kept apart and without.

use std::path::{Path, PathBuf};

use eventfull_core::{Actor, ActorId, CallOwned, FactRef, Pin, ProjectId, PutOwned, RunId, TrackId, Unpin};
use eventfull_store::{Aborted, Apart, CloseAs, Follow, GatherOptions, LaneTrack, PreparedPut, ProjectOptions, SeriesChain, Storage};
use eventfull_store::{Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::{ClockSpan, Tick, TickSpan};

use ww_tape::TrackDefOwned;

use crate::drive::{host, options, record, track_def};

/// Events tracks that the runs of a check are put on.
pub const LAYER_TRACKS: u8 = 3;

/// Who makes the edits that are undone.
const PERSON: Actor = Actor { id: ActorId(1), session: 0 };

/// Most runs a check begins.
const RUNS_MAX: usize = 24;

/// One operation on a store's layers. Runs and puts are named by their place among those there are, modulo their count; one
/// that the store refuses changes nothing, and is checked as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerOp {
    /// Begin a run with every track, unsaved or not, and with a memory-only track or not.
    Begin {
        unsaved: bool,
        memory: bool,
    },
    /// End a run being written.
    Close {
        run: u8,
    },
    /// Put a run on the tracks of the bits `tracks`: over the tops, or beside them; whole, or over a stretch from `from`.
    Put {
        run: u8,
        tracks: u8,
        from: Option<u8>,
        beside: bool,
    },
    /// Put a run withheld.
    Prepare {
        run: u8,
    },
    /// Show a withheld put, and hide a shown one.
    Swap {
        show: u8,
        hide: u8,
    },
    Withdraw {
        put: u8,
        tracks: u8,
    },
    Pin {
        run: u8,
        track: u8,
    },
    Unpin {
        run: u8,
        track: u8,
    },
    Undo,
    Redo,
    /// Delete a run, its puts withdrawn before, or restore it.
    Delete {
        run: u8,
    },
    Restore {
        run: u8,
    },
    Save {
        run: u8,
    },
    Discard {
        run: u8,
    },
    /// Attach one of the two other projects, or reference it whole.
    Refer {
        other: bool,
        whole: bool,
    },
    Detach {
        other: bool,
    },
    /// Another project puts one run more, and this one reads on in it.
    OtherGrows {
        other: bool,
    },
    Compact,
    Reopen,
}

/// Where the layers kept differ from those made from nothing, or a store that failed.
#[derive(Debug)]
pub enum LayersMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// Opening, making or reading a store failed.
    Store { at: &'static str, error: Box<StoreError> },
    /// The layers of a lane differ.
    Differs(Box<LayersDiffer>),
}

/// A lane whose kept layers are not those made from nothing.
#[derive(Debug)]
pub struct LayersDiffer {
    pub after: LayerOp,
    /// Which store keeps them
    pub at: &'static str,
    pub lane: LaneTrack,
    pub kept: String,
    pub made: String,
}

/// What a check saw: that its operations reached what it checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayersSeen {
    /// Operations that named nothing, or that the store refused, by their place, and why
    pub refused: Vec<(usize, LayerOp, String)>,
    /// Most layers on one lane
    pub deepest: usize,
    /// Most lanes of another project kept apart
    pub apart: usize,
}

struct Check {
    dir: tempfile::TempDir,
    store: Store,
    follower: Store,
    others: [(ProjectId, Store); 2],
    runs: Vec<(RunId, Option<StoreWriter>)>,
    /// Runs begun so far here and in the other projects: each record is another
    begun: usize,
    seen: LayersSeen,
}

fn failed(at: &'static str) -> impl Fn(StoreError) -> LayersMismatch {
    move |error| LayersMismatch::Store { at, error: Box::new(error) }
}

fn follower(path: &Path) -> Result<Store, LayersMismatch> {
    Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).map_err(failed("open to read"))
}

/// The id of the check's track `n`.
fn track(n: u8) -> TrackId {
    eventfull_store::describe::track_def_id(&track_def(0, usize::from(n % LAYER_TRACKS), (1, 1), false))
}

fn tracks(bits: u8) -> Vec<TrackId> {
    (0..LAYER_TRACKS).filter(|n| bits & (1 << n) != 0).map(track).collect()
}

/// The one `n` names of `of`, by its place modulo their count.
fn nth<T>(mut of: impl ExactSizeIterator<Item = T>, n: u8) -> Option<T> {
    let count = of.len().max(1);
    of.nth(usize::from(n) % count)
}

/// Begin a run on `store` with every track.
fn begin(store: &Store, n: usize, storage: Storage) -> Result<StoreWriter, StoreError> {
    let mut w = store.begin_run(&record(n), eventfull_store::RunOptions { storage, ..options() })?;
    let clock = w.add_clock(&host())?;
    for t in 0..LAYER_TRACKS {
        let def = track_def(0, usize::from(t), (w.next_track_number()?, clock), false);
        w.add_events_track(&def)?;
    }
    Ok(w)
}

/// The definition of a run's memory-only series track.
fn memory_track((number, clock): (u32, u32)) -> TrackDefOwned {
    let element = ww_tape::ElementDesc::of(ww_tape::Element::I32);
    let grid = ww_tape::GridDefOwned {
        channels: shrink_wrap::UNib32(1),
        period: exact_units::Ratio64::new(1000, 1).expect("positive"),
        scale: ww_tape::Magnitude::ONE,
        summaries: None,
        media: None,
        axes: Vec::new(),
    };
    TrackDefOwned {
        kind: ww_tape::TrackKindOwned::Series(grid),
        items: ww_tape::ItemsOwned::Numbers { element, unit: None },
        ..track_def(0, usize::from(LAYER_TRACKS), (number, clock), false)
    }
}

/// Options of a store that gathers at every close: the next opening starts from slots, and an undo reads the entries before.
fn gathering() -> StoreOptions {
    let gather = GatherOptions {
        bytes_min: exact_units::Bytes::new(0),
        times_min: 0,
        ..GatherOptions::default()
    };
    StoreOptions {
        project: ProjectOptions { gather, ..ProjectOptions::deterministic() },
        ..StoreOptions::deterministic()
    }
}

/// Apply `ops` to a store; the first lane whose kept layers differ from those made from nothing after one of them.
pub fn check_layers(ops: &[LayerOp]) -> Result<LayersSeen, LayersMismatch> {
    let dir = tempfile::tempdir().map_err(LayersMismatch::Scratch)?;
    let path = dir.path().join("p.wwt");
    let store = Store::open(&path, gathering()).map_err(failed("open"))?;
    // a deterministic project has id 0, as the one that refers to it: these have ids of their own, which no outcome rests on
    let own_id = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
    let other = |name: &str| {
        let store = Store::open(&dir.path().join(name), StoreOptions { project: own_id.clone(), ..StoreOptions::deterministic() });
        store.map(|s| (s.project().id(), s)).map_err(failed("open another"))
    };
    let others = [other("a.wwt")?, other("b.wwt")?];
    let follower = follower(&path)?;
    let mut c = Check {
        dir,
        store,
        follower,
        others,
        runs: Vec::new(),
        begun: 0,
        seen: LayersSeen::default(),
    };
    for (n, (_, store)) in c.others.iter().enumerate() {
        let made = begin(store, 1000 * (n + 1), Storage::Saved).and_then(|mut w| {
            store.put(w.id(), &tracks(1 | 2), None, Aborted::Allow)?;
            w.close(CloseAs::Closed)
        });
        made.map_err(failed("another project"))?;
    }
    for (n, op) in ops.iter().enumerate() {
        if let Some(why) = c.apply(*op)? {
            c.seen.refused.push((n, *op, why));
        }
        c.compare(*op)?;
    }
    Ok(c.seen)
}

impl Check {
    fn path(&self) -> PathBuf {
        self.dir.path().join("p.wwt")
    }

    /// The first of the other projects, or the second.
    fn other(&self, second: bool) -> &(ProjectId, Store) {
        let [a, b] = &self.others;
        if second { b } else { a }
    }

    fn run(&self, run: u8) -> Option<RunId> {
        nth(self.runs.iter(), run).map(|(id, _)| *id)
    }

    /// Do `op`; why the store did not, where it refuses it or it names nothing and all stays as it was.
    fn apply(&mut self, op: LayerOp) -> Result<Option<String>, LayersMismatch> {
        if let LayerOp::Reopen = op {
            // every writer ends first: a run not ended is recovered
            for (_, w) in &mut self.runs {
                if let Some(mut w) = w.take() {
                    w.close(CloseAs::Closed).map_err(failed("close"))?;
                }
            }
            self.store.close().map_err(failed("close"))?;
            self.store = Store::open(&self.path(), gathering()).map_err(failed("open again"))?;
            let held = self.store.project().state().runs;
            self.runs.retain(|(run, _)| held.contains_key(run));
            self.follower = follower(&self.path())?;
            return Ok(None);
        }
        Ok(self.edit(op).map_or_else(|| Some("names nothing".into()), |r| r.err().map(|e| e.to_string())))
    }

    /// Do `op`, which leaves the store open; None where it names nothing.
    fn edit(&mut self, op: LayerOp) -> Option<Result<(), StoreError>> {
        let state = || self.store.project().state();
        Some(match op {
            LayerOp::Begin { unsaved, memory } => {
                let bytes_max = eventfull_store::MEMORY_BYTES_MIN;
                let storage = if unsaved { Storage::Unsaved { bytes_max } } else { Storage::Saved };
                (self.runs.len() < RUNS_MAX).then(|| self.begin(storage, memory))?
            }
            LayerOp::Close { run } => {
                let (_, w) = nth(self.runs.iter_mut(), run)?;
                w.take()?.close(CloseAs::Closed).map(drop)
            }
            LayerOp::Put { run, tracks: on, from, beside } => {
                let (run, on) = (self.run(run)?, tracks(on));
                let range = from.map(|from| {
                    let span = TickSpan::new(Tick(i64::from(from)), Tick(i64::from(from) + 10)).expect("ends after its start");
                    ClockSpan { clock: host().key(), span }
                });
                if beside && !self.store.is_unsaved(run) {
                    let put = PutOwned {
                        run,
                        tracks: on,
                        range,
                        over: Vec::new(),
                        from: None,
                        withheld: false,
                    };
                    self.store.call_as(PERSON, CallOwned::Put(put)).map(drop)
                } else {
                    self.store.put(run, &on, range, Aborted::Allow).map(drop)
                }
            }
            LayerOp::Prepare { run } => {
                let put = PreparedPut {
                    run: self.run(run)?,
                    tracks: tracks(u8::MAX),
                    range: None,
                    over: Vec::new(),
                };
                self.store.prepare_put(PERSON, put, Aborted::Allow).map(drop)
            }
            LayerOp::Swap { show, hide } => {
                let state = state();
                let one = |of: Option<&FactRef>| of.copied().into_iter().collect();
                let call = eventfull_core::ShowPutsOwned {
                    show: one(nth(state.withheld.keys(), show)),
                    hide: one(nth(state.puts.keys(), hide)),
                    items: Vec::new(),
                    paths: Vec::new(),
                };
                self.store.call_as(PERSON, CallOwned::ShowPuts(call)).map(drop)
            }
            LayerOp::Withdraw { put, tracks: of } => {
                let state = state();
                let (at, put) = nth(state.puts.iter(), put)?;
                let of: Vec<TrackId> = tracks(of).into_iter().filter(|t| put.tracks.contains(t)).collect();
                self.store.withdraw(*at, &of)
            }
            LayerOp::Pin { run, track: on } => {
                let pin = Pin { track: track(on), run: self.run(run)?, range: None };
                self.store.call_as(PERSON, CallOwned::Pin(pin)).map(drop)
            }
            LayerOp::Unpin { run, track: on } => {
                let unpin = Unpin { track: track(on), run: self.run(run)? };
                self.store.call_as(PERSON, CallOwned::Unpin(unpin)).map(drop)
            }
            LayerOp::Undo => self.store.undo_as(PERSON).map(drop),
            LayerOp::Redo => self.store.redo_as(PERSON).map(drop),
            LayerOp::Delete { run } => {
                let run = self.run(run)?;
                for (at, put) in state().puts.into_iter().filter(|(at, _)| at.run == run) {
                    let of: Vec<TrackId> = put.tracks.into_iter().collect();
                    if let Err(e) = self.store.withdraw(at, &of) {
                        return Some(Err(e));
                    }
                }
                self.store.delete_run(run)
            }
            LayerOp::Restore { run } => self.store.restore_run(self.run(run)?),
            LayerOp::Save { run } => self.store.save_run(self.run(run)?).map(drop),
            LayerOp::Discard { run } => {
                let (id, w) = nth(self.runs.iter_mut(), run)?;
                if !self.store.is_unsaved(*id) {
                    return None;
                }
                let id = *id;
                let done = match w.take() {
                    Some(w) => w.discard(),
                    None => self.store.discard_run(id),
                };
                self.runs.retain(|(run, _)| *run != id);
                done
            }
            LayerOp::Refer { other, whole } => {
                let ((project, _), name) = (self.other(other), if other { "b.wwt" } else { "a.wwt" });
                if whole {
                    self.store.refer(*project, name, true)
                } else {
                    self.store.attach(&self.dir.path().join(name)).map(drop)
                }
            }
            LayerOp::Detach { other } => self.store.detach(self.other(other).0),
            LayerOp::OtherGrows { other } => {
                self.begun += 1;
                let (_, store) = self.other(other);
                let made = begin(store, 1000 * (usize::from(other) + 1) + self.begun, Storage::Saved).and_then(|mut w| {
                    store.put(w.id(), &tracks(u8::MAX), None, Aborted::Allow)?;
                    w.close(CloseAs::Closed)
                });
                made.and_then(|_| self.store.refresh_references()).map(drop)
            }
            LayerOp::Compact => self.store.compact().map(drop),
            LayerOp::Reopen => return None,
        })
    }

    fn begin(&mut self, storage: Storage, memory: bool) -> Result<(), StoreError> {
        self.begun += 1;
        let mut w = begin(&self.store, self.begun, storage)?;
        if memory {
            let clock = w.clock_number(&host()).expect("begun with its clock");
            let def = memory_track((w.next_track_number()?, clock));
            let mut samples = w.add_series_track(&def, Tick(0), None, SeriesChain::Memory)?;
            samples.push_samples::<i32>(&[1, 2, 3])?;
        }
        self.runs.push((w.id(), Some(w)));
        Ok(())
    }

    /// Compare what each store keeps with what it makes from nothing.
    fn compare(&mut self, after: LayerOp) -> Result<(), LayersMismatch> {
        self.follower.refresh().map_err(failed("refresh"))?;
        self.follower.refresh_references().map_err(failed("refresh"))?;
        let other = self.others[0].0;
        for (at, store) in [("the writer", &self.store), ("the follower", &self.follower)] {
            for apart in [Apart::new(), Apart::from_iter([other])] {
                let (kept, made) = (store.layers_apart(&apart), store.layers_from_nothing(&apart));
                self.seen.deepest = self.seen.deepest.max(kept.values().map(Vec::len).max().unwrap_or(0));
                self.seen.apart = self.seen.apart.max(kept.keys().filter(|l| l.project == Some(other)).count());
                let lanes = kept.keys().chain(made.keys());
                if let Some(&lane) = lanes.into_iter().find(|lane| kept.get(lane) != made.get(lane)) {
                    let [kept, made] = [&kept, &made].map(|of| format!("{:?}", of.get(&lane)));
                    return Err(LayersMismatch::Differs(Box::new(LayersDiffer { after, at, lane, kept, made })));
                }
            }
        }
        Ok(())
    }
}
