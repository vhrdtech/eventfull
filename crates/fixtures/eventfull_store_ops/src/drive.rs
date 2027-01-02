//! A store driven by applied operations, and what it reads compared with the model.

use eventfull_core::{Ends, EventsDef, FactRef, ProducerOwned, Refusal, RunId, RunRecordOwned, TrackId};
use eventfull_store::{
    Aborted, CloseAs, EventsWriter, MemoryBound, Refused, RunNeeded, RunOptions, RunRefused, Store, StoreError, StoreOptions, StoreWriter,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::model::{Applied, Item, Model};

/// A scratch folder, in memory where the system has such a place: a track's pieces in files sync each of them, which a disk takes its
/// time for.
pub(crate) fn scratch() -> std::io::Result<tempfile::TempDir> {
    let memory = std::path::Path::new("/dev/shm");
    let made = if memory.is_dir() {
        tempfile::tempdir_in(memory)
    } else {
        tempfile::tempdir()
    };
    made.or_else(|_| tempfile::tempdir())
}

/// Where a driven store keeps its project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    /// A project file in a scratch folder.
    File,
    /// A store kept in memory whole, bounded far above what an operation sequence writes, spilled to a file by
    /// [Applied::Spill].
    Memory,
}

/// The bound of a driven memory store: [crate::OPS_MAX] operations write far less.
const MEMORY_BOUND_BYTES: u64 = 1 << 30;

/// Where a piece of a driven memory store is cut until it spills: a few operations fill one. The file it spills to is never cut
/// by size.
const MEMORY_CUT_BYTES: exact_units::Bytes<u64> = exact_units::Bytes::new(4 << 10);

/// Items of a run's chunk: small, so a few pushes seal.
const CHUNK_ITEMS: u32 = 4;

/// What a store read differs in from the model, or a call the model takes that the store refused.
#[derive(Debug)]
pub enum Mismatch {
    /// No scratch folder for the file store.
    Scratch(std::io::Error),
    /// The store did not open.
    Open { backing: Backing, error: Box<StoreError> },
    /// The store refused a call the model applies.
    Refused {
        backing: Backing,
        op: Applied,
        error: Box<StoreError>,
    },
    /// The closed project's state doesn't hold what its entries make.
    State(Box<eventfull_store::check::Check>),
    /// A read gave other items than the model holds.
    Items {
        backing: Backing,
        at: &'static str,
        run: usize,
        track: usize,
        got: Vec<Item>,
        want: Vec<Item>,
    },
    /// The joined read of a run and its backfill runs gave other than the timeline's read.
    Joined {
        backing: Backing,
        run: usize,
        track: usize,
        why: String,
    },
    /// The items of lanes are not the timeline's, or a stamp stood for others.
    Lanes { backing: Backing, why: String },
    /// A compact of named runs did other than the model, or freed less than was told.
    Compact { backing: Backing, why: String },
    /// A read gave items out of order of start, or a hole.
    Order {
        backing: Backing,
        at: &'static str,
        run: usize,
        track: usize,
        why: String,
    },
}

/// One run as the driver writes it.
struct DrivenRun {
    id: RunId,
    writer: Option<StoreWriter>,
    tracks: Vec<(TrackId, Option<EventsWriter>)>,
    /// The put of each track
    puts: Vec<FactRef>,
}

/// A store with the runs it writes.
pub(crate) struct Driver {
    backing: Backing,
    store: Store,
    runs: Vec<DrivenRun>,
    dir: tempfile::TempDir,
    /// Spills made
    spills: u32,
    asker: crate::lanes::LaneAsker,
}

/// The run options of every driven run: deterministic, small chunks, a reorder window of one item.
pub(crate) fn options() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = CHUNK_ITEMS;
    o.window = 1;
    o.embed_bundles = false;
    o
}

/// The record of the run begun `n`th: one id per place.
pub(crate) fn record(n: usize) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "store-ops".into(),
            version: FullVersionOwned::new("eventfull_store_ops".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{n:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// The host clock every run's tracks are on: 1 GHz.
pub(crate) fn host() -> Clock {
    let rate = Rate::new(Magnitude::pow10(9));
    Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, rate, "host".into()).expect("a 1 GHz clock is valid")
}

/// The definition of track `track` of run `run` under `number`: a name of its own, so each run's track is a timeline
/// track alone.
pub(crate) fn track_def(run: usize, track: usize, (number, clock): (u32, u32), spans: bool) -> TrackDefOwned {
    let label = format!("r{run}t{track}");
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name(&label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "run".into(), value: run.to_string() }],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("store_ops".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label,
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef {
            ends: if spans { Ends::Spans } else { Ends::Instants },
            flags: true,
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

impl Driver {
    /// Close the store and hold its file's state against its entries; nothing of a memory store never spilled.
    pub(crate) fn check_state(self) -> Result<(), Mismatch> {
        let Self { backing, store, runs, dir, asker, .. } = self;
        let failed = |error| Mismatch::Open { backing, error: Box::new(error) };
        drop((runs, asker));
        let path = match backing {
            Backing::File => dir.path().join("p.wwt"),
            Backing::Memory => match store.spilled_to() {
                Some(path) => path,
                None => return Ok(()),
            },
        };
        store.close().map_err(failed)?;
        let check = eventfull_store::check::check(&path, &StoreOptions::deterministic()).map_err(failed)?;
        if check.verdict() == eventfull_store::check::Verdict::Whole {
            Ok(())
        } else {
            Err(Mismatch::State(Box::new(check)))
        }
    }

    /// A new store on `backing`.
    pub(crate) fn new(backing: Backing) -> Result<Self, Mismatch> {
        let open = |error| Mismatch::Open { backing, error: Box::new(error) };
        let dir = tempfile::tempdir().map_err(Mismatch::Scratch)?;
        let store = match backing {
            Backing::File => Store::open(&dir.path().join("p.wwt"), StoreOptions::deterministic()).map_err(open)?,
            Backing::Memory => {
                let bound = MemoryBound::keeping(MEMORY_BOUND_BYTES, MEMORY_BOUND_BYTES);
                let mut options = StoreOptions::deterministic();
                options.project.memory_cut_bytes = Some(MEMORY_CUT_BYTES);
                Store::memory(options, bound).map_err(open)?
            }
        };
        let asker = crate::lanes::LaneAsker::new(&store, 4);
        Ok(Self { backing, store, runs: Vec::new(), dir, spills: 0, asker })
    }

    /// Apply `op`, as the model applied it, and check what it reads against `model`.
    pub(crate) fn apply(&mut self, op: &Applied, model: &Model) -> Result<(), Mismatch> {
        let backing = self.backing;
        let refused = |error| Mismatch::Refused { backing, op: op.clone(), error: Box::new(error) };
        match op {
            Applied::Begin => self.begin().map_err(refused),
            Applied::Track { run, spans } => self.track(*run, *spans).map_err(refused),
            Applied::Push { run, track, item } => self.push(*run, *track, item).map_err(refused),
            Applied::Seal { run } => self.writer(*run).map_or(Ok(()), |w| w.seal_all()).map_err(refused),
            Applied::Close { run } => self.close(*run).map_err(refused),
            Applied::Reopen { run } => self.reopen(*run).map_err(refused),
            Applied::Cut => self.store.cut().map_err(refused),
            Applied::Snapshot => self.snapshot(model),
            Applied::Read => {
                self.read(model)?;
                self.asker.check(&self.store, &[]).map_err(|why| Mismatch::Lanes { backing, why })
            }
            Applied::Spill => self.spill().map_err(refused),
            Applied::CompactRuns { run, also, both } => self.compact_runs(*run, *also, *both),
            Applied::CompactRunsRefused { run } => self.compact_refused(*run),
        }
    }

    /// Spill a memory store to a new file and remove the one it spilled to before, where a copy left it.
    fn spill(&mut self) -> Result<(), StoreError> {
        if self.backing == Backing::File {
            return Ok(());
        }
        let before = self.store.spilled_to();
        self.spills += 1;
        self.store.spill(&self.dir.path().join(format!("spill{}.wwt", self.spills)))?;
        match before.map(|b| (std::fs::remove_file(&b), b)) {
            Some((Err(error), path)) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(StoreError::Io { what: "removing a file spilled to", path, error })
            }
            _ => Ok(()),
        }
    }

    /// Whether the store lies in a file: a project file, or the one a memory store spilled to.
    fn has_file(&self) -> bool {
        self.backing == Backing::File || self.spills > 0
    }

    /// Withhold run `run`, hide `also`, and compact those named; the one not named is restored.
    fn compact_runs(&mut self, run: usize, also: Option<usize>, both: bool) -> Result<(), Mismatch> {
        let backing = self.backing;
        let op = Applied::CompactRuns { run, also, both };
        let refused = |error| Mismatch::Refused { backing, op: op.clone(), error: Box::new(error) };
        let differs = |why: String| Mismatch::Compact { backing, why };
        for r in std::iter::once(run).chain(also).filter_map(|r| self.runs.get(r)) {
            for (put, (track, _)) in r.puts.iter().zip(&r.tracks) {
                self.store.withdraw(*put, &[*track]).map_err(refused)?;
            }
        }
        let r = self.runs.get(run).expect("the model compacts a run it closed");
        let restored = also.filter(|_| !both);
        let also = also.map(|a| self.runs.get(a).expect("the model hides a run it closed").id);
        also.map_or(Ok(()), |id| self.store.delete_run(id).map(drop)).map_err(refused)?;
        let mut named: Vec<RunId> = std::iter::once(r.id).chain(also.filter(|_| both)).collect();
        if self.has_file() {
            // a run with late items is refused by the name of its backfill run, which is then named too
            let told = loop {
                match self.store.bytes_of_compact_runs(&named) {
                    Err(StoreError::Runs(RunRefused::Needed { why: RunNeeded::HasBackfill { backfill }, .. }))
                        if !named.contains(&backfill) =>
                    {
                        named.push(backfill);
                    }
                    told => break told.map_err(refused)?,
                }
            };
            let done = self.store.compact_runs(&named).map_err(refused)?;
            named.sort();
            let freed = done.project_bytes.0.saturating_sub(done.project_bytes.1);
            let kept: Vec<RunId> = also.filter(|_| !both).into_iter().collect();
            let as_told = told.runs == done.runs && told.kept == done.kept && told.stream_bytes == done.stream_bytes;
            if done.runs != named || done.kept != kept || !as_told || told.project_bytes_min > freed {
                return Err(differs(format!("named {named:?}, told {told:?}, done {done:?}")));
            }
            for id in named {
                let again = self.store.restore_run(id);
                if !matches!(again, Err(StoreError::Project(Refusal::Removed { run })) if run == id) {
                    return Err(differs(format!("{id:?} restored: {again:?}")));
                }
            }
        } else {
            let asked = self.store.compact_runs(&named);
            if !matches!(asked, Err(StoreError::Refused(Refused::InMemory { .. }))) {
                return Err(differs(format!("a memory store with no file: {asked:?}")));
            }
        }
        let Some(r) = restored.and_then(|a| self.runs.get_mut(a)) else {
            return Ok(());
        };
        self.store.restore_run(r.id).map_err(refused)?;
        for (put, (track, _)) in r.puts.iter_mut().zip(&r.tracks) {
            *put = self.store.put(r.id, &[*track], None, Aborted::Allow).map_err(refused)?;
        }
        Ok(())
    }

    /// A compact of run `run` while a run is written: refused, and told so.
    fn compact_refused(&self, run: usize) -> Result<(), Mismatch> {
        let id = self.runs.get(run).expect("the model compacts a run it closed").id;
        let is_refused = |e: &StoreError| match e {
            StoreError::Runs(_) => self.has_file(),
            StoreError::Refused(Refused::InMemory { .. }) => !self.has_file(),
            _ => false,
        };
        let (told, done) = (self.store.bytes_of_compact_runs(&[id]), self.store.compact_runs(&[id]));
        if told.as_ref().is_err_and(is_refused) && done.as_ref().is_err_and(is_refused) {
            return Ok(());
        }
        let why = format!("while a run is written: told {told:?}, done {done:?}");
        Err(Mismatch::Compact { backing: self.backing, why })
    }

    fn writer(&self, run: usize) -> Option<&StoreWriter> {
        self.runs.get(run).and_then(|r| r.writer.as_ref())
    }

    fn begin(&mut self) -> Result<(), StoreError> {
        let w = self.store.begin_run(&record(self.runs.len()), options())?;
        self.runs.push(DrivenRun {
            id: w.id(),
            writer: Some(w),
            tracks: Vec::new(),
            puts: Vec::new(),
        });
        Ok(())
    }

    fn track(&mut self, run: usize, spans: bool) -> Result<(), StoreError> {
        let r = self.runs.get_mut(run).expect("the model applies a track to a run it began");
        let w = r.writer.as_mut().expect("the model adds a track to a run being written");
        // a reopened session numbers the run's tracks and clocks anew: the writer gives the numbers
        let clock = match w.clock_number(&host()) {
            Some(n) => n,
            None => w.add_clock(&host())?,
        };
        let def = track_def(run, r.tracks.len(), (w.next_track_number()?, clock), spans);
        let h = w.add_events_track(&def)?;
        let id = eventfull_store::describe::track_def_id(&def);
        r.puts.push(self.store.put(r.id, &[id], None, Aborted::Allow)?);
        r.tracks.push((id, Some(h)));
        Ok(())
    }

    fn push(&mut self, run: usize, track: usize, (start, end, flags, payload): &Item) -> Result<(), StoreError> {
        let r = self.runs.get_mut(run).expect("the model pushes to a run it began");
        let (_, h) = r.tracks.get_mut(track).expect("the model pushes to a track it added");
        let h = h.as_mut().expect("the model pushes to a run being written");
        h.push(Tick(*start), Tick(*end), *flags, payload)
    }

    fn close(&mut self, run: usize) -> Result<(), StoreError> {
        let r = self.runs.get_mut(run).expect("the model closes a run it began");
        for (_, h) in &mut r.tracks {
            *h = None;
        }
        let mut w = r.writer.take().expect("the model closes a run being written");
        w.close(CloseAs::Closed).map(drop)
    }

    fn reopen(&mut self, run: usize) -> Result<(), StoreError> {
        let r = self.runs.get_mut(run).expect("the model reopens a run it began");
        let w = self.store.reopen(r.id, options())?;
        for (id, h) in &mut r.tracks {
            let number = w
                .track_number(*id)
                .ok_or(StoreError::Refused(eventfull_store::Refused::UnknownTrack { number: 0 }))?;
            *h = Some(w.events(number).ok_or(StoreError::Refused(eventfull_store::Refused::TrackHeld { number }))?);
        }
        r.writer = Some(w);
        Ok(())
    }

    /// Every run being written, in a snapshot: its items and its backfill run's are the model's, those of a run
    /// reopened among the model's.
    fn snapshot(&self, model: &Model) -> Result<(), Mismatch> {
        let backing = self.backing;
        let snap = self
            .store
            .snapshot()
            .map_err(|error| Mismatch::Refused { backing, op: Applied::Snapshot, error: Box::new(error) })?;
        for (run, r) in self.runs.iter().enumerate() {
            let Some(m) = model.runs.get(run).filter(|m| m.live) else {
                continue;
            };
            let Some(rs) = snap.runs.get(&r.id) else {
                return Err(Mismatch::Order {
                    backing,
                    at: "snapshot",
                    run,
                    track: 0,
                    why: "a run being written is not in it".into(),
                });
            };
            for (track, (id, _)) in r.tracks.iter().enumerate() {
                let mut got = Vec::new();
                for s in std::iter::once(rs).chain(rs.backfill.as_deref()) {
                    let Some(t) = s.tracks.get(id) else { continue };
                    let read = t.items(None, self.store.cache()).map_err(|error| Mismatch::Refused {
                        backing,
                        op: Applied::Snapshot,
                        error: Box::new(error),
                    })?;
                    got.extend(read.items.into_iter().map(|i| (i.start, i.end, i.flags, i.payload)));
                }
                got.sort();
                let want = model.sorted(run, track);
                let fits = if m.reopened { is_sub_multiset(&got, &want) } else { got == want };
                if !fits {
                    return Err(Mismatch::Items { backing, at: "snapshot", run, track, got, want });
                }
            }
        }
        Ok(())
    }

    /// Every track of every run through the timeline: the run and its backfill runs merged, in order of start.
    fn read(&self, model: &Model) -> Result<(), Mismatch> {
        let backing = self.backing;
        let err = |error| Mismatch::Refused { backing, op: Applied::Read, error: Box::new(error) };
        let timeline = self.store.timeline().map_err(err)?;
        let gone = |run: usize| model.runs.get(run).is_some_and(|m| m.gone);
        for (run, r) in self.runs.iter().enumerate().filter(|(run, _)| !gone(*run)) {
            for (track, (id, _)) in r.tracks.iter().enumerate() {
                let read = timeline.track(*id).and_then(|t| t.items(None)).map_err(err)?;
                if let Some(h) = read.holes.first() {
                    return Err(Mismatch::Order { backing, at: "read", run, track, why: format!("a hole: {h:?}") });
                }
                if read.items.windows(2).any(|w| matches!(w, [a, b] if a.start > b.start)) {
                    return Err(Mismatch::Order {
                        backing,
                        at: "read",
                        run,
                        track,
                        why: "out of order of start".into(),
                    });
                }
                let named = read
                    .items
                    .iter()
                    .map(|i| (i.name.run(), i.name.ordinal(), i.start, i.end, i.flags, i.payload.clone()));
                if let Some(why) = crate::joined::differs(&self.store, r.id, *id, &named.collect::<Vec<_>>()).map_err(err)? {
                    return Err(Mismatch::Joined { backing, run, track, why });
                }
                let mut got: Vec<Item> = read.items.into_iter().map(|i| (i.start, i.end, i.flags, i.payload)).collect();
                got.sort();
                let want = model.sorted(run, track);
                if got != want {
                    return Err(Mismatch::Items { backing, at: "read", run, track, got, want });
                }
            }
        }
        Ok(())
    }
}

/// Whether every item of sorted `part` is in sorted `whole`, as often at least.
fn is_sub_multiset(part: &[Item], whole: &[Item]) -> bool {
    let mut w = whole.iter();
    part.iter().all(|p| w.by_ref().any(|x| x == p))
}
