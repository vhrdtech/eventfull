//! A project: one file, `<name>.wwt`, written by one [TapeMux] and holding the project's entries.
//!
//! The project file is one chain of ww_tape pieces in one file ([PieceTapes::One]), its owner id the project's
//! ([ProjectId::to_tape]). Its writer is one [TapeMux]: every unit of the project goes through its one bounded queue,
//! and the file's kernel lock ([ww_tape_fs::FileSink]) keeps a second writer out, in this process or another.
//!
//! Every fact about the project is an [Entry](eventfull_core::Entry) record: a call about one run on that run's facts
//! track, every other call on the project track ([ENTRY_CLOCK] counts wall nanoseconds for both). Their place in the
//! file is their order. Each call is applied to the [ProjectModel] before it is written, so a refused call writes
//! nothing; an open reads the entries back into the model in file order.
//!
//! An open writes nothing by itself. Its first call writes an [Opened](eventfull_core::Call::Opened) entry first,
//! naming the machine and eventfull's version; an open that makes no call leaves the file's bytes as they were.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eventfull_core::{
    Actor, CallOwned, CreateOwned, EntryOwned, EntryRef, OpenId, OpenedOwned, ProjectId, ProjectModel, ProjectState, RunId,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{
    BlockId, BlockKind, BlockWriter, ChainOptions, ClockNum, ClockOrigin, ClockSpec, ClockTime, EventsDef, Items, Magnitude, PieceTapes,
    Segment, TrackKind, TrackNum, TrackRepeat, TrackSpec, TypeRef,
};
use ww_tape_fs::FilePieces;
use ww_tape_mux::{MuxOptions, RecordsHandle, TapeMux};

use crate::describe::{TrackOwner, store_key};
use crate::error::{Refused, StoreError, push_error};
use crate::read::{ChainReader, ReadMode};
use crate::sink::RunTapes;
use crate::sources::{OpenFiles, PieceFiles};
use crate::sync::Guarded;

/// Path of an entry in `eventfull_core`'s bundle: the item of the project track and of every facts track.
pub const ENTRY_PATH: &str = "Entry";
/// Name of the project track, its key's one segment under the store's root.
pub const PROJECT_TRACK: &str = "project";
/// Name of the facts tracks, one per run, told apart by their owner.
pub const FACTS_TRACK: &str = "facts";
/// Name of the clock of every entry track: wall nanoseconds since the Unix epoch.
pub const ENTRY_CLOCK: &str = "wall";
/// Bytes of the record block one entry goes in; an entry past it is refused.
pub const ENTRY_BYTES_MAX: usize = 64 << 10;

/// How a project is opened and written.
#[derive(Debug, Clone)]
pub struct ProjectOptions {
    /// Who makes the calls of this open.
    pub actor: Actor,
    /// The machine's name, for the open's [Opened](eventfull_core::Call::Opened) entry.
    pub machine: String,
    /// Same calls, same bytes: the project id, the open id and every entry's wall time are 0.
    pub deterministic: bool,
    /// The writing thread's queue and chores.
    pub mux: MuxOptions,
    /// When the project file's current piece is cut: every run's tracks share its pieces.
    pub cut: ww_tape::CutPolicy,
}

impl ProjectOptions {
    /// Options of `actor` on machine `machine`, not deterministic.
    pub fn new(actor: Actor, machine: impl Into<String>) -> Self {
        Self {
            actor,
            machine: machine.into(),
            deterministic: false,
            mux: MuxOptions::default(),
            cut: ChainOptions::default().cut,
        }
    }

    /// Deterministic options: an actor of id 0, machine `"-"`.
    pub fn deterministic() -> Self {
        let actor = Actor { id: eventfull_core::ActorId(0), session: 0 };
        Self { deterministic: true, ..Self::new(actor, "-") }
    }

    fn wall(&self) -> Tick {
        Tick(if self.deterministic { 0 } else { crate::store::system_wall_ns() })
    }
}

/// The numbers the project file gives its entry tracks.
#[derive(Debug, Clone, Copy)]
struct EntryTracks {
    clock: ClockNum,
    project: TrackNum,
}

/// The model and what this open wrote: under one lock, so entries are applied and written in one order.
struct Written {
    model: ProjectModel,
    /// This open's [Opened](eventfull_core::Call::Opened) entry is written
    opened: bool,
    /// Anything was written in this open: its close closes the piece
    wrote: bool,
    /// The facts track of each run that has one in this open, by the mux's number
    facts: BTreeMap<RunId, TrackNum>,
}

/// An open project file, written by this process; see the [module docs](self). Its runs' writers share it.
pub struct ProjectFile {
    inner: Arc<ProjectInner>,
}

/// What a project file's runs share with it: its writing thread, its entries and its model.
pub(crate) struct ProjectInner {
    pub(crate) path: PathBuf,
    id: ProjectId,
    options: ProjectOptions,
    open: OpenId,
    pub(crate) mux: TapeMux<RunTapes>,
    records: RecordsHandle<RunTapes>,
    tracks: EntryTracks,
    written: Mutex<Written>,
}

impl ProjectFile {
    /// Create a project at `path`, a file that must not exist: its definitions, its project track and the
    /// [Create](eventfull_core::Call::Create) entry.
    pub fn create(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        Ok(Self { inner: Arc::new(ProjectInner::create(path, options)?) })
    }

    /// Open the project at `path` to write: its entries read into its model, its last piece resumed after its last
    /// whole block. Refused while another writer holds the file.
    pub fn open(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        Ok(Self { inner: Arc::new(ProjectInner::open(path, options)?) })
    }

    /// The project's file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// The project's id.
    pub fn id(&self) -> ProjectId {
        self.inner.id
    }

    /// The project's state as of every call made so far.
    pub fn state(&self) -> ProjectState {
        self.inner.state()
    }

    /// Make `call`: applied to the project's state, then written as the next entry of its track. A refused call
    /// changes and writes nothing. The first call of an open writes the open's
    /// [Opened](eventfull_core::Call::Opened) entry before it.
    pub fn call(&self, call: CallOwned) -> Result<EntryRef, StoreError> {
        self.inner.call(call)
    }

    /// What the project's runs share with it.
    pub(crate) fn inner(&self) -> &Arc<ProjectInner> {
        &self.inner
    }

    /// Close the project: every unit sent is placed and the piece closed. An open that wrote nothing leaves the
    /// file's bytes as they were. Refused while a run's writer still holds the project; nothing changes then.
    pub fn close(self) -> Result<(), StoreError> {
        match Arc::try_unwrap(self.inner) {
            Ok(inner) => inner.close(),
            Err(inner) => {
                drop(inner);
                Err(StoreError::Refused(Refused::RunsOpen))
            }
        }
    }
}

impl ProjectInner {
    /// See [ProjectFile::create].
    fn create(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        let id = ProjectId(if options.deterministic { [0; 16] } else { random_id() });
        let tapes = RunTapes::Files(FilePieces::file(path));
        let mux = TapeMux::create(tapes, id.to_tape(), 0, &[], chain_options(options.cut), options.mux).map_err(StoreError::Mux)?;
        let project = Self::start(path, id, options, mux, ProjectModel::new(id))?;
        let create = CreateOwned {
            project: id,
            version: eventfull_core::crate_version().make_owned(),
        };
        project.call(CallOwned::Create(create))?;
        Ok(project)
    }

    /// See [ProjectFile::open].
    fn open(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        let (id, model) = read_model(path)?;
        let tapes = RunTapes::Files(FilePieces::file(path));
        let (mux, _) = TapeMux::resume(tapes, id.to_tape(), 0, chain_options(options.cut), options.mux).map_err(StoreError::Mux)?;
        Self::start(path, id, options, mux, model)
    }

    /// The project written by `mux`, with its entry tracks defined (again, after a resume: same numbers).
    fn start(path: &Path, id: ProjectId, options: ProjectOptions, mux: TapeMux<RunTapes>, model: ProjectModel) -> Result<Self, StoreError> {
        let clock = mux.define_clock(entry_clock()).map_err(StoreError::Mux)?;
        let project = mux.define_track(entry_track(clock, PROJECT_TRACK, [0; 32])).map_err(StoreError::Mux)?;
        let open = OpenId(if options.deterministic { 0 } else { crate::write::unique_nonce() });
        Ok(Self {
            path: path.to_path_buf(),
            id,
            open,
            records: mux.records(),
            mux,
            tracks: EntryTracks { clock, project },
            options,
            written: Mutex::new(Written { model, opened: false, wrote: false, facts: BTreeMap::new() }),
        })
    }

    /// The project's state as of every call made so far.
    pub(crate) fn state(&self) -> ProjectState {
        self.lock().model.state.clone()
    }

    /// Make `call`: applied to the project's state, then written as the next entry of its track. A refused call
    /// changes and writes nothing. The first call of an open writes the open's
    /// [Opened](eventfull_core::Call::Opened) entry before it.
    pub(crate) fn call(&self, call: CallOwned) -> Result<EntryRef, StoreError> {
        let mut w = self.lock();
        if !w.opened && !matches!(call, CallOwned::Create(_)) {
            let opened = OpenedOwned {
                machine: self.options.machine.clone(),
                version: eventfull_core::crate_version().make_owned(),
            };
            self.write(&mut w, CallOwned::Opened(opened))?;
            w.opened = true;
        }
        self.write(&mut w, call)
    }

    /// Apply `call` to the model and write its entry, under the model's lock.
    fn write(&self, w: &mut Written, call: CallOwned) -> Result<EntryRef, StoreError> {
        let wall = self.options.wall();
        let mut after = w.model.clone();
        let (at, inverse) = after.apply(wall, &call).map_err(StoreError::Project)?;
        let track = match at {
            EntryRef::Project(_) => self.tracks.project,
            EntryRef::Fact(f) => {
                if let Some(n) = w.facts.get(&f.run) {
                    *n
                } else {
                    let spec = entry_track(self.tracks.clock, FACTS_TRACK, f.run.to_tape().0);
                    let n = self.mux.define_track(spec).map_err(StoreError::Mux)?;
                    w.facts.insert(f.run, n);
                    n
                }
            }
        };
        let entry = EntryOwned { wall, actor: self.options.actor, open: self.open, call, inverse };
        self.records.send(entry_block(self.tracks.clock, track, &entry)?).map_err(StoreError::Mux)?;
        self.mux.flush().map_err(StoreError::Mux)?;
        w.model = after;
        w.wrote = true;
        Ok(at)
    }

    /// Close the project: every unit sent is placed and the piece closed. An open that wrote nothing leaves the
    /// file's bytes as they were.
    fn close(self) -> Result<(), StoreError> {
        let wrote = self.lock().wrote;
        drop(self.records);
        if wrote {
            self.mux.close().map_err(StoreError::Mux)?;
        } else {
            drop(self.mux);
        }
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Written> {
        self.written
            .held("a call that panicked writing an entry leaves the project's model in no state to trust")
    }
}

/// The chain options of a project file: every piece in the one file.
fn chain_options(cut: ww_tape::CutPolicy) -> ChainOptions {
    ChainOptions {
        tapes: PieceTapes::One,
        cut,
        ..ChainOptions::default()
    }
}

/// The clock of the entry tracks: wall nanoseconds since the Unix epoch.
fn entry_clock() -> ClockSpec<'static> {
    ClockSpec {
        key: ww_tape::clock_key(ww_tape::api_root_id("eventfull_store"), &[Segment::Name(ENTRY_CLOCK)], 1),
        rate: Magnitude::pow10(9).into(),
        resolution: Magnitude::pow10(-9).into(),
        origin: ClockOrigin::UnixEpoch,
        label: ENTRY_CLOCK,
    }
}

/// The entry track `name` of `owner` (all zeros: the project's own), on `clock`.
fn entry_track(clock: ClockNum, name: &'static str, owner: [u8; 32]) -> TrackSpec<'static> {
    TrackSpec {
        key: store_key(name),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::ShrinkWrap(TypeRef {
            bundle: RefVec::Slice { slice: &eventfull_core::API_HASH },
            krate: eventfull_core::crate_version(),
            path: ENTRY_PATH,
        }),
        label: name,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner,
    }
}

/// One record block holding `entry` on `track`.
fn entry_block(clock: ClockNum, track: TrackNum, entry: &EntryOwned) -> Result<Vec<u8>, StoreError> {
    let item = entry.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let mut buf = vec![0u8; ENTRY_BYTES_MAX];
    let mut b = BlockWriter::new(&mut buf, BlockKind::Records, BlockId::new(ww_tape::SessionTag::from_u32(0), 0), &[clock])?;
    match b.push(track, ClockTime::new(clock, entry.wall.0), &[&item]) {
        Ok(()) => {}
        Err(ww_tape::PushError::Full) => return Err(StoreError::Refused(Refused::TooMany)),
        Err(e) => return Err(push_error(e)),
    }
    let len = b.finish();
    buf.truncate(len);
    Ok(buf)
}

/// The project in the file at `path` and its model: the entries of the project track and of every run's facts track
/// applied in file order.
fn read_model(path: &Path) -> Result<(ProjectId, ProjectModel), StoreError> {
    let files = PieceFiles::new(vec![path.to_path_buf()], OpenFiles::new(crate::sources::OPEN_FILES_MAX));
    let r = ChainReader::open_as(files, ReadMode::Prefix, TrackOwner::Entries)?;
    let owner = r
        .piece_info(0)
        .and_then(crate::read::piece_owner)
        .ok_or(StoreError::Refused(Refused::NotAProject))?;
    let id = ProjectId::from_tape(&owner).ok_or(StoreError::Refused(Refused::NotAProject))?;
    r.described().entry_track(PROJECT_TRACK).ok_or(StoreError::Refused(Refused::NotAProject))?;
    let mut model = ProjectModel::new(id);
    let mut next: BTreeMap<u32, usize> = BTreeMap::new();
    for &track in r.entry_order() {
        let n = next.entry(track).or_insert(0);
        let (wall, bytes) = r.records(track).get(*n).ok_or(StoreError::Refused(Refused::NotAProject))?;
        *n += 1;
        let entry = EntryOwned::from_ww_bytes_owned(bytes).map_err(StoreError::Encode)?;
        model.apply(Tick(*wall), &entry.call).map_err(StoreError::Project)?;
    }
    Ok((id, model))
}

/// 16 random bytes.
fn random_id() -> [u8; 16] {
    let mut b = [0u8; 16];
    let (lo, hi) = b.split_at_mut(8);
    lo.copy_from_slice(&crate::write::unique_nonce().to_le_bytes());
    hi.copy_from_slice(&crate::write::unique_nonce().to_le_bytes());
    b
}

pub(crate) mod run;

#[cfg(test)]
mod tests;
