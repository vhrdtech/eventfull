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
//! The calls made through [ProjectFile::call], [ProjectFile::undo] and [ProjectFile::redo] pass the host's
//! [CallHook](hook::CallHook) first, which may adjust or veto them; the calls a run's writer makes itself don't.
//!
//! An open writes nothing by itself. Its first call writes an [Opened](eventfull_core::Call::Opened) entry first,
//! naming the machine and eventfull's version; an open that makes no call leaves the file's bytes as they were, except
//! that its close closes a last piece a stopped writer left unclosed, so the next open takes over no block of it.
//!
//! Each entry track's definition states the wire version of `eventfull_core`'s types its entries are of, this build's
//! once it writes: an open, a reader and a follower refuse a file holding them on a wire this build doesn't read
//! ([Refused::WireLine]), or stating none, before they take an entry of it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{
    Actor, CallOwned, CreateOwned, EDIT_PATHS_MAX, EntryOwned, EntryRef, KeptClock, KeptClocks, OpenId, OpenedOwned, ProjectId,
    ProjectModel, ProjectState, RunId, Touched,
};
use eventfull_time::{ClockKey, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{
    BlockId, BlockKind, BlockWriter, ChainOptions, ClockNum, ClockOrigin, ClockSpec, ClockTime, EventsDef, Items, Magnitude, PieceTapes,
    Segment, TrackKind, TrackNum, TrackRepeat, TrackSpec,
};
use ww_tape_mux::{MuxOptions, TapeMux};

use crate::attachments::AttachmentLimits;
use crate::beside::AfterError;
use crate::close_waits::OnRefused;
use crate::describe::{TrackOwner, store_key};
use crate::error::{Refused, StoreError, push_error};
use crate::files::{FileSystem, StoreFiles, away};
use crate::held_open::HeldOpen;
use crate::hidden::Hidden;
use crate::marks::Marks;
use crate::read::project_index::{self, ProjectIndex};
use crate::read::{ChainReader, ReadMode};
use crate::sink::{MemTapes, RunTapes};
use crate::sources::{OpenFiles, PieceFiles, PieceSources, open_files_over};
use crate::staged::Staging;
use crate::sync::{Mutex, RwLock};
use crate::write::WallClock;
pub(crate) use attachments::project_values;
pub use gather::{GatherOptions, Gathered, ProjectClosed};
pub use memory::{
    MEMORY_BYTES_DEFAULT, MEMORY_BYTES_MIN, MEMORY_CHUNK_BYTES_MAX, MEMORY_PIECE_BYTES_MAX, MemoryBound, MemoryHeld, MemoryKept, WhenFull,
};
pub use pieces::{PieceListed, TrimLeft, TrimUnopened, Trimmed};

/// Path of an entry in `eventfull_core`'s bundle: the item of the project track and of every facts track.
pub const ENTRY_PATH: &str = "Entry";
/// Name of the project track, its key's one segment under the store's root.
pub const PROJECT_TRACK: &str = "project";
/// Name of the facts tracks, one per run, told apart by their owner.
pub const FACTS_TRACK: &str = "facts";
/// Name of the clock of every entry track: wall nanoseconds since the Unix epoch.
pub const ENTRY_CLOCK: &str = "wall";
/// Bytes of the record block one entry goes in; an entry past it is refused.
/// A batch of user items (MRK-4) is the largest.
pub const ENTRY_BYTES_MAX: usize = 4 << 20;
/// Bytes of a record block around its one entry: heads and the clock, with room to spare.
const ENTRY_BLOCK_EXTRA_BYTES: usize = 256;
/// Bytes of an entry beside its call, what undoes it and its clocks, at most.
const ENTRY_HEAD_BYTES: usize = 256;
/// Bytes of one clock an entry keeps, at most.
const ENTRY_CLOCK_BYTES: usize = 96;
/// Tracks one put names at most.
pub const PUT_TRACKS_MAX: usize = 4096;
/// Why a prune is refused when the host's hook adjusts it: its head is written as asked, so the call can't change.
pub const PRUNE_ADJUSTED: &str = "a prune is made as asked or vetoed, never adjusted";

/// A size cut a long unattended recording may set in [ProjectOptions::cut]; none is set by default.
///
/// Past it the current piece is closed, so an open to write after a stopped writer replays about this much.
pub const PROJECT_CUT_BYTES_DEFAULT: exact_units::Bytes<u64> = exact_units::Bytes::new(64 << 20);

/// Bytes of the project's state its pieces carry at most by default ([ProjectOptions::state_bytes_max]).
///
/// 192 MiB are half a million paths of a small value each. A project that full takes 2 to 3 GiB of memory while open.
pub const STATE_BYTES_DEFAULT: exact_units::Bytes<u64> = exact_units::Bytes::new(192 << 20);

/// The most [ProjectOptions::state_bytes_max] may ask for: a lookup of the whole state reads and holds at most 1 GiB
/// ([STATE_READ_MAX](ww_tape::reader::STATE_READ_MAX)).
pub const STATE_BYTES_CEILING: exact_units::Bytes<u64> = exact_units::Bytes::new(480 << 20);

/// State entries a piece of a project lists at most by default ([ProjectOptions::index]): 4 Mi. The state takes at most
/// half of them, so a cut leaves room for as many again: each version of a path is one.
pub const STATE_ENTRIES_DEFAULT: exact_units::Count<exact_units::units::Entry, u64> = exact_units::Count::new(4 << 20);

/// How a project is opened and written.
#[derive(Debug, Clone)]
pub struct ProjectOptions {
    /// Who makes the calls of this open.
    pub actor: Actor,
    /// The machine's name, for the open's [Opened](eventfull_core::Call::Opened) entry.
    pub machine: String,
    /// Same calls, same bytes: the project id and the open id are 0, and every entry's wall time is [Self::wall]'s,
    /// 0 by [Self::deterministic].
    pub deterministic: bool,
    /// Where every entry's wall time comes from: the system's clock by default, 0 by [Self::deterministic]. A test or
    /// a host gives its own ([WallClock::Source]).
    pub wall: WallClock,
    /// The writing thread's queue and chores.
    pub mux: MuxOptions,
    /// When the project file's current piece is cut by size, chunk count or age: every run's tracks share its pieces.
    /// Off by default: a project file holds one piece, cut only at the index policy's state entries
    /// ([ww_tape::IndexPolicy::state_entries_max]) or when asked ([ProjectFile::cut]). A long unattended recording
    /// sets a size, as [PROJECT_CUT_BYTES_DEFAULT], so an open after a stopped writer replays the last piece alone.
    ///
    /// Each piece carries the project's state, which grows with its runs and tracks. In a file a piece is cut by its bytes only
    /// once it holds as much new data as it carries ([ww_tape::CutPolicy::carry_multiple], at least 1 there): cuts at most
    /// about double the file, however small the size. A piece may so grow past the size, and an open after a stopped
    /// writer reads that much.
    ///
    /// A project in memory ([ProjectFile::memory]) is cut so once it is spilled ([Store::spill](crate::Store::spill)).
    /// Until then [Self::memory_cut_bytes] and its [MemoryBound] say at how many bytes.
    pub cut: ww_tape::CutPolicy,
    /// The bytes a piece of a project in memory is cut at until it is spilled, in place of the bytes of [Self::cut]; at most
    /// those its [MemoryBound] says. None, the default: the bytes of [Self::cut] where set, else the bound's.
    ///
    /// Small pieces in memory, where a drop lets go of whole ones and summaries are read once a piece is cut, so need no small
    /// pieces in the file, each of which repeats every definition. A project on disk ignores it.
    pub memory_cut_bytes: Option<exact_units::Bytes<u64>>,
    /// When a close gathers what the next opening needs in a new piece, so that it reads few places of a long file.
    pub gather: GatherOptions,
    /// What each piece's index lists, and the most state entries a piece holds before the mux cuts it:
    /// [STATE_ENTRIES_DEFAULT] by default. Half of them is the most slots the project's state takes: past it a call that
    /// adds to the state is refused ([Refused::StateFull]).
    pub index: ww_tape::IndexPolicy,
    /// The most bytes the project's state takes, which each piece carries and the writer holds in memory:
    /// [STATE_BYTES_DEFAULT] by default, at most [STATE_BYTES_CEILING], and a quarter of a
    /// [MemoryBound]. Past it a call that adds to the state is refused ([Refused::StateFull]).
    pub state_bytes_max: exact_units::Bytes<u64>,
    /// What the project's files outlast.
    pub outlasts: Outlasts,
    /// How a project created is laid out: in one file by default. An open takes the layout it finds.
    pub layout: ProjectLayout,
    /// The label a project created in a folder ([ProjectLayout::Pieces]) names its first piece file with, in force
    /// until [ProjectFile::cut_labelled] sets another; None for none. An open takes the label of the newest piece
    /// file. A create in one file refuses one ([Refused::Layout]).
    pub label: Option<String>,
    /// The most attachments may take ([crate::attachments]).
    pub attachments: AttachmentLimits,
    /// The types the application takes at paths, for every edit of this open; none by default: every value goes.
    pub path_types: Arc<crate::RootTypes>,
    /// The [needs](crate::needs) the host understands, none by default: a project that has another is refused, one it
    /// references too ([NeedsRefused::Unknown](crate::NeedsRefused::Unknown)).
    pub needs_known: crate::KnownNeeds,
    /// Whether the store marks its reads, parses, waits, seals and openings for a trace: on by default, and recorded only
    /// while the process has a filter that selects them. Off for the project that holds the trace: reads of it would
    /// be marks in it.
    pub marks: Marks,
}

/// What the files of a project outlast ([ProjectOptions::outlasts], [RunOptions::outlasts](crate::RunOptions::outlasts)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outlasts {
    /// A power failure once closed, and a lost sector: a close waits for the disk twice, and a definition gets a
    /// second copy once 4 KiB of records follow it.
    #[default]
    PowerFailure,
    /// The end of the process: for a program that runs for a moment and writes little, such as a command's log.
    ///
    /// - A close leaves its bytes to the system. A power failure may take the newest seconds, in any order: the project
    ///   then reads up to the first hole, and an open to write refuses it when good blocks lie behind that hole,
    ///   changing nothing.
    /// - A definition gets its second copy once [COPY_FIRST_PROCESS] of records follow it.
    /// - A cut still waits for the disk, and so does [ProjectFile::sync].
    Process,
}

/// Bytes of records after which a definition gets its second copy in a project that [outlasts](Outlasts) the process
/// alone: 64 KiB. A run of a few lines never gets there; the log of a long one has its copies.
pub const COPY_FIRST_PROCESS: exact_units::Bytes<u64> = exact_units::Bytes::new(64 << 10);

impl Outlasts {
    /// `writer` with the closes and copies of a project that outlasts this.
    pub(crate) fn applied(self, writer: ww_tape::WriterOptions) -> ww_tape::WriterOptions {
        match self {
            Self::PowerFailure => writer,
            Self::Process => ww_tape::WriterOptions {
                close_sync: ww_tape::CloseSync::LeftToOs,
                near: ww_tape::NearPolicy { copy_first: COPY_FIRST_PROCESS, ..writer.near },
                ..writer
            },
        }
    }
}

/// How a project's pieces are kept on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectLayout {
    /// Every piece in the project's one file ([PieceTapes::One]).
    #[default]
    File,
    /// The project's path is a folder, each piece a file of its own in it, named after its seq and the label in force
    /// when it was cut ([ProjectFile::cut_labelled]). The caller removes the oldest ([ProjectFile::trim]); the store
    /// never removes a piece by itself.
    Pieces,
}

impl ProjectOptions {
    /// Options of `actor` on machine `machine`, not deterministic.
    pub fn new(actor: Actor, machine: impl Into<String>) -> Self {
        Self {
            actor,
            machine: machine.into(),
            deterministic: false,
            wall: WallClock::System,
            mux: MuxOptions::default(),
            cut: ww_tape::CutPolicy::default(),
            memory_cut_bytes: None,
            gather: GatherOptions::default(),
            index: ww_tape::IndexPolicy {
                state_entries_max: STATE_ENTRIES_DEFAULT,
                ..ww_tape::IndexPolicy::default()
            },
            state_bytes_max: STATE_BYTES_DEFAULT,
            outlasts: Outlasts::PowerFailure,
            layout: ProjectLayout::File,
            label: None,
            attachments: AttachmentLimits::default(),
            path_types: Arc::default(),
            needs_known: crate::KnownNeeds::default(),
            marks: Marks::On,
        }
    }

    /// Deterministic options: an actor of id 0, machine `"-"`.
    pub fn deterministic() -> Self {
        let actor = Actor { id: eventfull_core::ActorId(0), session: 0 };
        Self {
            deterministic: true,
            wall: WallClock::Fixed(0),
            ..Self::new(actor, "-")
        }
    }

    fn wall_now(&self) -> Tick {
        self.wall.now()
    }

    /// When a piece of a project file is cut: by its bytes never before it holds as much new data as it carries.
    pub(crate) fn file_cut(&self) -> ww_tape::CutPolicy {
        ww_tape::CutPolicy { carry_multiple: self.cut.carry_multiple.max(1), ..self.cut }
    }

    /// The chain options of the project's pieces on `tapes`.
    fn chain(&self, tapes: PieceTapes) -> ChainOptions {
        let mut chain = chain_options(tapes, self.file_cut(), self.index);
        chain.writer = self.outlasts.applied(chain.writer);
        chain
    }
}

/// The numbers the project file gives its entry tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EntryTracks {
    clock: ClockNum,
    project: TrackNum,
    /// The pruned tracks' heads ([crate::head]): defined with the project track, so a prune writes nothing before
    /// the hook says yes
    heads: TrackNum,
    /// The project's slots ([state])
    state: TrackNum,
}

impl EntryTracks {
    /// Define the entry tracks in `mux`: their numbers, the same again after a resume. The project track states `wire`
    /// ([ProjectModel::wire]).
    fn define(mux: &TapeMux<RunTapes>, wire: eventfull_core::WireVersion) -> Result<Self, StoreError> {
        let clock = mux.define_clock(entry_clock()).map_err(StoreError::Mux)?;
        let project = mux.define_track(project_track(clock, wire)).map_err(StoreError::Mux)?;
        let heads = mux.define_track(crate::head::heads_track(clock)).map_err(StoreError::Mux)?;
        let places = mux.define_clock(state::place_clock()).map_err(StoreError::Mux)?;
        let state = mux.define_track(state::state_track(places)).map_err(StoreError::Mux)?;
        Ok(Self { clock, project, heads, state })
    }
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
    /// An entry applied to the model failed to be written ([Refused::EntryUnwritten])
    unwritten: bool,
    /// In a project open to read, the state as of the store's last whole refresh: what [ProjectInner::state] gives
    /// while a refresh applies the entries it reads to the model one by one
    shown: Option<ProjectState>,
    /// The model's [ProjectInner::version] [Self::shown] was taken at
    shown_at: u64,
    /// The slots in the file, as this open wrote or found them; None in a project open to read
    slots: Option<state::SlotsWritten>,
    /// The wire version the project track states, raised by the first call of blobs and by the first clock of a run's
    /// own
    wire: eventfull_core::WireVersion,
    /// The blobs put in this open that no item named since: kept by a compact
    fresh: BTreeSet<eventfull_core::ContentHash>,
    /// What the next opening reads of the file
    tail: gather::Tail,
    /// Tracks of runs closed before this open that only their stream files define
    only_in_streams: stream_tracks::OnlyInStreams,
    /// The closed runs a gather of this open looked at for where their tracks end: not read for it again
    ends_looked: BTreeSet<eventfull_core::RunId>,
    /// The closed runs whose events tracks a gather looked at for scattered ones since the open ([together])
    together_looked: BTreeSet<eventfull_core::RunId>,
    /// What is known of the entries before the slots the model started from
    history: history::History,
}

/// An open project file, written by this process; see the [module docs](self). Its runs' writers share it.
pub struct ProjectFile {
    inner: Hidden<Arc<ProjectInner>>,
}

/// Where a project's pieces are kept.
pub(crate) enum Home {
    /// Its file, every piece in it.
    File(PathBuf),
    /// Its folder, a file per piece.
    Pieces(crate::live::FolderPieces),
    /// Memory tapes, a piece each, bounded; `full` is the ring's [memory::Ring::full_flag], read by each data write.
    Memory {
        bound: MemoryBound,
        ring: Box<Mutex<memory::Ring>>,
        full: Arc<std::sync::atomic::AtomicBool>,
        /// Held by a spill and by a compact: each moves the pieces, one at a time. Taken before the writer and the ring
        moving: Mutex<()>,
    },
}

/// What a project file's runs share with it: its writing thread, its entries and its model.
pub(crate) struct ProjectInner {
    pub(crate) home: Home,
    /// Where the project's files lie; the file system for one this process writes
    files: Arc<dyn StoreFiles>,
    id: ProjectId,
    options: ProjectOptions,
    open: OpenId,
    /// None once the project is closed
    mux: crate::sync::RwLock<Option<TapeMux<RunTapes>>>,
    /// [Self::mux] is None for want of room on the disk, not for a close ([Self::go_on_after_cut]); changed with it held
    waits_for_room: std::sync::atomic::AtomicBool,
    /// Open to read: another process writes the file, its entries come in through [Self::apply_followed]
    read_only: bool,
    /// The writers of runs written into the project in this open, for its close
    writers: Mutex<Vec<std::sync::Weak<crate::write::Shared>>>,
    /// How often each run was left in this open before all it was handed was in files ([Self::was_left])
    left: Mutex<BTreeMap<RunId, u64>>,
    /// None in a project open to read
    tracks: Option<EntryTracks>,
    written: Mutex<Written>,
    /// Held by who reads the entries before the slots ([history]), taken before the writer and the model
    reading_history: Mutex<()>,
    /// Entries applied since the open, read without the model's lock
    version: std::sync::atomic::AtomicU64,
    /// The tracks each of them touched, the newest ones ([touched])
    touched: Mutex<touched::TouchedLog>,
    /// Compacts made since the open ([compact])
    compacts: std::sync::atomic::AtomicU64,
    /// What the read of the file passed over: the open's, or a follower's as of its last refresh
    lost: Mutex<Arc<EntriesLost>>,
    /// The attachments being put in parts
    puts: attachments::OpenPuts,
    /// What the open's recoveries could not take back
    holes: std::sync::OnceLock<Vec<RunHole>>,
    /// The host's check of the calls made through the project
    hook: Mutex<Option<Arc<dyn hook::CallHook>>>,
    /// Who is told of the changes of paths
    pub(crate) path_watches: crate::paths::Watches,
    /// The runs' memory-only tracks: never written to the project's pieces
    memory_tracks: Mutex<memory_tracks::MemoryTracks>,
    /// The tracks with a folder of piece files each, whose keep rules let go of them; none of a memory project, whose ring has them
    own_files: Mutex<own_files::OwnFiles>,
    /// Lets go of what their rules let go of, and says how far they are in memory
    pub(crate) keeper: keep_beside::Keeper,
    /// Syncs their files
    pub(crate) syncer: Arc<crate::syncs::Syncer>,
    /// Deletes those pieces
    pub(crate) deleter: Arc<piece_deleter::Deleter>,
    /// The runs' describe items the mux holds for later pieces
    held_items: Mutex<held::HeldItems>,
    /// How the projects this one rests on or references are found; None resolves none
    resolver: Option<Arc<dyn Resolve>>,
    /// The newest piece as an open to write found it, see [ModelRead::newest]
    newest: Option<(u64, Option<Tick>)>,
    /// The tracks that bytes lost in the file may have held items of, as the open found them, and the numbers of all: the mux
    /// waits for the number of the next item of each. None where it knows every one
    unproven: Option<(ww_tape::Numbers, BTreeSet<TrackNum>)>,
    /// A resolution that failed while following the file, given to the open that read it first
    resolve_failed: Mutex<Failed>,
    /// The bound this memory project shares with others, asked after each chunk placed (CORE-188)
    pub(crate) shared_bound: crate::sync::RwLock<Option<Arc<shared_bound::SharedBound>>>,
}

/// How a project's model is given the models of the projects it rests on or references.
pub(crate) trait Resolve: Send + Sync + core::fmt::Debug {
    /// The model of `project`, which project `of` names, its reference recording `recorded`: None when it is not
    /// found and the open goes on without it.
    fn resolve(&self, of: ProjectId, project: ProjectId, recorded: &str) -> Result<Option<Arc<ProjectModel>>, StoreError>;

    /// A reader of `blob` from the projects resolved, which checks each part it gives; None when none holds it or no
    /// copy's first part is found.
    fn blob_reader(&self, blob: &eventfull_core::BlobRef) -> Option<crate::BlobReader>;
}

/// The base given to [ProjectFile::open_on] and [ProjectFile::create_on]; no other project is found.
#[derive(Debug)]
struct GivenBase(Arc<ProjectInner>);

impl core::fmt::Debug for ProjectInner {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ProjectInner").field("id", &self.id).finish_non_exhaustive()
    }
}

impl Resolve for GivenBase {
    fn resolve(&self, _: ProjectId, project: ProjectId, recorded: &str) -> Result<Option<Arc<ProjectModel>>, StoreError> {
        if project == self.0.id {
            return Ok(Some(self.0.with_model(|m| Arc::new(m.clone()))));
        }
        let missing = crate::references::ReferenceError::Missing { project, recorded: recorded.to_owned(), looked: Vec::new() };
        Err(StoreError::Reference(missing))
    }

    fn blob_reader(&self, blob: &eventfull_core::BlobRef) -> Option<crate::BlobReader> {
        self.0.blob_reader(blob).ok().flatten()
    }
}

/// Offer `model` the model of the project `call` makes it rest on or reference, before it is applied.
fn offer_needed(model: &mut ProjectModel, call: &CallOwned, resolver: Option<&dyn Resolve>) -> Result<(), StoreError> {
    match call {
        CallOwned::Create(CreateOwned { base: Some(b), .. }) => offer_project(model, *b, "", resolver),
        CallOwned::Reference(r) => offer_project(model, r.project, r.path.as_str(), resolver),
        _ => Ok(()),
    }
}

/// Offer `model` the model of `project`, recorded at `recorded`, as `resolver` finds it.
fn offer_project(model: &mut ProjectModel, project: ProjectId, recorded: &str, resolver: Option<&dyn Resolve>) -> Result<(), StoreError> {
    // a project offered as not found is looked for again: a reference relinked records where it is now; one referenced
    // anew, or at another path, may be another copy of it
    let same_place = recorded.is_empty() || model.state.references.get(&project).is_some_and(|r| r.path == recorded);
    if project == model.project || (model.referenced(project).is_some() && same_place) {
        return Ok(());
    }
    if let Some(r) = resolver {
        let found = r.resolve(model.project, project, recorded)?;
        model.offer(project, found);
    }
    Ok(())
}

/// The resolutions that failed while entries were read, by project: a later entry that resolves the project (a
/// reference relinked) makes good its failure.
pub(crate) type Failed = BTreeMap<ProjectId, StoreError>;

/// [offer_needed] as entries are read: a project not resolved is offered as not found and its failure noted.
pub(crate) fn offer_noted(model: &mut ProjectModel, call: &CallOwned, resolver: Option<&dyn Resolve>, failed: &mut Failed) {
    let named = match call {
        CallOwned::Create(CreateOwned { base: Some(p), .. }) | CallOwned::Reference(eventfull_core::ReferenceOwned { project: p, .. }) => {
            *p
        }
        _ => return,
    };
    match offer_needed(model, call, resolver) {
        Ok(()) => {
            failed.remove(&named);
        }
        Err(e) => {
            // the project goes on without it, its layers marked missing, until a later entry finds it
            model.offer(named, None);
            failed.insert(named, e);
        }
    }
}

/// [offer_noted] of the projects a model made of slots rests on and references, as the entries that made it did.
pub(crate) fn offer_slots(model: &mut ProjectModel, resolver: Option<&dyn Resolve>, failed: &mut Failed) {
    let base = model.base().map(|b| (b, String::new()));
    let refs: Vec<(ProjectId, String)> = model.state.references.iter().map(|(p, r)| (*p, r.path.clone())).collect();
    for (project, recorded) in base.into_iter().chain(refs) {
        match offer_project(model, project, &recorded, resolver) {
            Ok(()) => {}
            Err(e) => {
                model.offer(project, None);
                failed.insert(project, e);
            }
        }
    }
}

/// Refused when the model names a project it was offered no model of, with no resolver to find it: a base not given
/// is [Refused::Base], a reference [ReferenceError::Missing](crate::references::ReferenceError::Missing).
fn check_offered(model: &ProjectModel, given: Option<ProjectId>, resolver: bool) -> Result<(), StoreError> {
    if given.is_some() || !resolver {
        check_base(model.base(), given)?;
    }
    if resolver {
        return Ok(());
    }
    match model.state.references.iter().find(|(p, _)| !model.was_offered(**p)) {
        Some((project, r)) => Err(StoreError::Reference(crate::references::ReferenceError::Missing {
            project: *project,
            recorded: r.path.clone(),
            looked: Vec::new(),
        })),
        None => Ok(()),
    }
}

impl ProjectFile {
    /// Create a project at `path`, a file that must not exist: its definitions, its project track and the
    /// [Create](eventfull_core::Call::Create) entry.
    pub fn create(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        Ok(Self {
            inner: Arc::new(ProjectInner::create(path, options, None, None)?).into(),
        })
    }

    /// Create an overlay of `base` at `path` (CORE-159), a file that must not exist: as [ProjectFile::create], its
    /// [Create](eventfull_core::Create) naming `base`, whose runs, puts and items it shows under its own. Nothing of
    /// `base` is written.
    pub fn create_on(path: &Path, options: ProjectOptions, base: &Self) -> Result<Self, StoreError> {
        Ok(Self {
            inner: Arc::new(ProjectInner::create(path, options, Some(base.inner.id), Some(base.given()))?).into(),
        })
    }

    /// [ProjectFile::create] resting on `base` when given, the projects its calls name found by `resolver`.
    pub(crate) fn create_resolved(
        path: &Path,
        options: ProjectOptions,
        base: Option<ProjectId>,
        resolver: Arc<dyn Resolve>,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            inner: Arc::new(ProjectInner::create(path, options, base, Some(resolver))?).into(),
        })
    }

    /// A resolver that gives this project's model as a base.
    fn given(&self) -> Arc<dyn Resolve> {
        Arc::new(GivenBase(Arc::clone(&self.inner)))
    }

    /// Open the project at `path` to write: its entries read into its model, its last piece resumed after its last
    /// whole block. A run whose writer stopped without closing it is recovered then: the items its live log holds
    /// sealed, its [Recovered](eventfull_core::Call::Recovered) and [Closed](eventfull_core::Call::Closed) entries
    /// written. What a recovery could not take back stays a hole of that run ([ProjectFile::holes]); a run whose
    /// recovery fails is ended by its entries alone, and the open goes on. Refused while another writer holds the
    /// file.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the holes of an open are set twice.
    pub fn open(path: &Path, options: ProjectOptions) -> Result<Self, StoreError> {
        let _marked = options.marks.opening();
        Self::open_with(path, options, None, None)
    }

    /// Open the overlay at `path` on `base` to write (CORE-159), as [ProjectFile::open]: its model starts from
    /// `base`'s, then takes its own entries. Refused ([Refused::Base]) unless its file names `base`. Nothing of `base`
    /// is recovered or written.
    pub fn open_on(path: &Path, options: ProjectOptions, base: &Self) -> Result<Self, StoreError> {
        let _marked = options.marks.opening();
        Self::open_with(path, options, Some(base.inner.id), Some(base.given()))
    }

    /// [ProjectFile::open] on `base` when given, the projects it names found by `resolver`.
    pub(crate) fn open_resolved(
        path: &Path,
        options: ProjectOptions,
        base: Option<ProjectId>,
        resolver: Arc<dyn Resolve>,
    ) -> Result<Self, StoreError> {
        Self::open_with(path, options, base, Some(resolver))
    }

    /// [ProjectFile::open] on `base`, or on none, the projects it names found by `resolver`.
    fn open_with(
        path: &Path,
        options: ProjectOptions,
        base: Option<ProjectId>,
        resolver: Option<Arc<dyn Resolve>>,
    ) -> Result<Self, StoreError> {
        let _hushed = options.marks.hush();
        let inner = Arc::new(ProjectInner::open(path, options, base, resolver)?);
        // the runs of other projects are theirs: none of them is recovered or swept here
        let foreign = inner.foreign_runs();
        let own = |run: &RunId| !foreign.contains(run);
        let mut holes = resume::recover_unclosed(&inner, &foreign);
        if let Some(files) = inner.files_dir() {
            // a compact's entry written, its runs' stream files still there: the crash came before their removal
            let removed: Vec<RunId> = inner.state().runs.iter().filter(|(id, r)| r.removed && own(id)).map(|(id, _)| *id).collect();
            if let Some(first) = removed.first() {
                match compact::remove_stream_files(&files, &removed, |_| {}) {
                    Ok(gone) => holes.extend(gone.left),
                    Err(why) => holes.push(RunHole { run: *first, why }),
                }
            }
            // a prune whose entry is written but whose stream file is still there: the crash came before its removal
            for (run, state) in inner.state().runs.iter().filter(|(id, _)| own(id)) {
                for track in state.pruned.keys() {
                    for place in crate::stream_place::both(&files, *run, *track) {
                        if let Err(why) = place.remove() {
                            holes.push(RunHole { run: *run, why });
                        }
                    }
                }
            }
        }
        inner.holes.set(holes).expect("the holes of an open are set once, by the open");
        Ok(Self { inner: inner.into() })
    }

    /// The project at `path` of `files` open to read while another process may write it: no lock taken, nothing recovered or
    /// written, every call refused ([Refused::ReadOnly]). Its model starts empty: the entries come in, in file order,
    /// through [ProjectInner::apply_followed] as a follower reads them ([crate::follow]).
    pub(crate) fn reading(
        files: Arc<dyn StoreFiles>,
        path: &Path,
        options: ProjectOptions,
        resolver: Option<Arc<dyn Resolve>>,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            inner: Arc::new(ProjectInner::reading(files, path, options, resolver)?).into(),
        })
    }

    /// The project this one rests on, as its [Create](eventfull_core::Create) names it (CORE-159); None for a project of
    /// its own. In a project open to read, as of the entries read so far.
    pub fn base(&self) -> Option<ProjectId> {
        self.inner.with_model(ProjectModel::base)
    }

    /// The project whose file holds run `run`'s data: this one, or a project it rests on or references; None for a
    /// run the project's view doesn't hold.
    pub fn data_in(&self, run: RunId) -> Option<ProjectId> {
        self.inner.with_model(|m| m.data_in(run))
    }

    /// What the open's recoveries could not take back, by run: a stream file that doesn't read, logged items that
    /// don't go back in, a run ended by its entries alone. Empty for a project created in this process.
    pub fn holes(&self) -> &[RunHole] {
        self.inner.holes.get().map_or(&[], Vec::as_slice)
    }

    /// Create a project kept in memory, bounded by `bound`: no file, no lock, no stream files. Its pieces are cut at
    /// [ProjectOptions::cut] bytes or [MemoryBound]'s piece size, whichever is less, and its oldest pieces dropped once
    /// they hold more than the bound ([RunWriter::memory_held](crate::RunWriter::memory_held)). A run in it keeps no
    /// live log and places no checkpoint index blocks: what they recover after a crash goes with the process. A late
    /// item goes to the run's backfill run in the project, as in a file, and a series goes to the project's pieces
    /// whatever its rate. A reader
    /// in the process reads a run through [RunWriter::memory_chain](crate::RunWriter::memory_chain).
    pub fn memory(options: ProjectOptions, bound: MemoryBound) -> Result<Self, StoreError> {
        let id = ProjectId(if options.deterministic { [0; 16] } else { random_id() });
        Ok(Self {
            inner: Arc::new(ProjectInner::memory(options, bound, id)?).into(),
        })
    }

    /// [ProjectFile::memory] with the id `id`.
    pub(crate) fn memory_as(options: ProjectOptions, bound: MemoryBound, id: ProjectId) -> Result<Self, StoreError> {
        Ok(Self {
            inner: Arc::new(ProjectInner::memory(options, bound, id)?).into(),
        })
    }

    /// A memory project made from the bytes of a project file, its unclosed runs recovered as [ProjectFile::open] does,
    /// the projects it names found by `resolver`; see [Store::from_file_bytes](crate::Store::from_file_bytes).
    pub(crate) fn from_file_bytes(
        bytes: &[u8],
        options: ProjectOptions,
        bound: MemoryBound,
        resolver: Arc<dyn Resolve>,
    ) -> Result<Self, StoreError> {
        let inner = Arc::new(ProjectInner::from_file_bytes(bytes, options, bound, resolver)?);
        let holes = resume::recover_unclosed(&inner, &inner.foreign_runs());
        inner.holes.set(holes).expect("the holes of an open are set once, by the open");
        Ok(Self { inner: inner.into() })
    }

    /// What the read of the file passed over: blocks that didn't read, and entries not applied after them. As of the
    /// open; of a project open to read ([Store::open_read](crate::Store::open_read)), as of the last refresh, the same
    /// an open to write would say then. Empty for a project created in this process.
    pub fn lost(&self) -> Arc<EntriesLost> {
        Arc::clone(&self.inner.lost.held("no panic holds what the read passed over"))
    }

    /// The id of the project whose file is at `path`, read from the file's start alone: its first piece's head
    /// and at most [HEAD_BYTES_MAX] bytes after it, no lock taken, nothing written. The first piece's head names the
    /// project; the wire its project track's definition states is checked first, so a file this build doesn't read is refused as an open refuses it. A file
    /// whose writer has put its head and not yet its definitions reads as that project. The cheap lookup a catalogue makes, where
    /// [Store::open_read](crate::Store::open_read) reads every entry and run of the file.
    ///
    /// # Errors
    ///
    /// [Refused::OtherFormat] for a file whose first block is of another ww_tape format, [Refused::NotAProject] for a
    /// file whose first block names no project, [Refused::PieceHeadAboveMax] for one whose first block says it is longer
    /// than any, [Refused::WireLine] for a file holding
    /// `eventfull_core`'s types on a wire this build doesn't read, or stating none, and the I/O error of a file that doesn't open.
    pub fn read_id(path: &Path) -> Result<ProjectId, StoreError> {
        file_project(path)
    }

    /// [Self::read_id] of the project at `path` of `files`.
    pub(crate) fn read_id_in(files: &dyn StoreFiles, path: &Path) -> Result<ProjectId, StoreError> {
        file_project_in(files, path)
    }

    /// The project's file; None for a memory project.
    pub fn path(&self) -> Option<&Path> {
        self.inner.path()
    }

    /// The project's id.
    pub fn id(&self) -> ProjectId {
        self.inner.id
    }

    /// The project's state as of every call made so far.
    pub fn state(&self) -> ProjectState {
        self.inner.state()
    }

    /// What `f` makes of the state that [Self::state] says, read in place: no copy of it. `f` holds up every writer of the
    /// project and must not call the project or its runs.
    pub fn with_state<R>(&self, f: impl FnOnce(&ProjectState) -> R) -> R {
        self.inner.with_state(f)
    }

    /// The bound of the runs' memory-only tracks ([SeriesChain::Memory](crate::SeriesChain::Memory)), all of them
    /// together: [MEMORY_TRACKS_BYTES_DEFAULT] until set.
    pub fn memory_tracks_bound(&self) -> MemoryBound {
        self.inner.memory_tracks().bound()
    }

    /// Bound the runs' memory-only tracks by `bound` from now on: past it the oldest finished pieces of any of them are
    /// dropped, at once and at each later write, and their tracks read from their first piece held. A track whose
    /// every piece was dropped is listed by its run no more. Refused below [MEMORY_BYTES_MIN].
    pub fn set_memory_tracks_bound(&self, bound: MemoryBound) -> Result<(), StoreError> {
        self.inner.memory_tracks().set_bound(bound)
    }

    /// What the runs' memory-only tracks hold now, all of them, and what their bound dropped since the open.
    pub fn memory_tracks_held(&self) -> Result<MemoryHeld, StoreError> {
        self.inner.memory_tracks().held()
    }

    /// The stretches of memory-only track `track` of run `run` its bound dropped since the open, in order, apart, each
    /// with the bound and when; empty for a track that is not one. No entry records them: the track is the process's.
    pub fn memory_track_evicted(&self, run: RunId, track: eventfull_core::TrackId) -> Vec<eventfull_core::Eviction> {
        self.inner.memory_tracks().evicted((run, track)).to_vec()
    }

    /// What memory-only track `track` of run `run` holds now and what the bound dropped of it; None for a track that
    /// is not one.
    pub fn memory_track_held(&self, run: RunId, track: eventfull_core::TrackId) -> Option<Result<MemoryHeld, StoreError>> {
        self.inner.memory_tracks().track_held((run, track))
    }

    /// The state of the project file at `path` as its entries say, read without opening it to write: no lock taken,
    /// nothing recovered. A file being written reads as far as its whole blocks go. Its own entries only: nothing of
    /// a project it rests on or references. It is not refused for its [needs](crate::needs), which are in the state.
    pub fn read_state(path: &Path) -> Result<ProjectState, StoreError> {
        read_model(&FileSystem::shared(), path, None, ReadFor::State)?
            .map(|read| read.model.state)
            .ok_or(StoreError::Refused(Refused::NotAProject))
    }

    /// Make `call`: checked by the project's [CallHook](hook::CallHook), applied to the project's state, then written as the next
    /// entry of its track. A refused or vetoed call changes and writes nothing. The first call of an open writes the
    /// open's [Opened](eventfull_core::Call::Opened) entry before it.
    pub fn call(&self, call: CallOwned) -> Result<EntryRef, StoreError> {
        self.call_as(self.inner.options.actor, call)
    }

    /// [ProjectFile::call] made by `actor` instead of the open's: a widget's edits under its own actor, an agent's
    /// through the host that writes the project. Its entry names `actor`, and so do the hook and the undo stack.
    pub fn call_as(&self, actor: Actor, call: CallOwned) -> Result<EntryRef, StoreError> {
        self.inner.history_before(&call)?;
        self.inner.call_checked(actor, |_| Ok(call))
    }

    /// [ProjectFile::call] made by `actor`, the open's when none, once `refuse` lets it: asked with the project's writer
    /// held, so nothing is written between its answer and the call. The entry keeps the clocks that the call names, which
    /// `names` tells.
    pub(crate) fn call_unless(
        &self,
        actor: Option<Actor>,
        call: CallOwned,
        names: Option<&crate::ClockNames>,
        refuse: impl FnOnce(&CallOwned) -> Result<(), StoreError>,
    ) -> Result<EntryRef, StoreError> {
        let actor = actor.unwrap_or(self.inner.options.actor);
        self.inner.history_before(&call)?;
        self.inner.call_picked(actor, names, |_, _| refuse(&call).map(|()| call))?
    }

    /// The call `make` makes from the project's model as it is, made by `actor` as [ProjectFile::call_as] makes it,
    /// with no other call between: an edit checked against the version of the item it changes, or one whose new item
    /// takes the id of its own entry. `make` is given the entry the call becomes on the project track, after the
    /// open's [Opened](eventfull_core::Call::Opened) entry when that is still to be written. A call that puts no item
    /// under an id of that entry may become a later one: the entries of the attachments copied for it go first.
    pub fn call_made_as<E>(
        &self,
        actor: Actor,
        make: impl FnOnce(&ProjectModel, EntryRef) -> Result<CallOwned, E>,
    ) -> Result<EntryRef, CallMadeError<E>> {
        self.call_made_keeping(actor, None, make)
    }

    /// [Self::call_made_as] of an entry that keeps the clocks the call names, which `names` tells.
    pub(crate) fn call_made_keeping<E>(
        &self,
        actor: Actor,
        names: Option<&crate::ClockNames>,
        make: impl FnOnce(&ProjectModel, EntryRef) -> Result<CallOwned, E>,
    ) -> Result<EntryRef, CallMadeError<E>> {
        let made = self.inner.call_picked(actor, names, make).map_err(CallMadeError::Store)?;
        made.map_err(CallMadeError::Maker)
    }

    /// Undo this open's actor's newest edit in force, on whichever track it is ([ProjectModel::undo_next]), through
    /// the hook as [ProjectFile::call]. Refused when it has none ([Refused::NothingToUndo]), or where a later entry
    /// in force changed what the edit changed ([Refusal::ChangedSince](eventfull_core::Refusal::ChangedSince)).
    pub fn undo(&self) -> Result<EntryRef, StoreError> {
        self.undo_as(self.inner.options.actor)
    }

    /// [ProjectFile::undo] of `actor`'s newest edit, made by `actor`.
    pub fn undo_as(&self, actor: Actor) -> Result<EntryRef, StoreError> {
        // the entries before the slots of the open are read first when none held is to undo
        self.inner.history_unless(|m| m.undo_next(actor.id))?;
        self.inner.call_checked(actor, |m| m.undo_next(actor.id).ok_or(Refused::NothingToUndo))
    }

    /// Redo this open's actor's newest undo in force since its last edit ([ProjectModel::redo_next]), through the
    /// hook as [ProjectFile::call]. Refused when it has none ([Refused::NothingToRedo]).
    pub fn redo(&self) -> Result<EntryRef, StoreError> {
        self.redo_as(self.inner.options.actor)
    }

    /// [ProjectFile::redo] of `actor`'s newest undo, made by `actor`.
    pub fn redo_as(&self, actor: Actor) -> Result<EntryRef, StoreError> {
        self.inner.history_unless(|m| m.redo_next(actor.id))?;
        self.inner.call_checked(actor, |m| m.redo_next(actor.id).ok_or(Refused::NothingToRedo))
    }

    /// The undo [ProjectFile::undo] would make now, naming the edit it takes back; none when there is none.
    pub fn undo_next(&self) -> Option<CallOwned> {
        self.undo_next_of(self.inner.options.actor)
    }

    /// The undo [ProjectFile::undo_as] would make now for `actor`.
    pub fn undo_next_of(&self, actor: Actor) -> Option<CallOwned> {
        self.inner.ask_history(|m| m.undo_next(actor.id))
    }

    /// The redo [ProjectFile::redo] would make now, naming the undo it takes back; none when there is none.
    pub fn redo_next(&self) -> Option<CallOwned> {
        self.redo_next_of(self.inner.options.actor)
    }

    /// The redo [ProjectFile::redo_as] would make now for `actor`.
    pub fn redo_next_of(&self, actor: Actor) -> Option<CallOwned> {
        self.inner.ask_history(|m| m.redo_next(actor.id))
    }

    /// The actor who made entry `at` ([ProjectModel::actor_of]).
    pub fn actor_of(&self, at: EntryRef) -> Option<eventfull_core::ActorId> {
        self.inner.ask_entry(at, |m| m.actor_of(at))
    }

    /// The wall time entry `at` was written at, Unix nanoseconds ([ENTRY_CLOCK]); none for an entry the project doesn't
    /// hold ([ProjectModel::wall_of]).
    pub fn wall_of(&self, at: EntryRef) -> Option<Tick> {
        self.inner.ask_entry(at, |m| m.wall_of(at))
    }

    /// The entry in force that took user item `id` away, which a revert takes back ([ProjectModel::item_gone_by]).
    pub fn item_gone_by(&self, id: EntryRef) -> Option<EntryRef> {
        self.inner.lock().model.item_gone_by(id)
    }

    /// The call entry `at` made; none for an entry the project doesn't hold.
    pub fn call_of(&self, at: EntryRef) -> Option<CallOwned> {
        self.inner.ask_entry(at, |m| m.call_of(at).cloned())
    }

    /// The version of user item `id`: the entry in force that last put it ([ProjectModel::item_version]). An edit
    /// read at another version is stale.
    pub fn item_version(&self, id: EntryRef) -> Option<EntryRef> {
        self.inner.lock().model.item_version(id)
    }

    /// Every user item with its version ([ProjectFile::item_version]), by id.
    pub fn user_items(&self) -> Vec<(eventfull_core::UserItemOwned, EntryRef)> {
        let w = self.inner.lock();
        let items = w.model.state.items.values();
        items.filter_map(|i| Some((i.clone(), w.model.item_version(i.id)?))).collect()
    }

    /// How many entries this open applied: it changes with every call, so a view reads the items again only then.
    pub fn version(&self) -> u64 {
        self.inner.version()
    }

    /// Set the host's check of the calls made through the project, or take it away with none.
    pub fn set_hook(&self, hook: Option<Arc<dyn hook::CallHook>>) {
        *self.inner.hook.held("no panic holds the project's hook") = hook;
    }

    /// End the piece being written now: every unit sent before is placed, and the piece gets its index and summary
    /// trees. The runs written go on in the next piece. A reader of the file then reads what was written as it
    /// reads a closed file; before, the piece being written reads by its blocks alone.
    ///
    /// Undo and redo stay as they were, in a project in one file and in one in memory that never dropped a piece and keeps
    /// them all, as after a spill. In a folder of pieces, and in memory where old pieces are dropped, entries can be gone:
    /// there no entry before the cut is undone while this open lasts. [Self::end_undo] ends undo on purpose.
    ///
    /// # Errors
    ///
    /// A disk too full for the cut among them. A project in one file, or spilled to one, then goes on writing in it. It takes no
    /// more writes until it is opened again where a run is being written, where the next piece was begun and its first entry
    /// found no room, and, in a project never in memory, where the head of the next piece found none.
    pub fn cut(&self) -> Result<(), StoreError> {
        self.inner.cut_and_go_on()
    }

    /// End undo: no entry made so far is undone, redone or reverted while this open lasts, and nothing is written. Later
    /// entries are undone as ever.
    ///
    /// A compact after it gives back the bytes that only an undo needed, those of deleted attachments
    /// ([Store::put_attachment](crate::Store::put_attachment)). The next open reads the entries again and offers the steps that
    /// miss nothing. Refused in a project open to read, and once it is closed.
    pub fn end_undo(&self) -> Result<(), StoreError> {
        self.inner.end_undo()
    }

    /// Wait until every unit sent so far is placed in the file: a reader in another process
    /// ([Store::open_read](crate::Store::open_read)) can read it then. Refused once the project is closed.
    pub fn flush(&self) -> Result<(), StoreError> {
        self.inner.mux()?.flush().map_err(StoreError::Mux)?;
        // what the flush placed may fill pieces past a memory project's bound
        self.inner.trim_memory()?;
        self.inner.place_puts()
    }

    /// [Self::flush], then wait until the disk holds it, whatever the project [outlasts](Outlasts): what a power
    /// failure must not take.
    pub fn sync(&self) -> Result<(), StoreError> {
        self.inner.mux()?.sync().map_err(StoreError::Mux)
    }

    /// The runs the project holds, those of a base it rests on included: what an application counts to begin its next
    /// project. Copies nothing, unlike [Self::state].
    pub fn runs_len(&self) -> usize {
        self.inner.with_model(|m| m.state.runs.len())
    }

    /// Whether the same calls write the same bytes ([ProjectOptions::deterministic]).
    pub(crate) fn is_deterministic(&self) -> bool {
        self.inner.options.deterministic
    }

    /// What the project's runs share with it.
    pub(crate) fn inner(&self) -> &Arc<ProjectInner> {
        &self.inner
    }

    /// Close the project: every run still written is ended, every unit sent placed and the piece closed. A run
    /// whose writer is still held is closed, or aborted when a handle of one of its tracks is out; its writer and
    /// every other handle of the project refuse their next call ([Refused::ProjectClosed]). An open that wrote nothing
    /// leaves the file's bytes as they were, except a last piece a stopped writer left unclosed, which it closes.
    ///
    /// A gather at the close ([ProjectOptions::gather]) that fails fails no close; [Self::close_told] tells of it.
    ///
    /// Where the disk refuses what runs have in memory only, the error is [StoreError::CloseWaits] and the project stays open: call
    /// again once there is room ([RunWriter::close](crate::RunWriter::close)), or give the data up
    /// ([Self::close_losing_unwritten]). So it does where a run with such data can't be closed for another reason, which the error is.
    pub fn close(&self) -> Result<(), StoreError> {
        self.close_told().map(drop)
    }

    /// [Self::close], telling what the gather at the close did.
    pub fn close_told(&self) -> Result<ProjectClosed, StoreError> {
        let _hushed = self.inner.marks().hush();
        self.inner.close_told(OnRefused::Wait)
    }

    /// [Self::close_told], and data that the disk refuses is lost for good, named as holes
    /// ([RunWriter::close_losing_unwritten](crate::RunWriter::close_losing_unwritten)).
    pub fn close_losing_unwritten(&self) -> Result<ProjectClosed, StoreError> {
        let _hushed = self.inner.marks().hush();
        self.inner.close_told(OnRefused::Lose)
    }

    /// What closes that the disk refused have left to write now, of every run; None where no close waits.
    pub fn close_waits(&self) -> Option<crate::CloseWaits> {
        self.inner.close_waits()
    }
}

impl ProjectInner {
    /// See [ProjectFile::create] and [ProjectFile::create_on].
    fn create(
        path: &Path,
        options: ProjectOptions,
        base: Option<ProjectId>,
        resolver: Option<Arc<dyn Resolve>>,
    ) -> Result<Self, StoreError> {
        // a project resting on another is told from it by its id: a deterministic one takes the next
        let mut fixed = base.map_or([0; 16], |b| b.0);
        if base.is_some() {
            fixed[0] = fixed[0].wrapping_add(1);
        }
        let id = ProjectId(if options.deterministic { fixed } else { random_id() });
        if let Some(b) = base
            && b == id
        {
            return Err(StoreError::Refused(Refused::Base { named: Some(b), given: Some(b) }));
        }
        let model = ProjectModel::new(id);
        let (home, tapes, each) = match options.layout {
            ProjectLayout::File if options.label.is_some() => {
                return Err(StoreError::Refused(Refused::Layout { what: "a first piece's label" }));
            }
            ProjectLayout::File => (Home::File(path.to_path_buf()), RunTapes::file(path, options.marks), PieceTapes::One),
            ProjectLayout::Pieces => {
                let mut tapes = RunTapes::folder(path, None, options.marks);
                // checked before the folder is made: a label refused leaves nothing behind
                tapes.set_label(options.label.as_deref()).map_err(crate::error::fs_err)?;
                // a folder of its own: one there already, empty or not, may be another's
                std::fs::create_dir(path).map_err(crate::error::io("make the project's folder", path))?;
                (
                    Home::Pieces(crate::live::FolderPieces::new(FileSystem::shared(), path.to_path_buf(), options.marks)),
                    tapes,
                    PieceTapes::Each,
                )
            }
        };
        let mux = TapeMux::create(tapes, id.to_tape(), 0, &[], options.chain(each), options.mux).map_err(StoreError::Mux)?;
        let mut project = Self::start(home, id, options, mux, (model, state::Known::default(), None))?;
        project.resolver = resolver;
        let create = CreateOwned {
            project: id,
            version: eventfull_core::crate_version().make_owned(),
            base,
        };
        project.call(CallOwned::Create(create))?;
        Ok(project)
    }

    /// See [ProjectFile::memory].
    fn memory(options: ProjectOptions, bound: MemoryBound, id: ProjectId) -> Result<Self, StoreError> {
        if bound.bytes_max < MEMORY_BYTES_MIN {
            return Err(StoreError::Refused(Refused::MemoryBoundTooSmall { bytes_max: bound.bytes_max }));
        }
        let tapes = MemTapes::new(ww_tape::sink::MemPieces::default(), options.marks);
        let chain = memory_chain_options(&options, bound);
        let mux = TapeMux::create(RunTapes::Memory(tapes.clone()), id.to_tape(), 0, &[], chain, options.mux).map_err(StoreError::Mux)?;
        let ring = memory::Ring::new(tapes, bound);
        let home = Home::Memory {
            bound,
            full: ring.full_flag(),
            ring: Box::new(Mutex::new(options.marks.lock("project.ring"), ring)),
            moving: Mutex::new(options.marks.lock("project.moving"), ()),
        };
        let project = Self::start(home, id, options, mux, (ProjectModel::new(id), state::Known::default(), None))?;
        let create = CreateOwned {
            project: id,
            version: eventfull_core::crate_version().make_owned(),
            base: None,
        };
        project.call(CallOwned::Create(create))?;
        Ok(project)
    }

    /// See [ProjectFile::open] and [ProjectFile::open_on].
    fn open(path: &Path, options: ProjectOptions, base: Option<ProjectId>, resolver: Option<Arc<dyn Resolve>>) -> Result<Self, StoreError> {
        // the first piece's head never changes once written: read before the lock, the entries after it
        let id = file_project(path)?;
        let staging = Staging::new(options.marks);
        let project = Self::open_staged(path, (id, options), (base, resolver), &staging)?;
        // a compact killed before its rename left its part file, the project as it was
        compact::remove_part(path)?;
        staging.settle().map_err(crate::error::fs_err)?;
        Ok(project)
    }

    /// [Self::open] of project `id`, what it changes in the files held in `staging`: refused, it changed nothing.
    fn open_staged(
        path: &Path,
        (id, options): (ProjectId, ProjectOptions),
        (base, resolver): (Option<ProjectId>, Option<Arc<dyn Resolve>>),
        staging: &Staging,
    ) -> Result<Self, StoreError> {
        let held = HeldOpen::new(&newest_piece_file(&FileSystem, path)?, options.marks);
        let each = if path.is_dir() { PieceTapes::Each } else { PieceTapes::One };
        let tapes = || -> Result<RunTapes, StoreError> {
            let tapes = match each {
                PieceTapes::Each => RunTapes::folder(path, last_label(path)?, options.marks),
                PieceTapes::One => RunTapes::file(path, options.marks),
            };
            Ok(tapes.staged(staging))
        };
        let resume = |tapes| TapeMux::resume(tapes, id.to_tape(), 0, options.chain(each), options.mux).map_err(StoreError::Mux);
        let open_newest = |files: &Arc<dyn StoreFiles>| {
            OpenFiles::marking(Arc::clone(files), std::num::NonZeroUsize::MIN, options.marks).get(&newest_piece_file(&**files, path)?)
        };
        let (mut mux, mut resumed) = resume(tapes()?.held(held.clone()))?;
        // behind it lies what this open placed, which proves nothing of what was lost
        let mut kept = u64::MAX;
        let is_file = matches!(each, PieceTapes::One);
        if is_file && !resumed.lost_ends.is_empty() && lost_places::ends_before(&resumed, &*open_newest(&staging.files())?)? {
            // the index that led a reader past the lost end went with the torn one: an end placed now leads it there. Not in a
            // folder: that end names the lost bytes, so no later piece would hold the state alone, and the older ones may be gone
            kept = resumed.kept_bytes;
            torn_piece::hold_definitions(&mux, &resumed, None, &*open_newest(&staging.files())?);
            mux.close().map_err(StoreError::Mux)?;
            let before = resumed;
            (mux, resumed) = resume(tapes()?)?;
            lost_places::take_losses(&mut resumed, before);
        }
        // a file the resume changes is read anew as it would be, the bytes held let go
        let held = held.take().filter(|_| !staging.is_changed());
        let is_end_lost = resumed.lost_close.is_some() || !resumed.lost_ends.is_empty();
        let files = if staging.is_changed() || is_end_lost {
            staging.files()
        } else {
            FileSystem::shared()
        };
        let open = held.as_ref().map_or_else(
            || OpenFiles::marking(Arc::clone(&files), crate::sources::OPEN_FILES_MAX, options.marks),
            |h| Arc::clone(&h.open),
        );
        if torn_piece::is_torn(&resumed) {
            // before anything is written
            torn_piece::hold_definitions(&mux, &resumed, None, &*open.get(&newest_piece_file(&*files, path)?)?);
        }
        let mut read = whole(read_entries(path, base, resolver.as_deref(), ReadFor::Writing, &open)?)?;
        drop(held);
        if is_end_lost && let Some(known) = read.as_mut().and_then(|r| r.known.as_mut()) {
            // a reader finds the slots before a lost end by a scan, the mux doesn't: a cut would carry none of them
            known.behind = true;
        }
        let is_behind = read.as_ref().and_then(|r| r.known.as_ref()).is_some_and(|k| k.behind);
        if is_behind && matches!(each, PieceTapes::Each) && torn_piece::may_lack_slots(&resumed) {
            // the slots a cut put first are torn, and damage in the piece before keeps the mux from putting them again: it
            // refuses every write. A close ends the piece without them, and the next write puts all
            mux.close().map_err(StoreError::Mux)?;
            (mux, resumed) = resume(tapes()?)?;
        }
        let files = if staging.is_changed() { staging.files() } else { files };
        if let Some(read) = &mut read {
            lost_places::pass_over(read, (&resumed, kept), &*open_newest(&files)?)?;
        }
        let home = home_at(&files, path, options.marks);
        let Some(read) = read else {
            // torn before its first entry was whole: the project was never made, its create is made now
            let mut project = Self::start(home, id, options, mux, (ProjectModel::new(id), state::Known::default(), None))?;
            project.resolver = resolver;
            project.call(CallOwned::Create(CreateOwned {
                project: id,
                version: eventfull_core::crate_version().make_owned(),
                base,
            }))?;
            return Ok(project);
        };
        let mut project = Self::opened(home, id, options, mux, read, (base, resolver))?;
        let is_piece_hurt = (resumed.lost_close.is_some() || !resumed.lost_ends.is_empty()) && matches!(each, PieceTapes::Each);
        if !resumed.items_unproven.is_empty() {
            project.unproven = Some((resumed.numbers, resumed.items_unproven.into_iter().collect()));
        }
        if is_piece_hurt {
            // the piece's next close names the bytes lost with an end, those of an end lost before among them, and no reader of it
            // may take its slots for whole then: the next piece holds them all, on the disk before anything else is done
            project.cut(|_| Ok(()))?;
            project.mux()?.sync().map_err(StoreError::Mux)?;
        }
        Ok(project)
    }

    /// Whether bytes lost in the project file, as its open found it, may have held items of track `track` of run `run`.
    fn is_unproven(&self, run: RunId, track: eventfull_core::TrackId) -> bool {
        self.unproven.as_ref().is_some_and(|(numbers, unproven)| {
            let number = numbers.track(ww_tape::TrackId::new(track.0), run.to_tape().0);
            number.is_some_and(|n| unproven.contains(&n))
        })
    }

    /// The project at `home` written on by `mux` from what an open to write `read` of it, on `base` when given, the
    /// projects it names found by `resolver`.
    fn opened(
        home: Home,
        id: ProjectId,
        options: ProjectOptions,
        mux: TapeMux<RunTapes>,
        read: ModelRead,
        (base, resolver): (Option<ProjectId>, Option<Arc<dyn Resolve>>),
    ) -> Result<Self, StoreError> {
        let ModelRead {
            project: read,
            model,
            lost,
            known,
            newest,
            hole,
            wire,
            gain,
            only_in_streams,
        } = read;
        if read != id {
            return Err(StoreError::Refused(Refused::NotAProject));
        }
        if let Some(offset) = hole {
            return Err(StoreError::Refused(Refused::Hole { offset }));
        }
        options.needs_known.check_model(id, &model)?;
        check_offered(&model, base, resolver.is_some())?;
        let mut project = Self::start(home, id, options, mux, (model, known.unwrap_or_default(), wire))?;
        {
            let mut w = project.lock();
            w.tail = gain.map_or_else(Default::default, |g| g.tail);
            w.only_in_streams = only_in_streams;
        }
        project.lost = Mutex::new(project.options.marks.lock("project.lost"), Arc::new(lost));
        project.newest = newest;
        project.resolver = resolver;
        Ok(project)
    }

    /// See [ProjectFile::reading].
    fn reading(
        files: Arc<dyn StoreFiles>,
        path: &Path,
        options: ProjectOptions,
        resolver: Option<Arc<dyn Resolve>>,
    ) -> Result<Self, StoreError> {
        let id = file_project_in(&*files, path)?;
        let model = ProjectModel::new(id);
        let open = OpenId(if options.deterministic { 0 } else { crate::write::unique_nonce() });
        let wall = options.wall.clone();
        let marks = options.marks;
        Ok(Self {
            home: home_at(&files, path, marks),
            files,
            id,
            open,
            read_only: true,
            mux: RwLock::new(marks.lock("project.mux"), None),
            waits_for_room: std::sync::atomic::AtomicBool::new(false),
            writers: Mutex::new(marks.lock("project.writers"), Vec::new()),
            left: Mutex::new(marks.lock("project.left"), BTreeMap::new()),
            tracks: None,
            options,
            written: Mutex::new(
                marks.lock("project.written"),
                Written {
                    shown: Some(model.state.clone()),
                    model,
                    opened: false,
                    wrote: false,
                    facts: BTreeMap::new(),
                    unwritten: false,
                    shown_at: 0,
                    slots: None,
                    wire: eventfull_core::VERSION,
                    fresh: BTreeSet::new(),
                    tail: gather::Tail::default(),
                    only_in_streams: stream_tracks::OnlyInStreams::new(),
                    ends_looked: BTreeSet::new(),
                    together_looked: BTreeSet::new(),
                    history: history::History::default(),
                },
            ),
            reading_history: Mutex::new(marks.lock("project.reading_history"), ()),
            version: std::sync::atomic::AtomicU64::new(0),
            touched: Mutex::new(marks.lock("project.touched"), touched::TouchedLog::default()),
            compacts: std::sync::atomic::AtomicU64::new(0),
            lost: Mutex::new(marks.lock("project.lost"), Default::default()),
            holes: std::sync::OnceLock::from(Vec::new()),
            hook: Mutex::new(marks.lock("project.hook"), None),
            path_watches: crate::paths::Watches::new(marks),
            own_files: Mutex::new(marks.lock("project.own_files"), own_files::OwnFiles::new()),
            keeper: keep_beside::Keeper::new("eventfull-keep", AfterError::GoOn, marks),
            syncer: Arc::new(crate::syncs::Syncer::new("eventfull-sync", AfterError::StopLane, marks)),
            deleter: Arc::new(piece_deleter::Deleter::new(marks)),
            memory_tracks: Mutex::new(
                marks.lock("project.memory_tracks"),
                memory_tracks::MemoryTracks::new(MemoryBound::dropping(MEMORY_TRACKS_BYTES_DEFAULT), wall),
            ),
            held_items: Mutex::new(marks.lock("project.held_items"), Default::default()),
            resolver,
            newest: None,
            unproven: None,
            resolve_failed: Mutex::new(marks.lock("project.resolve_failed"), Default::default()),
            shared_bound: RwLock::new(marks.lock("project.shared_bound"), None),
            puts: attachments::OpenPuts::new(marks),
        })
    }

    /// Apply `entry`, which another process wrote at wall time `wall`, as read in file order: the model of a
    /// project open to read follows the file. A call the model refuses changes nothing.
    /// Its place among the project's entries it states: an entry the model's slots hold already is passed over
    /// (None), and a place an entry refused took stays taken.
    pub(crate) fn apply_followed(&self, wall: Tick, entry: &EntryOwned) -> Result<Option<EntryRef>, eventfull_core::Refusal> {
        let mut w = self.lock();
        if let Some(p) = entry.place {
            if p < w.model.next_place() {
                return Ok(None);
            }
            w.model.check_place(p)?;
            w.model.pass_to(p);
        }
        let mut failed = self.resolve_failed.held("no panic holds the failed resolutions");
        offer_noted(&mut w.model, &entry.call, self.resolver.as_deref(), &mut failed);
        drop(failed);
        let applied = w.model.apply_written(wall, entry);
        if let Some(p) = entry.place {
            w.model.pass_to(p + 1);
        }
        let (at, inverse) = applied?;
        self.path_watches.tell(&w.model, at, &inverse);
        self.note_touched(w.model.touched(at, &entry.call, &inverse));
        Ok(Some(at))
    }

    /// Offer the model of `project`, which this project rests on or references, again as it is now: its file was
    /// read on.
    pub(crate) fn offer_again(&self, project: ProjectId, model: Arc<ProjectModel>) {
        // the version moves before anyone sees the model so
        let mut w = self.lock();
        w.model.offer(project, Some(model));
        self.note_touched(Touched::all());
    }

    /// The options the project was opened with.
    pub(crate) fn options(&self) -> &ProjectOptions {
        &self.options
    }

    /// The project's id.
    pub(crate) fn project_id(&self) -> ProjectId {
        self.id
    }

    /// The place of the next entry a follower applies.
    pub(crate) fn followed_place(&self) -> u64 {
        self.with_model(ProjectModel::next_place)
    }

    /// Start the followed model from `model`, made of the slots before the first entry the follower holds: those
    /// before it are gone (CORE-165).
    pub(crate) fn seed_followed(&self, model: ProjectModel) {
        let mut w = self.lock();
        self.path_watches.start_over(&w.model);
        w.model = model;
        let mut failed = self.resolve_failed.held("no panic holds the failed resolutions");
        offer_slots(&mut w.model, self.resolver.as_deref(), &mut failed);
        drop(failed);
        self.note_touched(Touched::all());
    }

    /// The project file read as an open to write reads it, nothing written: what it passes over is
    /// [ProjectFile::lost] from now on. Whether that changed, and the model the read made when anything is lost.
    /// The entries are taken from `held`, the project file and its index, when it is given: read just now. The model is
    /// given too when it is `wanted`. Nothing is taken unless `stands` says after the read that `path` names the file it did.
    pub(crate) fn read_lost(
        &self,
        path: &Path,
        held: Option<(&PieceFiles, &Arc<ProjectIndex>)>,
        wanted: bool,
        stands: impl FnOnce() -> Result<bool, StoreError>,
    ) -> Result<(bool, Option<ProjectModel>), StoreError> {
        // a project the entries name and that isn't found is the walk's to say
        let resolver = self.resolver.as_deref();
        let read = match held {
            Some((files, index)) => {
                let read = |index: &Arc<ProjectIndex>| {
                    let pieces = crate::sources::ProjectPieces::File(files.clone());
                    let r = ChainReader::open_indexed(pieces, ReadMode::Prefix, TrackOwner::Entries, &[Some(Arc::clone(index))])?;
                    away::whole(|| read_chain(&r, index.tail_start().cloned(), None, resolver, ReadFor::State))
                };
                let first = read(index)?;
                if index.is_tail() && first.as_ref().is_none_or(|(r, _)| !r.lost.is_empty()) {
                    read(&index.whole(&files.open(0)?)?)?
                } else {
                    first
                }
            }
            None => read_entries(path, None, resolver, ReadFor::State, &self.open_files())?,
        };
        if !stands()? {
            return Ok((false, None));
        }
        let (model, lost) = read.map_or((None, EntriesLost::default()), |(r, _)| (Some(r.model), r.lost));
        let any = wanted || !lost.is_empty();
        let mut held = self.lost.held("no panic holds what the read passed over");
        let changed = **held != lost;
        if changed {
            *held = Arc::new(lost);
            self.note_touched(Touched::all());
        }
        Ok((changed, model.filter(|_| any)))
    }

    /// The first resolution that failed while the file was followed and no later entry made good, taken.
    pub(crate) fn take_resolve_failed(&self) -> Option<StoreError> {
        let failed = core::mem::take(&mut *self.resolve_failed.held("no panic holds the failed resolutions"));
        failed.into_values().next()
    }

    /// The needs the host does not know of a project that a followed entry names and no later entry lets go again.
    pub(crate) fn needs_of_named(&self) -> Option<Box<crate::NeedsRefused>> {
        let failed = self.resolve_failed.held("no panic holds the failed resolutions");
        failed.values().find_map(|e| match e {
            StoreError::Needs(why) => Some(why.clone()),
            _ => None,
        })
    }

    /// The project's owner id in the file: of its pieces and of the tracks defined with no owner.
    pub(crate) fn id_owner(&self) -> ww_tape::OwnerId {
        self.id.to_tape()
    }

    /// Whether the store marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.options.marks
    }

    /// Files of the project's to open for one work on it.
    pub(crate) fn open_files(&self) -> Arc<OpenFiles> {
        OpenFiles::marking(Arc::clone(&self.files), crate::sources::OPEN_FILES_MAX, self.marks())
    }

    /// Whether the project is open to read: another process writes it.
    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Whether the project file grows while it is open: this open wrote into it, or another process writes it.
    pub(crate) fn grows(&self) -> bool {
        self.read_only || self.wrote()
    }

    /// The project written by `mux`, with its entry tracks defined (again, after a resume: same numbers), on the wire
    /// the file `stated` when it is newer than what the model needs.
    fn start(
        home: Home,
        id: ProjectId,
        options: ProjectOptions,
        mux: TapeMux<RunTapes>,
        (model, known, stated): (ProjectModel, state::Known, Option<eventfull_core::WireVersion>),
    ) -> Result<Self, StoreError> {
        // what the file states already stands: a run's own clocks raise it, and no entry names them
        let wire = stated.map_or(model.wire(), |w| w.max(model.wire()));
        let tracks = EntryTracks::define(&mux, wire)?;
        let slots = state::SlotsWritten::new(&mux, tracks.state, known)?;
        let open = OpenId(if options.deterministic { 0 } else { crate::write::unique_nonce() });
        let wall = options.wall.clone();
        let marks = options.marks;
        Ok(Self {
            home,
            files: FileSystem::shared(),
            id,
            open,
            read_only: false,
            mux: RwLock::new(marks.lock("project.mux"), Some(mux)),
            waits_for_room: std::sync::atomic::AtomicBool::new(false),
            writers: Mutex::new(marks.lock("project.writers"), Vec::new()),
            left: Mutex::new(marks.lock("project.left"), BTreeMap::new()),
            tracks: Some(tracks),
            options,
            written: Mutex::new(
                marks.lock("project.written"),
                Written {
                    model,
                    opened: false,
                    wrote: false,
                    facts: BTreeMap::new(),
                    unwritten: false,
                    shown: None,
                    shown_at: 0,
                    slots: Some(slots),
                    wire,
                    fresh: BTreeSet::new(),
                    tail: gather::Tail::default(),
                    only_in_streams: stream_tracks::OnlyInStreams::new(),
                    ends_looked: BTreeSet::new(),
                    together_looked: BTreeSet::new(),
                    history: history::History::default(),
                },
            ),
            reading_history: Mutex::new(marks.lock("project.reading_history"), ()),
            version: std::sync::atomic::AtomicU64::new(0),
            touched: Mutex::new(marks.lock("project.touched"), touched::TouchedLog::default()),
            compacts: std::sync::atomic::AtomicU64::new(0),
            lost: Mutex::new(marks.lock("project.lost"), Default::default()),
            holes: std::sync::OnceLock::new(),
            hook: Mutex::new(marks.lock("project.hook"), None),
            path_watches: crate::paths::Watches::new(marks),
            own_files: Mutex::new(marks.lock("project.own_files"), own_files::OwnFiles::new()),
            keeper: keep_beside::Keeper::new("eventfull-keep", AfterError::GoOn, marks),
            syncer: Arc::new(crate::syncs::Syncer::new("eventfull-sync", AfterError::StopLane, marks)),
            deleter: Arc::new(piece_deleter::Deleter::new(marks)),
            memory_tracks: Mutex::new(
                marks.lock("project.memory_tracks"),
                memory_tracks::MemoryTracks::new(MemoryBound::dropping(MEMORY_TRACKS_BYTES_DEFAULT), wall),
            ),
            held_items: Mutex::new(marks.lock("project.held_items"), Default::default()),
            newest: None,
            unproven: None,
            resolver: None,
            resolve_failed: Mutex::new(marks.lock("project.resolve_failed"), Default::default()),
            shared_bound: RwLock::new(marks.lock("project.shared_bound"), None),
            puts: attachments::OpenPuts::new(marks),
        })
    }

    /// The runs of other projects the view holds: theirs to recover and to sweep.
    fn foreign_runs(&self) -> BTreeSet<RunId> {
        self.with_model(|m| m.state.runs.keys().copied().filter(|r| m.is_foreign(*r)).collect())
    }

    /// The runs whose last session (began or reopened) was not closed: their writer stopped, or writes them still.
    fn unclosed(&self) -> Vec<RunId> {
        let state = self.state();
        state.runs.iter().filter(|(_, r)| !r.is_closed()).map(|(id, _)| *id).collect()
    }

    /// The project's state as of every call made so far; in a project open to read, as of the store's last whole
    /// refresh ([Self::show_followed]).
    pub(crate) fn state(&self) -> ProjectState {
        let w = self.lock();
        w.shown.as_ref().unwrap_or(&w.model.state).clone()
    }

    /// What `f` makes of the state [Self::state] says, read under the model's lock: no copy of it.
    pub(crate) fn with_state<R>(&self, f: impl FnOnce(&ProjectState) -> R) -> R {
        let w = self.lock();
        f(w.shown.as_ref().unwrap_or(&w.model.state))
    }

    /// Run `run` as [Self::state] says, None for a run the project doesn't hold.
    pub(crate) fn run(&self, run: RunId) -> Option<eventfull_core::RunState> {
        self.with_run(run, Clone::clone)
    }

    /// What `f` makes of run `run`'s state, read under the model's lock: no copy of the state.
    pub(crate) fn with_run<R>(&self, run: RunId, f: impl FnOnce(&eventfull_core::RunState) -> R) -> Option<R> {
        let w = self.lock();
        w.shown.as_ref().unwrap_or(&w.model.state).runs.get(&run).map(f)
    }

    /// The clocks kept of runs ([Entry::clocks](eventfull_core::Entry::clocks)) by this project and those beneath it, by run,
    /// each with the place of the run's first put here.
    pub(crate) fn kept_clocks(&self) -> Vec<(RunId, KeptClocks, Option<u64>)> {
        let w = self.lock();
        let mut kept = w.model.kept_clocks();
        if let Some(shown) = &w.shown {
            kept.extend(shown.kept.iter().map(|(run, k)| (*run, k)));
        }
        kept.into_iter().map(|(run, k)| (run, k.clone(), w.model.first_put(run))).collect()
    }

    /// What `f` makes of each run of the state shown, given the model too, in the order of their ids.
    pub(crate) fn map_runs<R>(&self, f: impl Fn(RunId, &eventfull_core::RunState, &ProjectModel) -> R) -> Vec<R> {
        let w = self.lock();
        let state = w.shown.as_ref().unwrap_or(&w.model.state);
        state.runs.iter().map(|(run, r)| f(*run, r, &w.model)).collect()
    }

    /// In a project open to read, the state as of every entry the follower applied so far, the refresh under way
    /// included, and the model's version then.
    pub(crate) fn followed_state(&self) -> (ProjectState, u64) {
        let w = self.lock();
        (w.model.state.clone(), self.version.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Whether the follower applied entries the shown state doesn't hold yet: a refresh that failed after some.
    pub(crate) fn followed_unshown(&self) -> bool {
        let w = self.lock();
        self.version.load(std::sync::atomic::Ordering::Acquire) != w.shown_at
    }

    /// Show `state`, taken at model version `version`, from now on in a project open to read: the state the store
    /// took at the end of a refresh, once its runs are in step with it. A state older than the one shown is not.
    pub(crate) fn show_followed(&self, (state, version): (ProjectState, u64)) {
        assert!(self.read_only, "only a project open to read shows a followed state");
        let mut w = self.lock();
        if version >= w.shown_at {
            w.shown = Some(state);
            w.shown_at = version;
        }
        // a refresh that began since reads on: its own end tells
        if version == self.version.load(std::sync::atomic::Ordering::Acquire) {
            self.path_watches.caught_up(&w.model);
        }
    }

    /// The project's file, or its folder of piece files; None in memory.
    pub(crate) fn path(&self) -> Option<&Path> {
        match &self.home {
            Home::File(path) => Some(path),
            Home::Pieces(folder) => Some(folder.dir()),
            Home::Memory { .. } => None,
        }
    }

    /// What the project's files are read through.
    pub(crate) fn through(&self) -> &Arc<dyn StoreFiles> {
        &self.files
    }

    /// The project's folder of piece files; None for a project in one file or in memory.
    pub(crate) fn folder(&self) -> Option<&crate::live::FolderPieces> {
        match &self.home {
            Home::Pieces(folder) => Some(folder),
            Home::File(_) | Home::Memory { .. } => None,
        }
    }

    /// The folder beside the project file for files of its own: `<name>.files`, made when first needed. None in
    /// memory.
    pub(crate) fn files_dir(&self) -> Option<PathBuf> {
        self.path().map(crate::layout::files_dir)
    }

    /// The runs' memory-only tracks.
    pub(crate) fn memory_tracks(&self) -> std::sync::MutexGuard<'_, memory_tracks::MemoryTracks> {
        self.memory_tracks.held("no panic holds the memory-only tracks")
    }

    /// The bound of a memory project; None for a file.
    pub(crate) fn memory_bound(&self) -> Option<MemoryBound> {
        match &self.home {
            Home::File(_) | Home::Pieces(_) => None,
            Home::Memory { bound, .. } => Some(*bound),
        }
    }

    /// The pieces of a memory project and what its bound dropped; None for a file.
    pub(crate) fn ring(&self) -> Option<std::sync::MutexGuard<'_, memory::Ring>> {
        match &self.home {
            Home::File(_) | Home::Pieces(_) => None,
            Home::Memory { ring, .. } => Some(ring.held("no panic holds the memory project's pieces")),
        }
    }

    /// Whether this open wrote anything into the project file: the file grows while it is open.
    pub(crate) fn wrote(&self) -> bool {
        self.lock().wrote
    }

    /// How many entries this open applied: changes with every call. In a project open to read, the version of the
    /// state shown ([Self::show_followed]), so a change it names is one [Self::state] holds.
    pub(crate) fn version(&self) -> u64 {
        if self.read_only {
            return self.lock().shown_at;
        }
        self.version.load(std::sync::atomic::Ordering::Acquire)
    }

    /// How many entries this open applied, also those a project open to read does not show yet.
    pub(crate) fn applied_version(&self) -> u64 {
        self.version.load(std::sync::atomic::Ordering::Acquire)
    }

    /// The layers of every track some put shows, oldest first, with the layers of each project in `apart` kept apart
    /// ([ProjectModel::layers_apart](eventfull_core::ProjectModel::layers_apart)): one list per part of a track.
    pub(crate) fn layers_apart(&self, apart: &crate::Apart) -> Arc<crate::kept_timeline::LaneLayers> {
        self.layers_as_of(apart, &self.layers_stamp()).layers
    }

    /// The puts on top of `tracks` now: the newest layer of each and those concurrent with it, each once. A put over
    /// them is the newest of each track.
    pub(crate) fn tops(&self, tracks: &[eventfull_core::TrackId]) -> Vec<eventfull_core::FactRef> {
        let w = self.lock();
        let tops: std::collections::BTreeSet<_> = tracks.iter().flat_map(|t| w.model.put_tops(*t)).collect();
        tops.into_iter().collect()
    }

    /// Make `call`: applied to the project's state, then written as the next entry of its track. A refused call
    /// changes and writes nothing. The first call of an open writes the open's
    /// [Opened](eventfull_core::Call::Opened) entry before it.
    pub(crate) fn call(&self, call: CallOwned) -> Result<EntryRef, StoreError> {
        self.history_before(&call)?;
        // held until the entry is placed: a close waits for it
        let mux = self.mux()?;
        let mut w = self.lock();
        self.call_locked(&mux, &mut w, self.options.actor, call)
    }

    /// [ProjectInner::call] of a call the store's own API makes, which a caller's is refused.
    pub(crate) fn call_own(&self, call: CallOwned) -> Result<EntryRef, StoreError> {
        let mux = self.mux()?;
        let mut w = self.lock();
        self.call_unchecked(&mux, &mut w, self.options.actor, call)
    }

    /// [ProjectInner::call] with the writer and the model's lock held.
    fn call_locked(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        actor: Actor,
        call: impl Into<Keeping>,
    ) -> Result<EntryRef, StoreError> {
        let Keeping { call, clocks } = call.into();
        match call {
            CallOwned::Compact(_) | CallOwned::DropBlobs(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "Store::compact" })),
            CallOwned::Prune(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "ProjectFile::trim" })),
            CallOwned::PieceCut(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "ProjectFile::cut" })),
            CallOwned::Evicted(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "a memory project's bound" })),
            CallOwned::GapFrom(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "EventsWriter::gap_from" })),
            CallOwned::PutBlob(_) => return Err(StoreError::Refused(Refused::OwnApi { what: "Store::put_attachment" })),
            _ => {}
        }
        self.check_keep_call(w, &call)?;
        let call = match call {
            CallOwned::KeptStretch(kept) => CallOwned::KeptStretch(self.with_a_place(mux, w, kept)?),
            call => call,
        };
        self.history_for(mux, w, &call)?;
        w.model.check_attachments(&call).map_err(StoreError::Project)?;
        let copies = self.attachments_to_copy(mux, w, actor, &call)?;
        if copies.is_empty() {
            return self.call_unchecked(mux, w, actor, Keeping { call, clocks });
        }
        self.call_with_copies(mux, w, (actor, Keeping { call, clocks }), &copies)
    }

    /// Write `call` with `clocks` kept whatever they are, as a file from elsewhere may hold it.
    #[cfg(test)]
    pub(crate) fn call_with_clocks(&self, call: CallOwned, clocks: Vec<KeptClock>) -> Result<EntryRef, StoreError> {
        let mux = self.mux()?;
        self.call_unchecked(&mux, &mut self.lock(), self.options.actor, Keeping { call, clocks })
    }

    /// [ProjectInner::call_locked] of any call, those of the store's own API among them.
    fn call_unchecked(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        actor: Actor,
        call: impl Into<Keeping>,
    ) -> Result<EntryRef, StoreError> {
        let call = call.into();
        if !w.opened && !matches!(call.call, CallOwned::Create(_)) {
            self.write_opened(mux, w)?;
        }
        self.write(mux, w, actor, call)
    }

    /// Write this open's [Opened](eventfull_core::Call::Opened) entry.
    fn write_opened(&self, mux: &TapeMux<RunTapes>, w: &mut Written) -> Result<(), StoreError> {
        let opened = OpenedOwned {
            machine: self.options.machine.clone(),
            version: eventfull_core::crate_version().make_owned(),
        };
        self.write(mux, w, self.options.actor, CallOwned::Opened(opened).into())?;
        w.opened = true;
        Ok(())
    }

    /// Make the call `pick` takes from the model, or its refusal, passed through the hook, under the model's lock.
    pub(crate) fn call_checked(
        &self,
        actor: Actor,
        pick: impl FnOnce(&ProjectModel) -> Result<CallOwned, Refused>,
    ) -> Result<EntryRef, StoreError> {
        self.call_picked(actor, None, |m, _| pick(m))?.map_err(StoreError::Refused)
    }

    /// [ProjectInner::call_checked] with the picker's own error, given back as it is: the outer result is the
    /// project's, the inner one the picker's. The entry keeps the clocks that the call names, as `names` tells them.
    fn call_picked<E>(
        &self,
        actor: Actor,
        names: Option<&crate::ClockNames>,
        pick: impl FnOnce(&ProjectModel, EntryRef) -> Result<CallOwned, E>,
    ) -> Result<Result<EntryRef, E>, StoreError> {
        let hook = self.hook.held("no panic holds the project's hook").clone();
        let mux = self.mux()?;
        let mut w = self.lock();
        let mut next = w.model.next_ref(eventfull_core::EntryTrack::Project);
        if !w.opened
            && let EntryRef::Project(p) = &mut next
        {
            // the open's Opened entry goes first
            p.ordinal += 1;
        }
        let call = match pick(&w.model, next) {
            Ok(call) => call,
            Err(e) => return Ok(Err(e)),
        };
        let call = match hook.map_or(hook::HookVerdict::Accept, |h| h.check(&call, actor, &w.model.state)) {
            hook::HookVerdict::Accept => call,
            hook::HookVerdict::Adjust(c) => *c,
            hook::HookVerdict::Veto(why) => return Err(StoreError::Refused(Refused::Vetoed { why })),
        };
        self.options.path_types.check(&call, &w.model)?;
        let clocks = names.map(|names| names.clocks_to_keep(&call, &w.model)).unwrap_or_default();
        self.call_locked(&mux, &mut w, actor, Keeping { call, clocks }).map(Ok)
    }

    /// State the wire version of owned clocks on the project track, before the first clock of a run's own: an older
    /// build knows one clock per key, so it would give the others' numbers away again. It refuses the file from then on.
    pub(crate) fn state_owned_clocks(&self, mux: &TapeMux<RunTapes>) -> Result<(), StoreError> {
        self.state_wire(mux, &mut self.lock(), eventfull_core::WIRE_OF_OWNED_CLOCKS)
    }

    /// State the wire version of banks on the project track, and bring it to the file, before a bank is defined: an older
    /// build would leave the bank out without a word. The project states it for good, also once the bank is gone.
    pub(crate) fn state_banks(&self) -> Result<(), StoreError> {
        let mux = self.mux()?;
        self.state_wire(&mux, &mut self.lock(), eventfull_core::WIRE_OF_BANKS)?;
        // the bank's chunks may go to another file, which must not be ahead of this one
        mux.flush().map_err(StoreError::Mux)
    }

    /// State the wire version of tracks in folders of piece files on the project track, and bring it to the file, before such a
    /// folder is made: an older build would look for a stream file and miss the track's data.
    pub(crate) fn state_folders(&self) -> Result<(), StoreError> {
        let mux = self.mux()?;
        self.state_wire(&mux, &mut self.lock(), eventfull_core::WIRE_OF_KEEP_FOLDERS)?;
        mux.flush().map_err(StoreError::Mux)
    }

    /// Whether the file states that wire already, so that definitions of owned clocks shut no build out that reads it now.
    pub(crate) fn states_owned_clocks(&self) -> bool {
        self.lock().wire >= eventfull_core::WIRE_OF_OWNED_CLOCKS
    }

    /// Begin run `run`: check its [Began](eventfull_core::Call::Began) entry as the model would, with nothing written,
    /// then let `put` send the run's describe items, its record among them, and write the entry after them. Every run
    /// the file names has its record there: a kill before the entry leaves describe items no entry names, never read.
    pub(crate) fn begin(&self, run: RunId, put: impl FnOnce(&TapeMux<RunTapes>) -> Result<(), StoreError>) -> Result<EntryRef, StoreError> {
        let mux = self.mux()?;
        let mut w = self.lock();
        if w.model.state.runs.contains_key(&run) {
            return Err(StoreError::Project(eventfull_core::Refusal::BeganAlready { run }));
        }
        put(&mux)?;
        let began = CallOwned::Began(eventfull_core::TracksOwned { run, tracks: Vec::new() });
        self.call_locked(&mux, &mut w, self.options.actor, began)
    }

    /// Prune track `track` of run `run` (CORE-133): check the call as the model would, encode the head `head` makes and
    /// ask the hook of the [PruneTrack](eventfull_core::PruneTrack) entry naming it, with nothing written. Then write
    /// the head as a value of the heads track, synced, and the entry, synced. A veto, or an adjust that changes the
    /// call ([PRUNE_ADJUSTED]), writes nothing. A crash before the entry leaves a head no entry names, never read; the
    /// track's stream file is the caller's to remove once this returns.
    pub(crate) fn prune(
        &self,
        run: RunId,
        track: eventfull_core::TrackId,
        head: impl FnOnce() -> Result<eventfull_core::TrackHeadOwned, StoreError>,
    ) -> Result<EntryRef, StoreError> {
        let hook = self.hook.held("no panic holds the project's hook").clone();
        let mux = self.mux()?;
        let mut w = self.lock();
        let Some(tracks) = self.tracks else {
            return Err(StoreError::Refused(Refused::ReadOnly));
        };
        w.model.prune_refusal(run, track).map_err(StoreError::Project)?;
        self.no_slot_left_out("a prune")?;
        if let Some(path) = w.model.path_needing_run(run) {
            return Err(StoreError::Runs(crate::RunRefused::NamedByPath { run, track, path: path.to_owned() }));
        }
        // the hook is asked of the entry as it will be written, before anything is: a veto leaves the file as it was
        let pending = crate::head::prepare(&mux, tracks.heads, &head()?)?;
        let call = CallOwned::PruneTrack(eventfull_core::PruneTrack { run, track, head: pending.head() });
        match hook.map_or(hook::HookVerdict::Accept, |h| h.check(&call, self.options.actor, &w.model.state)) {
            hook::HookVerdict::Accept => {}
            hook::HookVerdict::Adjust(c) if *c == call => {}
            hook::HookVerdict::Adjust(_) => return Err(StoreError::Refused(Refused::Vetoed { why: PRUNE_ADJUSTED })),
            hook::HookVerdict::Veto(why) => return Err(StoreError::Refused(Refused::Vetoed { why })),
        }
        pending.write(&mux, self.options.wall_now().0)?;
        let at = self.call_locked(&mux, &mut w, self.options.actor, call)?;
        mux.sync().map_err(StoreError::Mux)?;
        Ok(at)
    }

    /// Refused for `what`, which removes data no path is known to name, when the open left out slots of the state
    /// ([Refused::SlotsLeftOut]). Asked of the open, not of the model: a cut makes that again from its own slots.
    pub(crate) fn no_slot_left_out(&self, what: &'static str) -> Result<(), StoreError> {
        match self.lost.held("no panic holds what the read passed over").slots {
            0 => Ok(()),
            slots => Err(StoreError::Refused(Refused::SlotsLeftOut { what, slots })),
        }
    }

    /// Cut the piece being written, after `before` (a label set), under the model's lock. Slots behind the model are
    /// put whole first, so the next piece carries the model's. The next piece's first entry is a
    /// [PieceCut](eventfull_core::Call::PieceCut) naming its label: its wall time dates the piece (CORE-167).
    ///
    /// The model keeps its entries where none can be gone from the pieces ([Self::keeps_entries]). Else it then starts
    /// from the slots, as an open of the chain cut there does: an undo of an entry before the cut is refused from now on,
    /// as a file whose first pieces are gone could not be read with it.
    pub(crate) fn cut(&self, before: impl FnOnce(&TapeMux<RunTapes>) -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.cut_by(&*self.mux()?, before)
    }

    /// [Self::cut] by `mux`, the project's writer.
    pub(super) fn cut_by(
        &self,
        mux: &TapeMux<RunTapes>,
        before: impl FnOnce(&TapeMux<RunTapes>) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut w = self.lock();
        before(mux)?;
        self.cut_locked(mux, &mut w, |_| Ok(()))?;
        self.end_history_at_cut(&mut w);
        Ok(())
    }

    /// End the undo history at a cut just made, where a later open may lack the pieces before it.
    fn end_history_at_cut(&self, w: &mut Written) {
        if w.slots.is_some() && !self.keeps_entries() {
            w.end_history();
        }
    }

    /// Whether the pieces hold every entry for good: those of a project in one file, and of one in memory that keeps every piece,
    /// as after a spill, and dropped none before. A trim takes entries from a folder, a memory bound from the ring.
    fn keeps_entries(&self) -> bool {
        match &self.home {
            Home::File(_) => true,
            Home::Pieces(_) => false,
            Home::Memory { .. } => self.ring().is_some_and(|ring| ring.keeps_all()),
        }
    }

    /// End the undo history: no entry made so far is undone, redone or reverted while this open lasts.
    pub(crate) fn end_undo(&self) -> Result<(), StoreError> {
        // refused in a project open to read, or closed
        self.mux()?;
        self.lock().end_history();
        Ok(())
    }

    /// Cut under the model's lock, `after` putting into the next piece what is to stand before its first entry. The model
    /// keeps its entries.
    fn cut_locked(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        after: impl FnOnce(&TapeMux<RunTapes>) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let label = mux.with_store(|tapes| tapes.label().map(str::to_owned)).map_err(StoreError::Mux)?;
        if !w.opened {
            // the open's Opened entry goes in the piece cut, so the next one starts with its cut entry
            self.write_opened(mux, w)?;
        }
        if let Some(slots) = w.slots.as_mut() {
            slots.catch_up(&w.model)?;
        }
        mux.cut().map_err(StoreError::Mux)?;
        after(mux)?;
        let cut = CallOwned::PieceCut(eventfull_core::PieceCutOwned { label });
        self.write(mux, w, self.options.actor, cut.into())?;
        Ok(())
    }

    /// Apply `call` to the model and write its entry, under the model's lock.
    fn write(&self, mux: &TapeMux<RunTapes>, w: &mut Written, actor: Actor, call: Keeping) -> Result<EntryRef, StoreError> {
        let Keeping { call, clocks } = call;
        if self.tracks.is_none() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        if w.unwritten {
            return Err(StoreError::Refused(Refused::EntryUnwritten));
        }
        self.options.needs_known.check_call(&call, &w.model)?;
        let wall = self.options.wall_now();
        offer_needed(&mut w.model, &call, self.resolver.as_deref())?;
        w.model.check_clocks(&clocks).map_err(StoreError::Project)?;
        check_entry_fits(&w.model, &call, clocks.len())?;
        if let Some(slots) = &w.slots {
            slots.check_room(&w.model, &call, state::StateRoom::of(&self.options, self.memory_bound()))?;
        }
        let wire = if clocks.iter().any(|c| c.places) {
            eventfull_core::WIRE_OF_PATHS
        } else if clocks.is_empty() {
            eventfull_core::WIRE_WITHOUT_BLOBS
        } else {
            eventfull_core::WIRE_OF_OWNED_CLOCKS
        };
        self.state_wire(mux, w, call.wire().max(wire))?;
        let place = w.model.next_place();
        // applied in place: a refused call changes nothing, and an accepted one that fails to be written stops the open
        let (at, inverse) = w.model.apply_keeping(wall, actor, &call, &clocks).map_err(StoreError::Project)?;
        let entry = EntryOwned {
            wall,
            actor,
            open: self.open,
            call,
            inverse,
            place: Some(place),
            clocks,
        };
        let written = self.write_entry(mux, w, at, &entry);
        w.unwritten = written.is_err();
        written?;
        for blob in entry.call.attachments() {
            w.fresh.remove(&blob.hash);
        }
        if let Some(slots) = w.slots.as_mut() {
            slots.after_entry(&w.model, at, place);
        }
        // the entry stands: what fails from here on takes back neither it nor what is told of it
        w.wrote = true;
        w.note_reach(&entry.call);
        self.path_watches.tell(&w.model, at, &entry.inverse);
        self.note_touched(w.model.touched(at, &entry.call, &entry.inverse));
        self.paths_need(&w.model, &entry.call)?;
        self.keep_call_made(&w.model, &entry.call);
        self.trim_memory()?;
        self.write_evicted_locked(mux, w)?;
        Ok(at)
    }

    /// Tell the bound of a memory project which runs the paths of `model` need after `call`. All paths are walked only for an
    /// entry that takes back or brings back an edit naming a run.
    fn paths_need(&self, model: &ProjectModel, call: &CallOwned) -> Result<(), StoreError> {
        let Some(mut ring) = self.ring() else { return Ok(()) };
        match call.of() {
            Some(of) if memory::changes_needed(model, of) => ring.set_needed(memory::needed_by(model)),
            Some(_) => Ok(()),
            None => ring.need_also(call.path_edits()),
        }
    }

    /// Write an [Evicted](eventfull_core::Call::Evicted) entry for each run whose tracks lost pieces to the memory
    /// bound since the last one: what a placed chunk's cut dropped.
    pub(crate) fn write_evicted(&self) -> Result<(), StoreError> {
        if self.ring().is_none_or(|r| !r.has_evicted()) {
            return Ok(());
        }
        let mux = self.mux()?;
        let mut w = self.lock();
        self.write_evicted_locked(&mux, &mut w)
    }

    /// [ProjectInner::write_evicted] under the model's lock. A track the model doesn't name (the store's own) or a
    /// run whose bytes are removed is left out. Its entries may cut a piece and drop more: those are written too.
    fn write_evicted_locked(&self, mux: &TapeMux<RunTapes>, w: &mut Written) -> Result<(), StoreError> {
        let Some(evicted) = self.ring().map(|mut r| r.take_evicted()) else {
            return Ok(());
        };
        for mut e in evicted {
            let Some(r) = w.model.state.runs.get(&e.run).filter(|r| !r.removed) else {
                continue;
            };
            e.tracks.retain(|t| r.tracks.contains(&t.track));
            if !e.tracks.is_empty() {
                self.call_unchecked(mux, w, self.options.actor, CallOwned::Evicted(e))?;
            }
        }
        Ok(())
    }

    /// Write `entry`, applied at `at`, on its track, defining the run's facts track at its first entry.
    fn write_entry(&self, mux: &TapeMux<RunTapes>, w: &mut Written, at: EntryRef, entry: &EntryOwned) -> Result<(), StoreError> {
        let Some(tracks) = self.tracks else {
            return Err(StoreError::Refused(Refused::ReadOnly));
        };
        let track = match at {
            EntryRef::Project(_) => tracks.project,
            EntryRef::Fact(f) => {
                if let Some(n) = w.facts.get(&f.run) {
                    *n
                } else {
                    let n = mux.define_track(facts_track(tracks.clock, f.run)).map_err(StoreError::Mux)?;
                    w.facts.insert(f.run, n);
                    n
                }
            }
        };
        // flushed by the handle that sent it: the mux's own flush doesn't tell of a block refused
        let records = mux.records();
        records.send(entry_block(tracks.clock, track, entry)?).map_err(StoreError::Mux)?;
        records.flush().map_err(StoreError::Mux)
    }

    /// Refused while a memory project kept whole holds its bound ([Refused::MemoryFull]), or one that drops keeps more for a
    /// path ([RunRefused::KeptByPath](crate::RunRefused::KeptByPath)): a call that takes data asks
    /// first, so a refused item is in no open chunk.
    pub(crate) fn check_room(&self) -> Result<(), StoreError> {
        match &self.home {
            Home::Memory { bound, ring, full, .. } if full.load(std::sync::atomic::Ordering::Acquire) => {
                let kept = ring.held("no panic holds the memory project's pieces").kept()?;
                Err(match kept {
                    Some(memory::MemoryKept { run, path, over, bytes_max, .. }) => {
                        StoreError::Runs(crate::RunRefused::KeptByPath { run, path, over, bytes_max })
                    }
                    None => StoreError::Refused(Refused::MemoryFull { bytes_max: bound.bytes_max }),
                })
            }
            _ => Ok(()),
        }
    }

    /// Something other than a chunk was sent: a memory project drops its oldest pieces past its bound, or one kept
    /// whole is marked full.
    pub(crate) fn trim_memory(&self) -> Result<(), StoreError> {
        self.ring().map_or(Ok(()), |mut ring| ring.wrote())
    }

    /// After a cut of a memory project that drops its oldest pieces, tell every state track read in the process that its
    /// puts so far lie in the pieces so far, so they go with them. A put is sent without waiting for its place: this
    /// waits once for all of them, at the first data sent after the cut, and drops what they fill past the bound. So the
    /// puts sent and not placed, which no count of the pieces has, stay few.
    pub(crate) fn place_puts(&self) -> Result<(), StoreError> {
        let lives = self.ring().map(|mut ring| ring.take_cut()).unwrap_or_default();
        // counted before the wait: a put another thread sends meanwhile may be placed later
        let tracks = lives.iter().flat_map(|l| l.tracks());
        let puts: Vec<_> = tracks.filter_map(|t| t.puts().filter(|n| *n > 0).map(|n| (t, n))).collect();
        if puts.is_empty() {
            return Ok(());
        }
        self.mux()?.flush().map_err(StoreError::Mux)?;
        let Some(newest) = self.ring().map(|ring| ring.newest_now()).transpose()?.flatten() else {
            return Ok(());
        };
        for (track, n) in puts {
            track.puts_placed(n, newest);
        }
        self.trim_memory()
    }

    /// The runs' describe items the mux holds, for one run's puts at a time.
    fn held_items(&self) -> std::sync::MutexGuard<'_, held::HeldItems> {
        self.held_items.held("no panic holds the runs' describe items")
    }

    /// The project's writer; refused once the project is closed ([Refused::ProjectClosed]). A close waits until no
    /// [MuxRef] is held.
    pub(crate) fn mux(&self) -> Result<MuxRef<'_>, StoreError> {
        let mut guard = self.mux.reading("no panic holds the project's writer");
        if guard.is_none() && self.waits_for_room.load(std::sync::atomic::Ordering::Acquire) {
            drop(guard);
            self.go_on_with_room()?;
            guard = self.mux.reading("no panic holds the project's writer");
        }
        if guard.is_none() {
            return Err(StoreError::Refused(if self.read_only {
                Refused::ReadOnly
            } else {
                Refused::ProjectClosed
            }));
        }
        Ok(MuxRef(guard))
    }

    /// Note the writer of a run written into the project, for its close.
    pub(crate) fn register(&self, writer: std::sync::Weak<crate::write::Shared>) {
        let mut writers = self.writers.held(WRITERS_HELD);
        writers.retain(|w| w.strong_count() > 0);
        writers.push(writer);
    }

    /// Whether a writer of run `run` is held in this process, its run closed or not.
    pub(crate) fn has_writer(&self, run: RunId) -> bool {
        let writers = self.writers.held(WRITERS_HELD);
        writers.iter().filter_map(std::sync::Weak::upgrade).any(|shared| shared.id == run)
    }

    /// Whether a writer of a run is held in this process and not closed, whatever the project's entries say of the run; one whose
    /// close waits is not.
    pub(crate) fn has_open_writer(&self) -> bool {
        let writers = self.writers.held(WRITERS_HELD);
        let open = |w: Arc<crate::write::Shared>| w.check_open().is_ok() || w.is_waiting();
        writers.iter().filter_map(std::sync::Weak::upgrade).any(open)
    }

    /// Close the project, see [ProjectFile::close]. A second close does nothing.
    pub(crate) fn close(&self) -> Result<(), StoreError> {
        self.close_told(OnRefused::Wait).map(drop)
    }

    /// [Self::close], telling what the gather at it did. Where a run's close waits ([StoreError::CloseWaits]) the project stays open.
    pub(crate) fn close_told(&self, on_refused: OnRefused) -> Result<ProjectClosed, StoreError> {
        self.write_all_windows(on_refused)?;
        let mut first_error = None;
        for shared in self.writers_held() {
            match end_writer(&shared, on_refused) {
                // of a run begun meanwhile: every other one had its window written above
                Err(e @ StoreError::CloseWaits(_)) => return Err(e),
                Err(e) => _ = first_error.get_or_insert(e),
                Ok(()) => {}
            }
        }
        self.writers.held(WRITERS_HELD).clear();
        let gathered = if first_error.is_some() {
            self.end_mux().map(|()| None)
        } else {
            self.gather_and_end()
        }?;
        self.deleter.finish();
        self.release_spill()?;
        first_error.map_or(Ok(ProjectClosed { gathered }), Err)
    }

    /// Let go of the file a memory project spilled to, its writer gone: it opens as a project file now, though a
    /// reader of the store still reads it.
    pub(crate) fn release_spill(&self) -> Result<(), StoreError> {
        let file = self.ring().and_then(|r| r.tapes.file());
        match file {
            Some(file) => file.release().map_err(crate::spill_file::write_err("closing the file a project spilled to")),
            None => Ok(()),
        }
    }

    /// What `f` makes of the project's model, read under its lock.
    pub(crate) fn with_model<R>(&self, f: impl FnOnce(&ProjectModel) -> R) -> R {
        f(&self.lock().model)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Written> {
        self.written
            .held("a call that panicked writing an entry leaves the project's model in no state to trust")
    }
}

/// The project's writer while it is open ([ProjectInner::mux]).
pub(crate) struct MuxRef<'a>(std::sync::RwLockReadGuard<'a, Option<TapeMux<RunTapes>>>);

impl std::ops::Deref for MuxRef<'_> {
    type Target = TapeMux<RunTapes>;
    fn deref(&self) -> &TapeMux<RunTapes> {
        self.0.as_ref().expect("a MuxRef is made only while the mux is there")
    }
}

const WRITERS_HELD: &str = "no panic holds the project's list of writers";

/// End the run `shared` writes at the project's close: closed, or aborted when a handle of one of its tracks is out
/// (what that handle holds is not in the file). A run ended before is left as it is.
fn end_writer(shared: &crate::write::Shared, on_refused: OnRefused) -> Result<(), StoreError> {
    if shared.has_ended() {
        return Ok(());
    }
    closed_or_aborted(|how| shared.end(how, on_refused)).map(drop)
}

/// `end` of a run as closed, or as aborted when a handle of one of its tracks is out.
fn closed_or_aborted<T>(end: impl Fn(crate::write::Ending<'_>) -> Result<T, StoreError>) -> Result<T, StoreError> {
    match end(crate::write::Ending::Closed) {
        Err(StoreError::Refused(Refused::TrackHeld { .. })) => {
            end(crate::write::Ending::Aborted("the project closed while a handle of the run was out"))
        }
        r => r,
    }
}

/// The chain options of a project's pieces on `tapes` (one file, or a tape each in memory), cut as `cut` says.
fn chain_options(tapes: PieceTapes, cut: ww_tape::CutPolicy, index: ww_tape::IndexPolicy) -> ChainOptions {
    let writer = ww_tape::WriterOptions {
        index,
        // every CRC and hash at once: range hashes, checkpoints and chunk verdicts read them from the index
        integrity: ww_tape::Integrity::Full,
        // the project's own limit comes first ([state::StateRoom]): a copy holds what the file it copies did
        near: ww_tape::NearPolicy {
            kept_bytes_max: state::KEPT_BYTES_MAX,
            ..ww_tape::NearPolicy::default()
        },
        ..ww_tape::WriterOptions::default()
    };
    ChainOptions { writer, tapes, cut }
}

/// The chain options of a memory project of `options` bounded by `bound`, until it is spilled.
fn memory_chain_options(options: &ProjectOptions, bound: MemoryBound) -> ChainOptions {
    let most = bound.piece_bytes_max();
    let bytes = match (options.memory_cut_bytes, options.cut.bytes.get()) {
        (Some(asked), _) => asked.get().min(most),
        // 0 asks for no cut by size; a memory project still cuts where its bound's piece ends, and at most at
        // PROJECT_CUT_BYTES_DEFAULT: its sink reserves a whole piece up front
        (None, 0) => most.min(PROJECT_CUT_BYTES_DEFAULT.get()),
        (None, of_file) => of_file.min(most),
    };
    // a limit of 0 bytes would be none
    let bytes = exact_units::Bytes::new(bytes.max(1));
    // the bound counts on the size of a piece: no piece grows with what it carries
    memory_tapes_options(options, ww_tape::CutPolicy { bytes, carry_multiple: 0, ..options.cut })
}

/// The chain options of a memory project of `options` that lies in the file it spilled to: cut as a project file is, its
/// definitions copied as there.
fn spilled_chain_options(options: &ProjectOptions) -> ChainOptions {
    let mut chain = memory_tapes_options(options, options.file_cut());
    chain.writer.near = options.chain(PieceTapes::Each).writer.near;
    chain
}

/// The chain options of a memory project's tapes, a piece each, cut as `cut` says, each definition once in a piece.
fn memory_tapes_options(options: &ProjectOptions, cut: ww_tape::CutPolicy) -> ChainOptions {
    let mut chain = chain_options(PieceTapes::Each, cut, options.index);
    let kept_bytes_max = chain.writer.near.kept_bytes_max;
    chain.writer.near = ww_tape::NearPolicy { kept_bytes_max, ..crate::chain::memory_near_policy() };
    chain
}

/// Whether `key` is a clock the store keeps for itself: that of the project's entries, of its state or of a run's
/// lineage. No track of a producer counts it, and no map leads to it.
pub fn is_store_clock(key: ClockKey) -> bool {
    key == crate::input::LINEAGE_CLOCK || [entry_clock(), state::place_clock()].iter().any(|c| c.key.get() == key.0)
}

/// The clock of the entry tracks: wall nanoseconds since the Unix epoch.
fn entry_clock() -> ClockSpec<'static> {
    ClockSpec {
        key: ww_tape::clock_key(ww_tape::api_root_id("eventfull_store"), &[Segment::Name(ENTRY_CLOCK)], 1),
        rate: Magnitude::pow10(9).into(),
        resolution: Magnitude::pow10(-9).into(),
        origin: ClockOrigin::UnixEpoch,
        label: ENTRY_CLOCK,
        owner: [0; 32],
    }
}

/// The entry track `name` of `owner` (all zeros: the project's own), on `clock`.
fn entry_track(clock: ClockNum, name: &'static str, owner: [u8; 32]) -> TrackSpec<'static> {
    TrackSpec {
        key: store_key(name),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::ShrinkWrap(eventfull_core::type_ref(ENTRY_PATH)),
        label: name,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Events(EventsDef::INSTANTS),
        relations: RefVec::Slice { slice: &[] },
        owner,
        defined_twice: false,
    }
}

/// The project track, on `clock`, stating wire version `wire`.
fn project_track(clock: ClockNum, wire: eventfull_core::WireVersion) -> TrackSpec<'static> {
    let entry = ww_tape::TypeRef { wire: Some(wire), ..eventfull_core::type_ref(ENTRY_PATH) };
    TrackSpec {
        items: Items::ShrinkWrap(entry),
        ..entry_track(clock, PROJECT_TRACK, [0; 32])
    }
}

/// Refused when `call` changes more paths than one entry may ([Refused::TooManyPaths]), or when its entry, with what undoes
/// it and `clocks` clocks, may be longer than [ENTRY_BYTES_MAX] ([Refused::EntryTooLong]): asked
/// before the model takes the call, for an entry applied and not written stops the open.
fn check_entry_fits(model: &ProjectModel, call: &CallOwned, clocks: usize) -> Result<(), StoreError> {
    // the slots after it state the place of the next: no open takes them past the last place
    model.check_place(model.next_place().saturating_add(1)).map_err(StoreError::Project)?;
    let edits = call.path_edits().len();
    if edits > EDIT_PATHS_MAX {
        return Err(StoreError::Refused(Refused::TooManyPaths { paths: edits, paths_max: EDIT_PATHS_MAX }));
    }
    let own = call.to_ww_bytes_owned().map_err(StoreError::Encode)?.len();
    let undo = model.undo_bytes_max(call).map_err(StoreError::Encode)?;
    let clocks = clocks.saturating_mul(ENTRY_CLOCK_BYTES);
    let parts = [own, undo, clocks, ENTRY_HEAD_BYTES, ENTRY_BLOCK_EXTRA_BYTES];
    let bytes = parts.into_iter().fold(0, usize::saturating_add);
    if bytes > ENTRY_BYTES_MAX {
        return Err(StoreError::Refused(Refused::EntryTooLong { bytes, bytes_max: ENTRY_BYTES_MAX }));
    }
    Ok(())
}

/// The facts track of run `run`, on `clock`.
fn facts_track(clock: ClockNum, run: RunId) -> TrackSpec<'static> {
    entry_track(clock, FACTS_TRACK, run.to_tape().0)
}

/// One record block holding `entry` on `track`.
fn entry_block(clock: ClockNum, track: TrackNum, entry: &EntryOwned) -> Result<Vec<u8>, StoreError> {
    let item = entry.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    let mut buf = vec![0u8; ENTRY_BYTES_MAX.min(item.len() + ENTRY_BLOCK_EXTRA_BYTES)];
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

/// The project in the file at `path`, its model and what its read passed over: the entries of the project track and
/// of every run's facts track applied in file order. A block that doesn't read costs the entries it held; an entry
/// the model refuses after it (a call about a run whose start was lost) is passed over too. Neither fails the read.
///
/// None for a project file whose first piece holds no entry: one torn before its [Create](CallOwned::Create) entry was
/// whole.
/// Refused unless a project whose file names base `named` is opened on `given`.
pub(crate) fn check_base(named: Option<ProjectId>, given: Option<ProjectId>) -> Result<(), StoreError> {
    if named == given {
        return Ok(());
    }
    Err(StoreError::Refused(Refused::Base { named, given }))
}

/// What [read_model] read of a project file.
pub(crate) struct ModelRead {
    project: ProjectId,
    pub(crate) model: ProjectModel,
    lost: EntriesLost,
    /// The slots at the chain's end, for an open to write
    known: Option<state::Known>,
    /// The newest piece of a project in a folder: its seq and when it starts ([PieceListed::first_wall])
    newest: Option<(u64, Option<Tick>)>,
    /// Where the newest piece holds bytes that are no block, before others that may be
    hole: Option<u64>,
    /// The wire version its project track states
    wire: Option<eventfull_core::WireVersion>,
    /// What a gather would gain the next opening of a project in one file; None for another
    gain: Option<gather::Gain>,
    /// For an open to write a project in one file: the tracks that only stream files define
    only_in_streams: stream_tracks::OnlyInStreams,
}

/// What an open does with the entries it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadFor {
    /// The state is all it needs
    State,
    /// It writes on: it has to know every slot in the file ([state::Known])
    Writing,
}

/// A reader of the entries of the project in folder `path`, of id `project`, from its newest piece holding one, with
/// where an open starts there: the pieces before it are not read, the slots stand for them (CORE-165). None for a
/// project in one file, and where that piece can't start from whole slots: then the whole chain is read.
fn newest_entries(path: &Path, project: ProjectId, open: &Arc<OpenFiles>) -> Result<Option<(HeldEntries, Start)>, StoreError> {
    use crate::sources::{FolderChain, ProjectPieces};
    if !open.through().is_dir(path) {
        return Ok(None);
    }
    let files = open.through().pieces(path).map_err(crate::error::fs_err)?;
    let reader = |seqs| -> Result<_, StoreError> {
        let chain = FolderChain::within(path.to_path_buf(), Arc::clone(open), None, seqs)?;
        entries_held(ProjectPieces::Folder(chain))
    };
    for f in files.iter().rev() {
        // the pieces after this one hold no entry; one that doesn't read is left to the read of the whole chain
        let r = match reader(f.seq..=u64::MAX) {
            Ok(r) => r,
            Err(e) if e.is_away() => return Err(e),
            Err(_) => return Ok(None),
        };
        if r.reader.entry_order().is_empty() {
            continue;
        }
        return Ok(state::start(&r.reader, project)?.map(|s| (r, s)));
    }
    Ok(None)
}

/// A reader of the entries of the project at `path` and where an open starts in them: from the newest piece of a
/// folder holding one when its slots are whole, else the whole chain, the start then still to find. The files are opened
/// through `open`.
fn entries_reader(path: &Path, open: &Arc<OpenFiles>) -> Result<(HeldEntries, Option<Start>), StoreError> {
    let newest = if open.through().is_dir(path) {
        newest_entries(path, file_project_in(&**open.through(), path)?, open)?
    } else {
        None
    };
    Ok(match newest {
        Some((r, s)) => (r, Some(s)),
        None => (entries_held(pieces_through(path, Arc::clone(open))?)?, None),
    })
}

/// The project file at `path` of `files` read by its entries; None for one torn before its first.
/// Fails when a project it names can't be resolved.
pub(crate) fn read_model(
    files: &Arc<dyn StoreFiles>,
    path: &Path,
    resolver: Option<&dyn Resolve>,
    read_for: ReadFor,
) -> Result<Option<ModelRead>, StoreError> {
    whole(read_entries(path, None, resolver, read_for, &open_files_over(files))?)
}

/// What a read of the entries read, or the first resolution of it that failed.
fn whole(read: Option<(ModelRead, Failed)>) -> Result<Option<ModelRead>, StoreError> {
    let Some((read, failed)) = read else {
        return Ok(None);
    };
    match failed.into_values().next() {
        Some(e) => Err(e),
        None => Ok(Some(read)),
    }
}

/// [read_model] on base `given` when given, with the resolutions that failed beside it, the files opened through `open`.
fn read_entries(
    path: &Path,
    given: Option<ProjectId>,
    resolver: Option<&dyn Resolve>,
    read_for: ReadFor,
    open: &Arc<OpenFiles>,
) -> Result<Option<(ModelRead, Failed)>, StoreError> {
    let (held, newest) = entries_reader(path, open)?;
    let newest_piece = if open.through().is_dir(path) {
        pieces::newest_start(&held.reader)
    } else {
        None
    };
    // an entry that is away is not a lost one
    let newest = newest.or_else(|| held.index.as_ref()?.tail_start().cloned());
    let mut read = away::whole(|| read_chain(&held.reader, newest, given, resolver, read_for))?;
    let mut index = held.index.clone();
    if let (Some(i), Some(file)) = (&held.index, &held.file)
        && i.is_tail()
        && read.as_ref().is_none_or(|(read, _)| !read.lost.is_empty())
    {
        // something at the tail doesn't check: the whole file says what
        let whole = i.whole(file)?;
        let r = entries_of(path, open, &whole)?;
        read = away::whole(|| read_chain(&r, None, given, resolver, read_for))?;
        index = Some(whole);
    }
    Ok(read.map(|(read, failed)| {
        let gain = index.as_ref().and_then(|i| gather::Gain::of(i, &read));
        let written_on = index.filter(|_| read_for == ReadFor::Writing && open.through().is_file_system());
        let only_in_streams = written_on.map(|i| stream_tracks::only_in_streams(&i, &read)).unwrap_or_default();
        (ModelRead { newest: newest_piece, gain, only_in_streams, ..read }, failed)
    }))
}

/// [read_entries] of the pieces `r` reads, from `newest` where it is known where an open starts in them.
fn read_chain(
    r: &ChainReader<crate::sources::ProjectPieces>,
    newest: Option<Start>,
    given: Option<ProjectId>,
    resolver: Option<&dyn Resolve>,
    read_for: ReadFor,
) -> Result<Option<(ModelRead, Failed)>, StoreError> {
    let hole = r.pieces().end().checked_sub(1).and_then(|k| r.piece_info(k)).and_then(|p| p.cut);
    let owner = r
        .piece_info(r.pieces().first())
        .and_then(crate::read::piece_owner)
        .ok_or(StoreError::Refused(Refused::NotAProject))?;
    let id = ProjectId::from_tape(&owner).ok_or(StoreError::Refused(Refused::NotAProject))?;
    if r.described().entry_track(PROJECT_TRACK).is_none() {
        return if !r.holds_first_piece() {
            // a project trimmed or dropped up to here: its id is in the head, what it holds was in the pieces gone
            Err(StoreError::Refused(Refused::StateNotHeld))
        } else if r.entry_order().is_empty() && r.pieces().len() == 1 {
            Ok(None)
        } else {
            Err(StoreError::Refused(Refused::NotAProject))
        };
    }
    // from the slots before the newest piece holding entries, or every entry from the project's first
    let start = match newest {
        Some(s) => Some(s),
        None => state::start(r, id)?,
    };
    let start = match start {
        Some(s) => s,
        None if r.holds_first_piece() => Start::first(id),
        None => return Err(StoreError::Refused(Refused::StateNotHeld)),
    };
    let mut read = replay(r, (start, None), given, resolver)?;
    // an entry that takes back one before the slots ([history]) needs them all
    let reaches = |(_, why): &(Tick, LostEntry)| {
        matches!(
            why,
            LostEntry::Refused(eventfull_core::Refusal::Missing(eventfull_core::Missing::BeforeSnapshot(_)))
        )
    };
    if read.refused.iter().any(reaches) && r.holds_first_piece() {
        let whole = replay(r, (Start::first(id), None), given, resolver)?;
        if whole.refused.is_empty() && whole.missing.is_empty() {
            read = whole;
        }
    }
    read.missed(state::applied_at_end(r)?);
    if !r.has_lost_data() {
        read.passed_over_alone(|place| state::is_passed_over(r, place))?;
    }
    let mut lost = EntriesLost {
        damage: r.data_damage(),
        indexes: r.index_damage(),
        missing: read.missing,
        refused: read.refused,
        from_slots: false,
        kept_clocks: 0,
        slots: 0,
    };
    // entries lost: the slots at the chain's end hold what they did, put by the writer that made them. Without these
    // slots a write would put the poorer model's in their place, and the calls would be gone from the state for good
    if (!lost.missing.is_empty() || !lost.refused.is_empty())
        && let Some(end) = state::end(r, id)?
    {
        let again = replay(r, (end, None), given, resolver)?;
        if again.missing.is_empty() && again.refused.is_empty() {
            (read.model, read.failed) = (again.model, again.failed);
            lost.from_slots = true;
        }
    }
    lost.kept_clocks = read.model.kept_clocks_over();
    lost.slots = read.model.slots_left_out();
    let known = match read_for {
        ReadFor::State => None,
        ReadFor::Writing => Some(state::known_at_end(r, &read.model)?),
    };
    let wire = r.described().entry_track_wire(PROJECT_TRACK);
    Ok(Some((
        ModelRead {
            project: id,
            model: read.model,
            lost,
            known,
            newest: None,
            hole,
            wire,
            gain: None,
            only_in_streams: stream_tracks::OnlyInStreams::new(),
        },
        read.failed,
    )))
}

/// What [replay] made of a project's entries.
struct Replayed {
    model: ProjectModel,
    /// The places no entry read states, those of entries that don't decode among them.
    missing: Vec<core::ops::Range<u64>>,
    /// The places of the entries that start an open after places missing.
    opens: BTreeSet<u64>,
    refused: Vec<(Tick, LostEntry)>,
    failed: Failed,
}

impl Replayed {
    /// The next entry, or the slots at the chain's end, are at place `next`: the places before it not passed yet have
    /// no entry that reads.
    fn missed(&mut self, next: Option<u64>) {
        let at = self.model.next_place();
        if let Some(next) = next.filter(|n| *n > at) {
            self.missing.push(at..next);
        }
    }

    /// Take as not missing the places that an open passed over, for what bytes that didn't read then may have held
    /// ([lost_places]): every byte reads now, so that the entries found are all there were. `is_passed_over` says whether the
    /// slots before an open's first entry, at the place given, count fewer entries than it does.
    fn passed_over_alone(&mut self, is_passed_over: impl Fn(u64) -> Result<bool, StoreError>) -> Result<(), StoreError> {
        for place in std::mem::take(&mut self.opens) {
            if is_passed_over(place)? {
                self.missing.retain(|m| m.end != place);
            }
        }
        Ok(())
    }
}

/// Apply the entries of the chain `r` from `start` on, in file order, to its model: those before place `until` when given.
fn replay(
    r: &ChainReader<crate::sources::ProjectPieces>,
    (start, until): (Start, Option<u64>),
    given: Option<ProjectId>,
    resolver: Option<&dyn Resolve>,
) -> Result<Replayed, StoreError> {
    let Start { model, applied, order, mut next } = start;
    let mut read = Replayed {
        model,
        missing: Vec::new(),
        opens: BTreeSet::new(),
        refused: Vec::new(),
        failed: Failed::new(),
    };
    if applied > 0 {
        if given.is_some() {
            check_base(read.model.base(), given)?;
        }
        offer_slots(&mut read.model, resolver, &mut read.failed);
    }
    for &track in r.entry_order().get(order..).unwrap_or_default() {
        let n = next.entry(track).or_insert(0);
        let (wall, bytes) = r.records(track).get(*n).ok_or(StoreError::Refused(Refused::NotAProject))?;
        *n += 1;
        let entry = match EntryOwned::from_ww_bytes_owned(bytes) {
            Ok(entry) => entry,
            Err(e) => {
                read.refused.push((Tick(*wall), LostEntry::Unread(e.to_string())));
                continue;
            }
        };
        match entry.place {
            // taken by the slots
            Some(p) if p < applied => continue,
            Some(p) if until.is_some_and(|until| p >= until) => break,
            None if applied > 0 => continue,
            Some(p) => {
                if let Err(why) = read.model.check_place(p) {
                    read.refused.push((Tick(*wall), LostEntry::Refused(why)));
                    continue;
                }
                if p > read.model.next_place() && matches!(entry.call, CallOwned::Opened(_)) {
                    read.opens.insert(p);
                }
                read.missed(Some(p));
                read.model.pass_to(p);
            }
            None => {}
        }
        if let CallOwned::Create(c) = &entry.call
            && given.is_some()
        {
            // a base given that is not the one it names is refused before the one it names is looked for
            check_base(c.base, given)?;
        }
        offer_noted(&mut read.model, &entry.call, resolver, &mut read.failed);
        if let Err(why) = read.model.apply_written(Tick(*wall), &entry) {
            read.refused.push((Tick(*wall), LostEntry::Refused(why)));
        }
        if let Some(p) = entry.place {
            read.model.pass_to(p + 1);
        }
    }
    Ok(read)
}

/// The copies of referenced projects that the project file at `path` of `files` lays beside it, by project: the runs each holds
/// ([Absorb](eventfull_core::Absorb)), the newest of a project in force. Read before its entries are applied: the
/// references they make are looked for in the copies first.
pub(crate) fn copies_named(files: &Arc<dyn StoreFiles>, path: &Path) -> Result<BTreeMap<ProjectId, BTreeSet<RunId>>, StoreError> {
    let (held, newest) = entries_reader(path, &open_files_over(files))?;
    let r = &held.reader;
    let mut copies = BTreeMap::new();
    let Some(track) = r.described().entry_track(PROJECT_TRACK) else {
        return Ok(copies);
    };
    // the copies the slots name, then the entries after them: those before may be gone (CORE-165)
    let id = r
        .piece_info(r.pieces().first())
        .and_then(crate::read::piece_owner)
        .and_then(|o| ProjectId::from_tape(&o));
    let start = match newest {
        Some(s) => Some(s),
        None => id.map(|id| state::start(r, id)).transpose()?.flatten(),
    };
    let applied = match start {
        Some(s) => {
            copies.extend(s.model.state.absorbed.iter().map(|(p, a)| (*p, a.runs.clone())));
            s.applied
        }
        None => 0,
    };
    for (_, bytes) in r.records(track) {
        // an entry that doesn't read is the model's to report
        if let Ok(EntryOwned { call: CallOwned::Absorb(a), place, .. }) = EntryOwned::from_ww_bytes_owned(bytes)
            && place.map_or(applied == 0, |p| p >= applied)
        {
            copies.insert(a.project, a.runs.into_iter().collect());
        }
    }
    Ok(copies)
}

/// The hash of each entry of the project file at `path` of `files`, in file order: a copy of a project is one of another when
/// the other's entries are the first of its own ([Store::transfer](crate::Store::transfer)).
pub(crate) fn entry_digests(files: &Arc<dyn StoreFiles>, path: &Path) -> Result<Vec<[u8; 32]>, StoreError> {
    let r = entries_through(files, path)?;
    let mut next: BTreeMap<u32, usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(r.entry_order().len());
    for &track in r.entry_order() {
        let n = next.entry(track).or_insert(0);
        let (wall, bytes) = r.records(track).get(*n).ok_or(StoreError::Refused(Refused::NotAProject))?;
        *n += 1;
        let mut h = blake3::Hasher::new();
        h.update(&wall.to_le_bytes());
        h.update(bytes);
        out.push(*h.finalize().as_bytes());
    }
    Ok(out)
}

/// Bytes of a project file's start read for its id, and at most so many after the first piece's head when that is longer.
///
/// They hold the head, then the definition blocks before the first record. A head has a row of 96 bytes for each track of
/// the pieces before it, so that one cut late in a long project is hundreds of KiB, at most [PIECE_HEAD_BYTES_MAX].
pub const HEAD_BYTES_MAX: u64 = 64 << 10;

/// Bytes of a first piece's head read at most: as long as ww_tape writes one, some 700,000 tracks.
pub const PIECE_HEAD_BYTES_MAX: u64 = ww_tape::MAX_BLOCK_LEN as u64;

/// Bytes of a project file's start that say its id, by its first bytes `start`: [HEAD_BYTES_MAX], and the whole head block
/// before them when that is as long or longer.
fn head_bytes(start: &[u8]) -> Result<u64, StoreError> {
    let head = match ww_tape::block_len(start) {
        Ok(len) => len as u64,
        Err(ww_tape::BlockError::BadLength(len)) if u64::from(len) > PIECE_HEAD_BYTES_MAX => {
            let (bytes, max) = (u64::from(len), PIECE_HEAD_BYTES_MAX);
            return Err(StoreError::Refused(Refused::PieceHeadAboveMax { bytes, max }));
        }
        // no head: what the bytes are is said by [head_project]
        Err(_) => 0,
    };
    Ok(if head < HEAD_BYTES_MAX {
        HEAD_BYTES_MAX
    } else {
        head.saturating_add(HEAD_BYTES_MAX)
    })
}

/// Where the project at `path` of `files` keeps its pieces: a folder of piece files when `path` is a folder, else its file.
pub(crate) fn home_at(files: &Arc<dyn StoreFiles>, path: &Path, marks: Marks) -> Home {
    if files.is_dir(path) {
        Home::Pieces(crate::live::FolderPieces::new(Arc::clone(files), path.to_path_buf(), marks))
    } else {
        Home::File(path.to_path_buf())
    }
}

/// A reader of the entries of the project at `path`.
pub(crate) fn entries_at(path: &Path) -> Result<ChainReader<crate::sources::ProjectPieces>, StoreError> {
    entries_in(entry_pieces(path)?)
}

/// [entries_at] of the project at `path` of `files`.
pub(crate) fn entries_through(files: &Arc<dyn StoreFiles>, path: &Path) -> Result<ChainReader<crate::sources::ProjectPieces>, StoreError> {
    entries_in(pieces_through(path, open_files_over(files))?)
}

/// A reader of the entries in `pieces`, a project's, their indexes shared with the process's other readers.
fn entries_in(pieces: crate::sources::ProjectPieces) -> Result<ChainReader<crate::sources::ProjectPieces>, StoreError> {
    let only = only_file(&pieces);
    let _hold = only.as_ref().map(|f| f.hold());
    let mut indexes = project_index::indexes_of(&pieces, false);
    if let (Some(file), [Some(index)]) = (&only, indexes.as_mut_slice()) {
        *index = index.whole(file)?;
    }
    ChainReader::open_indexed(pieces, ReadMode::Prefix, TrackOwner::Entries, &indexes)
}

/// A reader of the entries of the project file at `path`, opened through `open`, by its index `index`.
fn entries_of(
    path: &Path,
    open: &Arc<OpenFiles>,
    index: &Arc<ProjectIndex>,
) -> Result<ChainReader<crate::sources::ProjectPieces>, StoreError> {
    let pieces = pieces_through(path, Arc::clone(open))?;
    ChainReader::open_indexed(pieces, ReadMode::Prefix, TrackOwner::Entries, &[Some(Arc::clone(index))])
}

/// Whether the entries of the chain `r` say all an opening needs, its older pieces' records left out: it starts from whole
/// slots before the newest piece's first entry, with every run of the project closed there. The model it starts from.
fn start_with_all_closed<P: PieceSources>(r: &ChainReader<P>) -> Result<Option<Start>, StoreError> {
    let owner = r.piece_info(r.pieces().first()).and_then(crate::read::piece_owner);
    let Some(id) = owner.and_then(|o| ProjectId::from_tape(&o)) else {
        return Ok(None);
    };
    if r.entry_order().is_empty() {
        return Ok(None);
    }
    let start = away::whole(|| state::start(r, id))?;
    let closed = |m: &ProjectModel| m.state.runs.iter().all(|(run, r)| r.is_closed() || m.is_foreign(*run));
    Ok(start.filter(|s| closed(&s.model)))
}

/// Where an opening from the newest piece starts, by the index `index` of the file `source`. None where it doesn't read: the
/// whole file says why.
pub(crate) fn tail_start<P: PieceSources>(source: P, index: &Arc<ProjectIndex>) -> Result<Option<Start>, StoreError> {
    let read = ChainReader::open_indexed(source, ReadMode::Prefix, TrackOwner::Entries, &[Some(Arc::clone(index))]);
    match read.and_then(|r| start_with_all_closed(&r)) {
        Ok(start) => Ok(start),
        Err(e) if e.is_away() => Err(e),
        Err(_) => Ok(None),
    }
}

/// The file of `pieces` when they are one file: held from its index on, a reader takes the blocks the index read.
fn only_file(pieces: &crate::sources::ProjectPieces) -> Option<Arc<crate::sources::PieceFile>> {
    (pieces.paths().len() == 1).then(|| pieces.file(pieces.first())).flatten()
}

/// A reader of a project's entries for a read of its state too: the blocks of the entries and slots of a project in one
/// file are read before it, in file order, and kept while it lives.
struct HeldEntries {
    reader: ChainReader<crate::sources::ProjectPieces>,
    /// The project's one file and its index
    file: Option<Arc<crate::sources::PieceFile>>,
    index: Option<Arc<ProjectIndex>>,
    _hold: Option<crate::file_hold::Hold>,
}

/// [entries_in] with the blocks of the state kept too, the entries of older pieces left out where the newest stands for them.
fn entries_held(pieces: crate::sources::ProjectPieces) -> Result<HeldEntries, StoreError> {
    let only = only_file(&pieces);
    let hold = only.as_ref().map(|f| f.hold());
    let indexes = project_index::indexes_of(&pieces, false);
    if let (Some(file), [Some(index)]) = (&only, indexes.as_slice()) {
        file.read_ahead(index.shared_blocks());
    }
    let reader = ChainReader::open_indexed(pieces, ReadMode::Prefix, TrackOwner::Entries, &indexes)?;
    let index = indexes.into_iter().next().flatten().filter(|_| only.is_some());
    Ok(HeldEntries { reader, file: only, index, _hold: hold })
}

/// The pieces of the project at `path`, read for its entries: its file, or the piece files of its folder held now.
pub(crate) fn entry_pieces(path: &Path) -> Result<crate::sources::ProjectPieces, StoreError> {
    pieces_through(path, OpenFiles::new(crate::sources::OPEN_FILES_MAX))
}

/// [entry_pieces] opened through `open`.
fn pieces_through(path: &Path, open: Arc<OpenFiles>) -> Result<crate::sources::ProjectPieces, StoreError> {
    Ok(if open.through().is_dir(path) {
        crate::sources::ProjectPieces::Folder(crate::sources::FolderChain::new(path.to_path_buf(), open, None)?)
    } else {
        crate::sources::ProjectPieces::File(PieceFiles::new(vec![path.to_path_buf()], open))
    })
}

/// The pieces of the project at `path` of `files` and its indexes that don't read: every index is read whole, no data is.
/// The source of each is its file's place among those held.
pub(crate) fn structure_of(files: &Arc<dyn StoreFiles>, path: &Path) -> Result<crate::gaps::Structure, StoreError> {
    let open = open_files_over(files);
    let paths = if files.is_dir(path) {
        files.pieces(path).map_err(crate::error::fs_err)?.into_iter().map(|f| f.path).collect()
    } else {
        vec![path.to_path_buf()]
    };
    let mut out = crate::gaps::Structure::default();
    for (i, path) in paths.iter().enumerate() {
        crate::read::structure_of(&*open.get(path)?, i, &mut out)?;
    }
    out.files = Some((open, paths));
    Ok(out)
}

/// The label of the newest piece file in the project's folder at `dir`: the label in force, for the pieces a resume
/// cuts next.
fn last_label(dir: &Path) -> Result<Option<String>, StoreError> {
    let files = ww_tape_fs::chain::piece_files(dir).map_err(crate::error::fs_err)?;
    Ok(files.into_iter().last().and_then(|f| f.label))
}

/// The file holding the first piece held of the project at `path` of `files`: its file, or the lowest piece file of its folder.
fn first_piece_file(files: &dyn StoreFiles, path: &Path) -> Result<PathBuf, StoreError> {
    if !files.is_dir(path) {
        return Ok(path.to_path_buf());
    }
    let files = files.pieces(path).map_err(crate::error::fs_err)?;
    files.into_iter().next().map(|f| f.path).ok_or(StoreError::Refused(Refused::NotAProject))
}

/// The file holding the newest piece of the project at `path` of `files`: its file, or the last piece file of its folder.
fn newest_piece_file(files: &dyn StoreFiles, path: &Path) -> Result<PathBuf, StoreError> {
    if !files.is_dir(path) {
        return Ok(path.to_path_buf());
    }
    let files = files.pieces(path).map_err(crate::error::fs_err)?;
    files.into_iter().next_back().map(|f| f.path).ok_or(StoreError::Refused(Refused::NotAProject))
}

/// The project whose file is at `path`, from its start alone ([ProjectFile::read_id]); for a folder of piece files, from
/// its first piece file's.
fn file_project(path: &Path) -> Result<ProjectId, StoreError> {
    file_project_in(&FileSystem, path)
}

/// [file_project] of the project at `path` of `files`.
fn file_project_in(files: &dyn StoreFiles, path: &Path) -> Result<ProjectId, StoreError> {
    use std::io::Read;
    let path = &first_piece_file(files, path)?;
    let mut file = files.reader(path).map_err(crate::error::io("open the project file", path))?;
    let mut buf = Vec::new();
    let mut read_to = |len: u64, buf: &mut Vec<u8>| {
        let more = len.saturating_sub(buf.len() as u64);
        let read = (&mut file).take(more).read_to_end(buf);
        read.map_err(crate::error::io("read the project file's head", path))
    };
    read_to(HEAD_BYTES_MAX, &mut buf)?;
    let len = head_bytes(&buf)?;
    read_to(len, &mut buf)?;
    head_project(&buf)
}

/// The project the start of a project file `bytes` names: the owner of its first block, the first piece's head, then
/// the wire of `eventfull_core`'s types the definitions after it state (the project track's), which come before any
/// record of a track. A good first block of another ww_tape format is [Refused::OtherFormat]: its head doesn't read here.
fn head_project(bytes: &[u8]) -> Result<ProjectId, StoreError> {
    let head_len = ww_tape::block_len(bytes).ok();
    let first = head_len.and_then(|len| bytes.get(..len)).and_then(|bytes| ww_tape::Block::read(bytes).ok());
    if let Some(version) = first.map(|b| b.version).filter(|v| *v != ww_tape::VERSION) {
        return Err(StoreError::Refused(Refused::OtherFormat { version }));
    }
    let head = first.and_then(|block| ww_tape::piece::PieceHeadBlock::read(&block).ok().map(|h| h.head()));
    let (Some(id), Some(mut at)) = (head.and_then(|h| ProjectId::from_tape(&h.ident.owner)), head_len) else {
        return Err(StoreError::Refused(Refused::NotAProject));
    };
    let mut decoded = Vec::new();
    let mut stated = false;
    // a block not yet whole ends the walk: the writer is still putting the definitions after the head
    while let Some(block) = bytes
        .get(at..)
        .and_then(|rest| rest.get(..ww_tape::block_len(rest).ok()?))
        .and_then(|bytes| ww_tape::Block::read(bytes).ok())
    {
        at += block.len();
        if !block.body_known() {
            continue;
        }
        let block = block.decode(&mut decoded).map_err(StoreError::Block)?;
        for record in block.records() {
            let record = record.map_err(StoreError::Block)?;
            if !record.track.is_definitions() {
                // the project track is defined before its first record: a file of none states no wire
                let none = Refused::WireLine {
                    krate: eventfull_core::crate_version().crate_id,
                    file: None,
                    reads: eventfull_core::VERSION,
                };
                return if stated { Ok(id) } else { Err(StoreError::Refused(none)) };
            }
            let Ok(d) = ww_tape::DescribeOwned::from_ww_bytes_owned(record.item) else {
                continue;
            };
            stated |= crate::describe::own_wire(&d).map_err(StoreError::Refused)?.is_some();
        }
    }
    Ok(id)
}

/// A call and the clocks its entry keeps ([Entry::clocks](eventfull_core::Entry::clocks)).
struct Keeping {
    call: CallOwned,
    clocks: Vec<KeptClock>,
}

impl From<CallOwned> for Keeping {
    fn from(call: CallOwned) -> Self {
        Self { call, clocks: Vec::new() }
    }
}

/// Why [ProjectFile::call_made_as] made no call.
#[derive(Debug)]
pub enum CallMadeError<E> {
    /// The maker made none, and why.
    Maker(E),
    /// The project refused or vetoed the call made.
    Store(StoreError),
}

impl<E: core::fmt::Display> core::fmt::Display for CallMadeError<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Maker(e) => write!(f, "making the call: {e}"),
            Self::Store(e) => write!(f, "{e}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for CallMadeError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Maker(e) => Some(e),
            Self::Store(e) => Some(e),
        }
    }
}

/// What an open of a project file passed over ([ProjectFile::lost]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntriesLost {
    /// Blocks of the file that didn't read: the entries they held are lost.
    pub damage: Vec<crate::read::Damage>,
    /// Indexes and closes of the file that didn't read, no data among them: a scan found what they listed, so nothing
    /// is lost for them, and [Self::is_empty] counts them not. The project is damaged all the same, and a scan makes
    /// its opens longer; a [compact](crate::Store::compact) writes the indexes again. An open leaves pages unread that
    /// list chunks, summaries or puts of states: damage in these alone is not told here, but by a
    /// [check](crate::check::check).
    pub indexes: Vec<crate::read::Damage>,
    /// Places among the project's entries ([Entry::place](eventfull_core::Entry)) that no entry read has: calls made
    /// whose entries the file lacks, or that didn't read.
    pub missing: Vec<core::ops::Range<u64>>,
    /// Entries that read but were not applied, by wall time, in file order.
    pub refused: Vec<(Tick, LostEntry)>,
    /// The project's state was taken from the slots its writer kept beside the entries (CORE-165), which hold what the
    /// lost ones did as far as that writer knew them. An undo of a call before them is refused. False with entries
    /// missing or refused: the state lacks what they did, and a write or cut keeps it so; the file keeps every entry
    /// it has.
    pub from_slots: bool,
    /// Clocks of runs past [KEPT_CLOCKS_MAX](eventfull_core::KEPT_CLOCKS_MAX) of one run, which the file keeps for
    /// its marks: not taken. A mark on one is on what its run says itself, else on no clock known.
    pub kept_clocks: u64,
    /// Slots of the project's state that did not read or broke a rule, in a file whose first pieces are gone: what they
    /// held is not in the state, the rest of it is. With the first piece held the entries give the state instead.
    pub slots: u64,
}

impl EntriesLost {
    /// Whether the open passed over nothing.
    pub fn is_empty(&self) -> bool {
        self.damage.is_empty() && self.missing.is_empty() && self.refused.is_empty() && self.kept_clocks == 0 && self.slots == 0
    }
}

/// Part of a run that an open's recovery could not take back ([ProjectFile::holes]).
#[derive(Debug)]
pub struct RunHole {
    pub run: RunId,
    /// What failed.
    pub why: StoreError,
}

/// Why an entry that read was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LostEntry {
    /// Its bytes don't decode as an entry.
    Unread(String),
    /// The model refused its call: it names a run, put or item whose entry was lost.
    Refused(eventfull_core::Refusal),
}

/// 16 random bytes.
fn random_id() -> [u8; 16] {
    let mut b = [0u8; 16];
    let (lo, hi) = b.split_at_mut(8);
    lo.copy_from_slice(&crate::write::unique_nonce().to_le_bytes());
    hi.copy_from_slice(&crate::write::unique_nonce().to_le_bytes());
    b
}

pub(crate) mod attachments;
pub(crate) mod blob_parts;
mod bytes;
mod bytes_told;
mod close_windows;
pub(crate) mod compact;
mod ends;
mod gather;
mod held;
mod history;
pub mod hook;
pub(crate) mod judge_marks;
pub(crate) mod judges;
pub(crate) mod keep_apply;
pub(crate) mod keep_beside;
pub(crate) mod keep_window;
mod lost_in_memory;
mod lost_places;
mod next_item;
mod one_describe;
mod together;
mod torn_piece;
pub(crate) mod touched;
pub use compact::COMPACT_ADJUSTED;
pub(crate) mod folder_again;
pub(crate) mod memory;
pub(crate) mod memory_tracks;
pub(crate) mod old_cuts;
pub(crate) mod overview_make;
pub(crate) mod own_chains;
pub(crate) mod own_copy;
pub(crate) mod own_files;
pub(crate) mod piece_deleter;
mod pieces;
pub(crate) mod state;
pub use memory_tracks::MEMORY_TRACKS_BYTES_DEFAULT;
pub(crate) use state::Start;
pub(crate) use state::{head_applied, model_before, model_held, state_id};
pub(crate) mod resume;
pub(crate) mod run;
mod run_file;
pub(crate) mod runs_to_remove;
pub(crate) mod shared_bound;
pub(crate) mod spill;
pub(crate) mod stream_tracks;
pub(crate) mod told_logs;
mod torn_pieces;
mod unsaved;
pub use run_file::RunFile;
#[cfg(test)]
pub(crate) mod unit_projects;

#[cfg(test)]
mod tests;
