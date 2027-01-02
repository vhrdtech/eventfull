//! Why writing or reading a run failed.

use std::path::PathBuf;

use eventfull_core::{RunId, TrackId};
use eventfull_time::{ClockError, ClockKey};

/// Why writing or reading a run failed.
#[derive(Debug)]
pub enum StoreError {
    /// A file system call failed, on `path`, while doing `what`.
    Io {
        what: &'static str,
        path: PathBuf,
        error: std::io::Error,
    },
    /// The tape writer of a run's chain failed; the run takes no more items.
    Write(ww_tape::WriteError<crate::sink::SinkError>),
    /// The writing thread of a project file refused a unit or failed; once failed, the project takes no more.
    Mux(ww_tape_mux::MuxError<crate::sink::SinkError>),
    /// A chunk sent to a project file's writing thread was not placed.
    Unplaced(ww_tape_mux::Unplaced),
    /// The project refused a call: it breaks a rule of the project's state.
    Project(eventfull_core::Refusal),
    /// No clock map brings a judge's tick to its track's clock ([Store::add_judge_on](crate::Store::add_judge_on)).
    NoRoute(crate::RouteRefused),
    /// The tape writer of the store's journal failed.
    Journal(ww_tape::WriteError<ww_tape_fs::FsError>),
    /// Reading a tape piece failed.
    Read(Box<dyn std::error::Error + Send + Sync>),
    /// Bytes of a file of another PC are not here yet, and the read did not wait ([ReadView::read](crate::ReadView::read)).
    /// They were asked for: the same read succeeds once they came. No damage, and nothing is kept of it.
    NotHere(crate::NotHere),
    /// The other PC gave nothing: not reached, refused, or too late for a read that waited. No damage, and nothing is kept
    /// of it: the next read asks again.
    Link(crate::LinkError),
    /// Run `run` is still being opened by a thread of the store, and the read did not wait
    /// ([RunOpener::read](crate::RunOpener::read)): the same read succeeds once it is open. Nothing is kept of it.
    Opening { run: eventfull_core::RunId },
    /// The writer a store's bytes were given to ([Store::write_file_bytes](crate::Store::write_file_bytes)) failed.
    Output(std::io::Error),
    /// Piece `piece` of a run kept in memory was dropped by its bound
    /// ([MemoryBound](crate::MemoryBound)), or one of a track let go of by its keep rule, in memory or in a file (CORE-277): what a
    /// reader held of it is no longer held, and a new look tells the hole.
    NoLongerHeld { piece: u64 },
    /// A block's records don't read.
    Block(ww_tape::BlockError),
    /// The describe set refused a record.
    Describe(ww_tape::DescribeError),
    /// A record doesn't encode or decode.
    Encode(shrink_wrap::Error),
    /// A ww_tape codec refused a chunk's columns, a summary or a series grid.
    Codec(CodecError),
    /// A clock record names a clock `eventfull_time` refuses.
    Clock(ClockError),
    /// A record block couldn't be made: a rule of ww_tape's block writer this crate broke.
    BlockWrite(BlockWriteError),
    /// The call breaks a rule of the writer or reader.
    Refused(Refused),
    /// A call on the runs of a store refused: pointers, deletion, gc, holds.
    Runs(RunRefused),
    /// A chunk a read needs doesn't read: its block is bad.
    Damaged(crate::read::Damage),
    /// A project this one rests on or references could not be resolved or copied.
    Reference(crate::references::ReferenceError),
    /// The project's state lacks calls the project holds, or can't be told whole: it is not rewritten from that state.
    State(Box<crate::check::StateRefused>),
    /// An edit puts a type at a path that the application does not take there ([RootTypes](crate::RootTypes)).
    PathType(Box<crate::PathTypeRefused>),
    /// The disk refused data that is in memory only as its run was closed: it stays there, and the run is not closed until the same
    /// close is called again and finds the room ([RunWriter::close](crate::RunWriter::close)).
    CloseWaits(Box<crate::CloseWaits>),
    /// The project needs of its reader what the host does not know, or the host states a need it does not list
    /// ([needs](crate::needs)).
    Needs(Box<crate::NeedsRefused>),
    /// The pieces a trim would leave don't open as the project, and why: nothing was removed
    /// ([ProjectFile::trim](crate::ProjectFile::trim)).
    TrimUnopened(Box<crate::TrimUnopened>),
}

impl StoreError {
    /// A read that failed with `e`: [Self::NotHere] or [Self::Link] when bytes of another PC are why, else [Self::Read].
    pub(crate) fn read(e: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::of_away(&e).unwrap_or_else(|| Self::Read(Box::new(e)))
    }

    /// [Self::NotHere] or [Self::Link] when bytes of another PC are why `e` came, however deep among its causes; None when they
    /// are not.
    pub fn of_away(e: &(dyn std::error::Error + 'static)) -> Option<Self> {
        crate::NotHere::of(e)
            .cloned()
            .map(Self::NotHere)
            .or_else(|| crate::LinkError::of(e).cloned().map(Self::Link))
    }

    /// A look at `path` that failed while doing `what`.
    pub fn looking(what: &'static str, path: &std::path::Path, error: std::io::Error) -> Self {
        io(what, path)(error)
    }

    /// Whether the read failed for bytes of another PC alone ([Self::NotHere], [Self::Link]) or for a run that is still
    /// being opened ([Self::Opening]): it says nothing of the file, and the same read may succeed later.
    #[must_use]
    pub fn is_away(&self) -> bool {
        matches!(self, Self::NotHere(_) | Self::Link(_) | Self::Opening { .. })
    }

    /// Whether an open to write was refused as another writer has the project open.
    #[must_use]
    pub fn is_locked(&self) -> bool {
        let first: Option<&(dyn std::error::Error + 'static)> = Some(self);
        std::iter::successors(first, |e| e.source()).any(|e| matches!(e.downcast_ref(), Some(ww_tape_fs::FsError::Locked(_))))
    }

    /// Whether an open to write refused the project's newest piece for what lies past its last good end: damage, or a
    /// hole a power failure left before good blocks ([Outlasts::Process](crate::Outlasts::Process)). Nothing was
    /// changed. What lies before still reads, and a program that must go on begins another project.
    #[must_use]
    pub fn is_damaged_end(&self) -> bool {
        use ww_tape::{ReadError, ResumeError, WriteError};
        match self {
            Self::Refused(Refused::Hole { .. }) => true,
            Self::Mux(ww_tape_mux::MuxError::Start(WriteError::Resume(e))) => matches!(
                e,
                ResumeError::GoodBlockAfterCut { .. }
                    | ResumeError::HeadLost { .. }
                    | ResumeError::Damaged { .. }
                    | ResumeError::LookSpent { .. }
            ),
            Self::Mux(ww_tape_mux::MuxError::Start(WriteError::Read(e))) => matches!(e, ReadError::Block { .. } | ReadError::Index(_)),
            _ => false,
        }
    }
}

/// The first failure of steps that each go on after another's.
#[derive(Default)]
pub(crate) struct FirstError(Option<StoreError>);

impl FirstError {
    /// What `step` gave; its failure is kept when it is the first.
    pub(crate) fn of<T>(&mut self, step: Result<T, StoreError>) -> Option<T> {
        step.map_err(|e| self.0.get_or_insert(e)).ok()
    }

    /// Whether no step failed so far.
    pub(crate) fn is_none(&self) -> bool {
        self.0.is_none()
    }

    /// The failure kept.
    pub(crate) fn take(self) -> Option<StoreError> {
        self.0
    }
}

/// Why ww_tape's block writer refused a record block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockWriteError {
    /// The block couldn't start: its clocks or its buffer.
    Start(ww_tape::BlockStartError),
    /// A record was refused for another reason than a full block.
    Push(ww_tape::PushError),
}

impl From<ww_tape::BlockStartError> for StoreError {
    fn from(e: ww_tape::BlockStartError) -> Self {
        Self::BlockWrite(BlockWriteError::Start(e))
    }
}

/// A refused push as a store error: a full block is [Refused::TooMany], as a record too large for a block is.
pub(crate) fn push_error(e: ww_tape::PushError) -> StoreError {
    match e {
        ww_tape::PushError::Full => StoreError::Refused(Refused::TooMany),
        e => StoreError::BlockWrite(BlockWriteError::Push(e)),
    }
}

/// Why a ww_tape codec refused a chunk's columns, a summary or a series grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecError {
    /// A chunk's times don't encode.
    Times(ww_tape::times::EncodeError),
    /// A chunk's times don't read.
    TimesRead(ww_tape::times::TimesError),
    /// A chunk's payloads don't encode.
    Payloads(ww_tape::payloads::EncodeError),
    /// A chunk's payloads don't read.
    PayloadsRead(ww_tape::payloads::PayloadsError),
    /// A sample column doesn't encode or decode.
    Samples(ww_tape::SampleError),
    /// A series definition, grid or chunk breaks a rule of ww_tape's series.
    Series(ww_tape::SeriesError),
    /// A summary tree refused an item or couldn't write a block.
    Summary(ww_tape_summary::BuildError),
    /// A summary block doesn't read as the track's definition declares it.
    SummaryBlock(ww_tape::SummaryError),
    /// An event's record item doesn't encode or decode.
    EventRecord(ww_tape::EventRecordError),
    /// A chunk's relation values don't encode.
    Relation(ww_tape::times::EncodeError),
    /// A chunk's relation values don't read.
    RelationRead(ww_tape::times::TimesError),
    /// A grid's overview chunk doesn't read as its track's definition lays it out.
    Overview(ww_tape::OverviewError),
    /// A grid's open time steps make no overview.
    OpenOverview(ww_tape_summary::overview::OverviewError),
    /// The changes of a bank of digital signals don't go into a chunk.
    Levels(ww_tape::levels::LevelsPushError),
    /// A chunk of a bank of digital signals doesn't read back as it was made.
    LevelsRead(ww_tape::levels::LevelsReadError),
}

impl From<CodecError> for StoreError {
    fn from(e: CodecError) -> Self {
        Self::Codec(e)
    }
}

/// A call the writer or reader refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The run's folder is there already.
    Exists,
    /// The file is not a project file: its first piece's owner is not a project, or it has no project track
    /// though it holds the project's first piece ([Self::StateNotHeld] without it). A file
    /// torn inside its first block, the piece head, names no project: nothing of it can be recovered.
    NotAProject,
    /// The first block of the project file says it is `bytes` long, more than `max`, the longest head a piece has
    /// ([PIECE_HEAD_BYTES_MAX](crate::project::PIECE_HEAD_BYTES_MAX)): it is damaged, or no project file.
    PieceHeadAboveMax { bytes: u64, max: u64 },
    /// The newest piece of the project holds bytes at `offset` that are no block, before a good end: a page a power
    /// failure took, or damage. Written on, the project would read up to them only.
    Hole { offset: u64 },
    /// Track `track` of run `run` has both a stream file and a folder of piece files beside the project file
    /// ([stream_file](crate::layout::stream_file), [stream_folder](crate::layout::stream_folder)): which one holds it is not guessed. One of them
    /// was put there by something else than the store; once it is moved away the track opens.
    TwoPlaces {
        run: eventfull_core::RunId,
        track: eventfull_core::TrackId,
    },
    /// A run written into a project file asked for what its writer doesn't do there yet: `what`.
    NotInProject { what: &'static str },
    /// The project is closed: it takes no more calls, runs or items.
    ProjectClosed,
    /// An entry this open applied failed to be written: the open takes no more calls, as its model is ahead of its
    /// file. Opened again, the project reads what the file holds.
    EntryUnwritten,
    /// The project's state, which each piece carries, is at its limit
    /// ([ProjectOptions::state_bytes_max](crate::ProjectOptions::state_bytes_max), half of
    /// [ProjectOptions::index](crate::ProjectOptions::index)'s state entries): a call that adds to it is refused, nothing
    /// is changed, and the project stays open. What takes away and what a recording says of its run still goes on.
    StateFull {
        slots: u64,
        slots_max: u64,
        bytes: u64,
        bytes_max: u64,
    },
    /// The open left out `slots` slots of the project's state that did not read
    /// ([EntriesLost::slots](crate::project::EntriesLost::slots)): one may be a version of a path that names a table or bytes,
    /// or a put of a run, so `what`, which removes data that nothing is known to name or finds such data, does nothing.
    SlotsLeftOut { what: &'static str, slots: u64 },
    /// One call changes `paths` paths, or moves them, and one entry takes `paths_max`
    /// ([EDIT_PATHS_MAX](eventfull_core::EDIT_PATHS_MAX); a move changes each path twice): make it in parts.
    TooManyPaths { paths: usize, paths_max: usize },
    /// The entry of a call takes up to `bytes` with what undoes it, more than `bytes_max`
    /// ([ENTRY_BYTES_MAX](crate::project::ENTRY_BYTES_MAX)): make the change in parts, or put large values into blobs.
    EntryTooLong { bytes: usize, bytes_max: usize },
    /// The project is open to read ([Store::open_read](crate::Store::open_read)): it takes no calls, runs or items.
    ReadOnly,
    /// The store's files ([StoreOptions::files](crate::StoreOptions::files)) are `files`, not the file system: a project
    /// there is opened to read ([Store::open_read](crate::Store::open_read)), never to write.
    NotWritable { files: &'static str },
    /// The project file names base `named` and was opened on `given` (CORE-159): an overlay opens only on the project
    /// its [Create](eventfull_core::Create) names, a project of its own (`named` None) on none.
    Base {
        named: Option<eventfull_core::ProjectId>,
        given: Option<eventfull_core::ProjectId>,
    },
    /// The project's [CallHook](crate::CallHook) vetoed the call, and why.
    Vetoed { why: &'static str },
    /// The actor has no edit in force to undo.
    NothingToUndo,
    /// The actor has no undo to redo since its last edit.
    NothingToRedo,
    /// A clock with this key was added before.
    ClockTaken { key: ClockKey },
    /// No clock with this key was added.
    UnknownClock { key: ClockKey },
    /// The run that the clock is named by defines no such clock ([ClockNames](crate::ClockNames)).
    NoClock { clock: eventfull_core::ClockRef },
    /// Nothing can be saved on this clock: its run and key, by which it would be saved, mean another one that an entry put
    /// something on before. The run was taken again since, and defines the key otherwise.
    ClockDefinedAgain { clock: eventfull_core::ClockRef },
    /// A manual map segment of a pair with no current map whose clocks a path of maps joins already, or of a clock to
    /// itself: the map would close a loop ([ClockGraph::path](crate::ClockGraph::path) names the path).
    MapLoop { from: ClockKey, to: ClockKey },
    /// A map from or to a clock that counts places in an order ([Clock::places](eventfull_time::Clock::places)), not time.
    MapOfPlaces { clock: ClockKey },
    /// A read through a map from another clock than the track's ([TimelineTrack::items_through](crate::TimelineTrack::items_through)).
    MapFrom { track: ClockKey, map: ClockKey },
    /// No clock has this number.
    UnknownClockNumber { number: u32 },
    /// A map with an empty segment or one ww_tape can't hold.
    BadMap,
    /// An API bundle whose bytes don't have the hash it was given under, wire_weaver's ApiHash of them. Kept, it would take
    /// the place of the bundle of that hash for every run of the project.
    BundleHash,
    /// Track number 0, or a number or identity already used.
    TrackNumberTaken { number: u32 },
    /// No track of the kind the call is for has this number.
    UnknownTrack { number: u32 },
    /// A track definition whose kind the call isn't for: a series given as events, or the other way; or a state
    /// events track of spans or with flags, which a state record can't hold, or one asking for a chain of its own:
    /// its items are puts, in no chunk. A put by key on a track that is not keyed, and an item pushed without a key
    /// on a keyed one.
    WrongKind { number: u32 },
    /// Track `track` takes no keep rule here, and why.
    NoKeepRule {
        track: eventfull_core::TrackId,
        why: crate::NoKeepRule,
    },
    /// Track `track` takes no judge of that name, and why ([Store::add_judge](crate::Store::add_judge)).
    NoJudge {
        track: eventfull_core::TrackId,
        why: crate::NoJudge,
    },
    /// The run takes no more data: more than `wait_max` bytes of track `track` waited for a judge, and its keep rule says to stop
    /// then ([OnHungJudge::StopRecording](eventfull_core::OnHungJudge::StopRecording)). All that was taken is held; its close
    /// says [Abort](eventfull_core::Abort).
    StoppedForJudge {
        track: eventfull_core::TrackId,
        wait_max: exact_units::Bytes<u64>,
    },
    /// The run holds no track with this id.
    UnknownTrackId { id: eventfull_core::TrackId },
    /// The producer gave this track hints before: a track's hints are written once.
    HintedBefore { id: eventfull_core::TrackId },
    /// Hints for a track added before: they come before it, so no reader sees the track without them.
    HintAfterAdd { id: eventfull_core::TrackId },
    /// A producer's note on a track longer than [TRACK_NOTE_MAX](eventfull_core::TRACK_NOTE_MAX) bytes.
    NoteTooLong { track: eventfull_core::TrackId },
    /// A producer's origin of a track with more than [TRACK_ORIGIN_ROWS_MAX](eventfull_core::TRACK_ORIGIN_ROWS_MAX)
    /// rows, a name empty, given twice or longer than [TRACK_ORIGIN_NAME_MAX](eventfull_core::TRACK_ORIGIN_NAME_MAX)
    /// bytes, or a value longer than [TRACK_ORIGIN_VALUE_MAX](eventfull_core::TRACK_ORIGIN_VALUE_MAX).
    BadOrigin { track: eventfull_core::TrackId },
    /// An item or samples that break their track's rules.
    BadItem { track: u32, why: ItemRule },
    /// More clocks, tracks or items than the format numbers.
    TooMany,
    /// The run has [RunOptions::own_chains_max](crate::RunOptions::own_chains_max) tracks with a chain of
    /// their own already: each holds a file open.
    OwnChainsMax { max: u32 },
    /// The maps that took the place of another in the run would have more than
    /// [RunOptions::replaced_maps_bytes_max](crate::RunOptions::replaced_maps_bytes_max) bytes; the map before stays.
    MapsReplacedMax { max: u64 },
    /// A handle of this track is still out: a run finishes once every handle is dropped.
    TrackHeld { number: u32 },
    /// A reorder window above [REORDER_WINDOW_MAX](crate::write::REORDER_WINDOW_MAX).
    WindowAboveMax { window: u32, max: u32 },
    /// Summary blocks above [SUMMARY_BLOCK_BYTES_MAX](crate::write::SUMMARY_BLOCK_BYTES_MAX) bytes.
    SummaryBlockAboveMax { bytes: u32, max: u32 },
    /// The run's writer closed it: a handle still out refuses every call.
    Closed,
    /// Series track `track` of a reopened run is not yet told when its next sample is: [SeriesWriter::gap],
    /// [SeriesWriter::restart] or [SeriesWriter::continue_grid] first.
    ///
    /// [SeriesWriter::gap]: crate::SeriesWriter::gap
    /// [SeriesWriter::restart]: crate::SeriesWriter::restart
    /// [SeriesWriter::continue_grid]: crate::SeriesWriter::continue_grid
    NeedsTime { track: u32 },
    /// A call of the handle of bank `track` of digital signals ([BankWriter](crate::BankWriter)); nothing of it was taken.
    Bank { track: u32, why: crate::bank::BankRefused },
    /// A gap starting before `end`, where the sealed items of track `track` end
    /// ([EventsWriter::gap_over](crate::EventsWriter::gap_over)).
    GapOverItems { track: u32, end: i64 },
    /// A run kept in memory bounded below [MEMORY_BYTES_MIN](crate::MEMORY_BYTES_MIN).
    MemoryBoundTooSmall { bytes_max: u64 },
    /// A project file of `bytes` bytes given to open in memory
    /// ([Store::from_file_bytes](crate::Store::from_file_bytes)), above the bound.
    AboveMemoryBound { bytes: u64, bytes_max: u64 },
    /// The bytes of a project file hold a piece `seq` that doesn't follow the one before it, or a seq no project
    /// reaches.
    PieceSeq { seq: u64 },
    /// A project kept in memory doesn't take `what`: its ring frees its oldest bytes by its bound.
    /// A compact takes one whose every piece lies in the file it spilled to ([Store::spill](crate::Store::spill)).
    InMemory { what: &'static str },
    /// A project kept in memory whole ([WhenFull::Keep](crate::WhenFull::Keep)) holds its bound, `bytes_max`: it takes
    /// no more data until it spills ([Store::spill](crate::Store::spill)). One that drops its oldest pieces and keeps too
    /// many for a path says so by [RunRefused::KeptByPath].
    MemoryFull { bytes_max: u64 },
    /// The project's layout ([ProjectLayout](crate::ProjectLayout)) doesn't take `what`: a labelled cut or a trim
    /// of a project in one file, a compact or a copy of a project in piece files.
    Layout { what: &'static str },
    /// A call made only through its own API, `what`, which does more than write its entry.
    OwnApi { what: &'static str },
    /// An attachment of `bytes` bytes, above [AttachmentLimits::each](crate::AttachmentLimits::each), `max`.
    AttachmentAboveMax { bytes: u64, max: u64 },
    /// An attachment of `bytes` bytes in a project whose attachments take `held` bytes already, `max`
    /// ([AttachmentLimits::total](crate::AttachmentLimits::total)) at most. A [compact](crate::Store::compact) lets go
    /// of those nothing needs.
    AttachmentsFull { bytes: u64, held: u64, max: u64 },
    /// `max` attachments are being put already, each on a track of its own: put this one once one of them ends. One of the
    /// [BLOB_LANES_MAX](eventfull_core::BLOB_LANES_MAX) tracks stays free for a trim and for an edit that copies one.
    BlobLanesHeld { max: u16 },
    /// A compact of the project, or a trim of the pieces its first parts lay in, let go of an attachment still being put in
    /// parts ([BlobWriter](crate::BlobWriter)): nothing of it is stored, put it again.
    BlobLetGo,
    /// Neither the project nor one it references holds these bytes: never put, or let go since.
    NoAttachment { blob: eventfull_core::BlobRef },
    /// A piece to join into one file ([Store::join_pieces](crate::Store::join_pieces)), `seq`, does not end closed:
    /// its length is no multiple of [ww_tape::PIECE_ALIGN]. Or one before the last in the bytes of a project file
    /// ([Store::from_file_bytes](crate::Store::from_file_bytes)).
    PieceUnclosed { seq: u64 },
    /// A folder of pieces joined into one file ([Store::join_pieces](crate::Store::join_pieces)) whose file reads
    /// another project state than the folder.
    JoinedDiffers,
    /// A clock origin this reader doesn't know.
    UnknownOrigin,
    /// A run's parts of a track came out of order of first start: a part starting at `first` after one at `after`.
    /// The read that met it gives the same error from then on.
    PartsOutOfOrder { first: i64, after: i64 },
    /// A chunk decoded again for a read ([StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max)) no
    /// longer gives the item it stopped at, starting at `at`: its files changed under the read.
    PartChanged { at: i64 },
    /// A piece of ww_tape format `version`, not the one this build reads ([ww_tape::VERSION]).
    OtherFormat { version: u8 },
    /// A file holding values of crate `krate`'s types (`eventfull_core`) stored on wire `file`, as their track or typed
    /// item states it, which this build, of wire `reads`, doesn't read: of a newer revision (a newer eventfull reads
    /// it), another line, or the design line. None: the type states no wire version, as in files eventfull 0.61
    /// and earlier wrote. Never read in part, and never converted. For crate `ww_tape`, the tape's own line as its
    /// producer states it: a newer major line than ww_tape's [WIRE](ww_tape::WIRE) is refused, an older one reads.
    WireLine {
        krate: &'static str,
        file: Option<eventfull_core::WireVersion>,
        reads: eventfull_core::WireVersion,
    },
    /// A piece whose head or finish is a good block (its CRC holds) this build doesn't read as one (`error`): of
    /// ww_tape's layout before its format change (head rows of 96 bytes, finish rows of 136, index entries of 120;
    /// eventfull v0.12.17 and earlier wrote it), or damage the CRC missed. Never read in part.
    OtherLayout { error: ww_tape::IndexError },
    /// Reads on packed chunks need a track whose chunks follow each other in time; a backfill run's track is read
    /// with the timeline's [Cursor](crate::Cursor).
    UnorderedTrack { id: eventfull_core::TrackId },
    /// The run's index says other things of the chunk starting at `first_item` than another reader's of the same
    /// run did (a damaged index read after a good one, or a snapshot's): its verdicts would not be of one chunk.
    EntriesDiffer { id: eventfull_core::TrackId, first_item: u64 },
    /// A search for repeats refused ([repeating](crate::repeating)).
    Repeat(RepeatRefused),
    /// The track's items carry no value of relation `relation` (its place in the definition; `u16::MAX` for a relation
    /// the track doesn't have, by name).
    NoRelationValues { track: u32, relation: u16 },
    /// A lookup by relation value would scan `chunks` chunks of a part, above
    /// [RELATION_SCAN_CHUNKS_MAX](crate::read::RELATION_SCAN_CHUNKS_MAX): it is refused, never answered in part.
    ScanAboveMax { chunks: usize, max: usize },
    /// Recovering the run would write a chunk of track `track` whose newest value of relation `relation`, which never
    /// decreases, is in a chunk that doesn't read: ww_tape can't check the new chunk against it. A recovery that
    /// accepts the break goes on.
    RelationUnread { track: u32, relation: u16 },
    /// A relation target names run `run` (a run record's hash, [target_run](crate::read::target_run)), and
    /// `claimants` runs of the store have that record: which one it means is not known, and none is picked.
    AmbiguousTarget {
        run: [u8; crate::read::TARGET_RUN_LEN],
        claimants: usize,
    },
    /// An input refused, see [InputRefused](crate::input::InputRefused).
    Input(crate::input::InputRefused),
    /// Values of relation `relation` in the chunk starting at item `first_item` were salvaged in part: a lookup by
    /// value can't vouch for them.
    SuspectValues { relation: u16, first_item: u64 },
    /// A put or a deletion by key refused ([EventsWriter::put_key](crate::EventsWriter::put_key)).
    Keyed(KeyedRefused),
    /// The project's first pieces are gone and those held carry no whole state to open from (CORE-165): the
    /// newest piece holding entries has no slots before it that read, the entries after them start in a piece
    /// gone, or no piece held defines the project's track. The tracks' own data may be whole: what is missing is which runs
    /// there are and what the project says of them.
    StateNotHeld,
}

/// Why a put or a deletion by key on a keyed state track is refused. Nothing of it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyedRefused {
    /// A key of `len` bytes, longer than [STATE_KEY_LEN_MAX](ww_tape::STATE_KEY_LEN_MAX).
    KeyTooLong { len: usize, max: usize },
    /// The key's [KeyId](ww_tape::KeyId) is that of another key live on track `track`: an index lookup could not
    /// tell the two apart.
    KeyCollision { track: u32 },
    /// The live keys every cut carries would take `needed` of `limit`'s `max`: a piece could not hold them. A deletion
    /// makes room.
    CarryFull {
        needed: usize,
        max: usize,
        limit: ww_tape::CarryLimit,
    },
    /// The keyed tracks' carried definitions and keys would take `blocks` blocks of puts at a cut, more than the `max`
    /// a piece keeps for them. A deletion makes room.
    CarryTooLong { blocks: usize, max: usize },
}

/// Why a search for repeats is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatRefused {
    /// Depth 0: no sequence is that short.
    DepthZero,
    /// A depth above [REPEAT_DEPTH_MAX](crate::repeating::REPEAT_DEPTH_MAX).
    DepthAboveMax { max: usize },
    /// An item starting at `start`, before the item before it at `after`: items come in order of start.
    OutOfOrder { start: i64, after: i64 },
    /// The track repeats are written to can't take them: `why` names the rule a repeat would break.
    Output { track: u32, why: ItemRule },
}

/// Why a store refuses a call on its runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunRefused {
    /// A run record with `aliases` aliases, above [ALIASES_MAX](crate::claims::ALIASES_MAX).
    AliasesAboveMax { aliases: usize, max: usize },
    /// A run record whose covered parts break a rule of [RunRecord::covers_parts](eventfull_core::RunRecord).
    CoversParts(eventfull_core::CoversPartsRefused),
    /// The project holds no such run.
    NotFound { run: RunId },
    /// The run is unsaved ([Storage::Unsaved](crate::Storage::Unsaved)): a saved run may not read it until it is
    /// saved, and a run reading it is saved after it.
    Unsaved { run: RunId },
    /// The run is not unsaved: only an unsaved run is saved, discarded or bounded as one.
    NotUnsaved { run: RunId },
    /// The run is deleted: no new pointer and no new run may name it.
    Deleted { run: RunId },
    /// The run is not whole: a chain failed to open or is missing, or no chain holds its run record. gc and delete
    /// refuse while they would need to know what such a run reads.
    Unreadable { run: RunId },
    /// The run's live log holds more items in no chunk than a reader keeps: they can't be taken back, and their records
    /// stay in the file.
    LoggedItemsLost { run: RunId, lost: crate::livelog::LostLog },
    /// Damage lies after the last items of the track that read, and nothing tells how many were lost there: an item
    /// written on could get the number of a lost one, or a sample a time too early. The run reads, and takes no more.
    EndLost { run: RunId, track: TrackId },
    /// The run's last close was an abort or a recovery; [Aborted::Allow](crate::Aborted::Allow) lets a pointer name it.
    Aborted { run: RunId },
    /// The run holds no track with this id, so a pointer of the track can't name it.
    NoTrack { run: RunId, track: TrackId },
    /// The track is one that eventfull wrote about another track of the run ([Store::own_tracks](crate::Store::own_tracks)),
    /// an origin track of a straightened run or the numbers of a feed: it is read through its run only and takes no pointer.
    OriginTrack { run: RunId, track: TrackId },
    /// The run's track, the layer's range or what the run covers counts clock `clock`, not the clock of the
    /// track in the other layers' runs, and no two-way route of the clock graph joins the two.
    OtherClock { run: RunId, track: TrackId, clock: ClockKey },
    /// The run's track names a clock its files don't define: its ticks can't be merged with any other's.
    UnknownClock { run: RunId, track: TrackId },
    /// A chain of the run ends past its last close, and no writer holds it: a writer stopped there. Recover it.
    Unclosed { run: RunId },
    /// A chain of the run doesn't read whole: `path`, a piece file or a chain folder, is damaged, missing, unlinked
    /// or not finished. A straighten copies every item or none.
    NotWhole { run: RunId, path: std::path::PathBuf },
    /// The run is the backfill run of run `of`: straighten `of`, which reads it.
    IsBackfill { run: RunId, of: RunId },
    /// More layers or tracks than the limits allow.
    TooMany,
    /// A writer, in this process or another, holds the run now: it is not recovered, reopened, straightened or
    /// compacted away.
    Writing { run: RunId },
    /// A compact of named runs ([Store::compact_runs](crate::Store::compact_runs)) names this one, and the project still
    /// needs it, as `why` says.
    Needed { run: RunId, why: crate::RunNeeded },
    /// A reader holds the hidden run outside the store's cache: a compact waits until it is let go, and is asked again.
    Held { run: RunId },
    /// Recovering the run would drop bytes of the piece at `path` that a reader may take: past where the piece stops
    /// reading there is more than one block cut off by the end (damage with data after it). A salvage read takes them.
    WouldDrop { run: RunId, path: std::path::PathBuf },
    /// The run's files are of ww_tape format `version`, not the one this build reads ([ww_tape::VERSION]): it is
    /// not read at all.
    OtherFormat { run: RunId, version: u8 },
    /// The run's files are of ww_tape's layout before its format change (eventfull v0.12.17 and earlier wrote them):
    /// a piece head or finish whose CRC holds doesn't read (`error`, [Refused::OtherLayout]). It is not read at all;
    /// such data is written again, not converted.
    OtherLayout { run: RunId, error: ww_tape::IndexError },
    /// The track has no stream file of its own (a track in the project file, or a memory project): only a stream
    /// file's track is pruned ([Store::prune_track](crate::Store::prune_track)).
    NoStreamFile { run: RunId, track: TrackId },
    /// The value at path `path`, or an older version of it, names the run: its track is not pruned, as the table there
    /// would lose a column.
    NamedByPath { run: RunId, track: TrackId, path: String },
    /// A project kept in memory that drops its oldest pieces takes no more data: those from the first piece of run `run` on
    /// stay, as the value at path `path` or an older version of it names the run, and hold `over` bytes more than the
    /// bound `bytes_max`. [Store::memory_kept](crate::Store::memory_kept) tells it before. A spill
    /// ([Store::spill](crate::Store::spill)) or an undo of that put makes room.
    KeptByPath {
        run: RunId,
        path: String,
        over: u64,
        bytes_max: u64,
    },
    /// The samples or items of the run's track lie in a stream file beside the project file, which the file's bytes
    /// alone ([Store::from_file_bytes](crate::Store::from_file_bytes)) don't hold.
    StreamFile { run: RunId, track: TrackId },
    /// The track's stream file without its payloads would take `bytes`, above [HEAD_BYTES_MAX](crate::head::HEAD_BYTES_MAX):
    /// its head is not kept, and the track is not pruned.
    HeadAboveMax { run: RunId, track: TrackId, bytes: u64, max: u64 },
    /// The run's track was pruned ([Store::prune_track](crate::Store::prune_track)): its items are gone, so a read
    /// that needs them (a join, a resolve, a straighten) is refused.
    Pruned { run: RunId, track: TrackId },
}

impl RunRefused {
    /// Whether the run's files are of a format or layout this build doesn't read: its data is there, never a hole.
    pub(crate) fn is_other_format(&self) -> bool {
        matches!(self, Self::OtherFormat { .. } | Self::OtherLayout { .. })
    }
}

/// The rule of its track an item or a batch of samples breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemRule {
    /// It ends before it starts.
    EndsBeforeStart,
    /// A span on a track of instants.
    SpanOnInstants,
    /// Flags on a track without them.
    FlagsWithout,
    /// A chunk of this item alone would be longer than a block (ww_tape's `MAX_BLOCK_LEN`); `len` is its payload.
    TooLarge { len: usize },
    /// Samples of another type than the track's element.
    WrongSampleType,
    /// Values that are not whole frames of the track's channels.
    NotWholeFrames,
    /// A new grid or scale before any sample on the current one.
    EmptySegment,
    /// An item starting in the track's latest gap, from `from` to `to` ([EventsWriter::gap](crate::EventsWriter::gap)):
    /// the track recorded nothing there.
    InGap { from: i64, to: i64 },
    /// Not one value per relation the track stores values of ([EventsWriter::push_related](crate::EventsWriter::push_related)):
    /// `want` of them, `given` given. A plain push gives none, so a track that stores relation values refuses it.
    RelationValues { want: usize, given: usize },
    /// A value of a relation that never decreases (relation `relation` of the track's definition) below the value of
    /// the item before its place, or above the value of the item after it (`side` says which): `value` against that
    /// neighbour's `neighbour`, at the place of ordinal `item`.
    RelationDecrease {
        relation: u16,
        item: u64,
        value: u64,
        side: Neighbour,
        neighbour: u64,
    },
}

/// Which neighbour of an item's place a value conflicts with ([ItemRule::RelationDecrease]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Neighbour {
    /// The item before the place: an open one, or the newest sealed item. The value lies below its value.
    Before,
    /// The open item after the place. The value lies above its value.
    After,
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io { what, path, error } => write!(f, "{what} {}: {error}", path.display()),
            Self::Write(e) => write!(f, "writing a tape piece: {e}"),
            Self::Mux(e) => write!(f, "writing a project file: {e}"),
            Self::Project(e) => write!(f, "the project refused the call: {e:?}"),
            Self::NoRoute(e) => write!(f, "a tick has no place on the track's clock: {e}"),
            Self::Unplaced(e) => write!(f, "a chunk was not placed: {e:?}"),
            Self::Journal(e) => write!(f, "writing the journal: {e}"),
            Self::Read(e) => write!(f, "reading a tape piece: {e}"),
            Self::NotHere(e) => write!(f, "{e}"),
            Self::Link(e) => write!(f, "{e}"),
            Self::Opening { run } => write!(f, "run {run:?} is still being opened"),
            Self::Output(e) => write!(f, "writing out the bytes of a project: {e}"),
            Self::Block(e) => write!(f, "reading a block: {e:?}"),
            Self::Describe(e) => write!(f, "describe set: {e}"),
            Self::Encode(e) => write!(f, "encoding or decoding a record: {e:?}"),
            Self::Codec(e) => write!(f, "codec: {e:?}"),
            Self::Clock(e) => write!(f, "clock: {e}"),
            Self::BlockWrite(e) => write!(f, "writing a record block: {e:?}"),
            Self::Refused(Refused::WireLine { krate, file: Some(file), reads }) if file.same_line(reads) && !file.is_design_line() => {
                write!(
                    f,
                    "refused: the file holds {krate}'s types on wire {file}, newer than {reads}, which this build reads: open it with a newer eventfull"
                )
            }
            Self::Refused(Refused::WireLine { krate, file: Some(file), reads }) if file.line.0 > reads.line.0 => {
                write!(
                    f,
                    "refused: the file holds {krate}'s types on wire {file}, a newer line than {reads}, which this build reads: open it with a newer eventfull"
                )
            }
            Self::Refused(Refused::WireLine { krate, file: Some(file), reads }) => {
                write!(
                    f,
                    "refused: the file holds {krate}'s types on wire {file}, of another line than {reads}, which this build reads"
                )
            }
            Self::Refused(Refused::WireLine { krate, file: None, reads }) => write!(
                f,
                "refused: the file holds {krate}'s types with no wire version stated, as eventfull 0.61 and earlier wrote them; this build reads {reads}"
            ),
            Self::Refused(Refused::TooManyPaths { paths, paths_max }) => {
                write!(f, "refused: {paths} paths changed at once, one entry takes {paths_max}")
            }
            Self::Refused(Refused::EntryTooLong { bytes, bytes_max }) => {
                write!(f, "refused: the change and what undoes it take {bytes} bytes, one entry takes {bytes_max}")
            }
            Self::Refused(Refused::Bank { track, why }) => write!(f, "refused, bank {track}: {why}"),
            Self::Refused(r) => write!(f, "refused: {r:?}"),
            Self::Runs(r) => write!(f, "refused: {r:?}"),
            Self::Damaged(d) => write!(f, "a chunk doesn't read: {} bytes at {} of source {}", d.len, d.offset, d.source),
            Self::Reference(r) => write!(f, "{r}"),
            Self::State(r) => write!(f, "{r}"),
            Self::PathType(r) => write!(f, "{r}"),
            Self::CloseWaits(w) => write!(f, "{w}"),
            Self::TrimUnopened(r) => write!(f, "{r}"),
            Self::Needs(r) => write!(f, "{r}"),
            Self::NoLongerHeld { piece } => write!(f, "piece {piece} of a run is no longer held: a bound or a keep rule let go of it"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Write(e) => Some(e),
            Self::Mux(e) => Some(e),
            Self::Journal(e) => Some(e),
            Self::Read(e) => Some(e.as_ref()),
            Self::NotHere(e) => Some(e),
            Self::Link(e) => Some(e),
            Self::Clock(e) => Some(e),
            Self::NoRoute(e) => Some(e),
            Self::Output(e) => Some(e),
            Self::State(r) => Some(r.as_ref()),
            Self::PathType(r) => Some(r.as_ref()),
            Self::CloseWaits(w) => Some(w.as_ref()),
            Self::Needs(r) => Some(r.as_ref()),
            Self::TrimUnopened(r) => Some(r.as_ref()),
            _ => None,
        }
    }
}

impl From<ww_tape::WriteError<crate::sink::SinkError>> for StoreError {
    fn from(e: ww_tape::WriteError<crate::sink::SinkError>) -> Self {
        Self::Write(e)
    }
}

impl From<ww_tape::WriteError<ww_tape_fs::FsError>> for StoreError {
    fn from(e: ww_tape::WriteError<ww_tape_fs::FsError>) -> Self {
        Self::Journal(e)
    }
}

/// A piece file a trim failed to delete, the sink's error kept.
pub(crate) fn sink_err(error: crate::sink::SinkError) -> StoreError {
    StoreError::Write(ww_tape::WriteError::Sink { what: "deleting a piece file", error })
}

/// A file read through ww_tape_fs that failed, its path and the system's error kept.
pub(crate) fn fs_err(e: ww_tape_fs::FsError) -> StoreError {
    StoreError::read(e)
}

/// A file system error on `path` while doing `what`.
pub(crate) fn io(what: &'static str, path: &std::path::Path) -> impl FnOnce(std::io::Error) -> StoreError {
    let path = path.to_path_buf();
    move |error| StoreError::of_away(&error).unwrap_or(StoreError::Io { what, path, error })
}

/// `error` and what caused it, for people.
pub(crate) fn with_causes(error: &StoreError) -> String {
    let causes = std::iter::successors(std::error::Error::source(error), |e| e.source());
    causes.fold(error.to_string(), |text, e| format!("{text}: {e}"))
}
