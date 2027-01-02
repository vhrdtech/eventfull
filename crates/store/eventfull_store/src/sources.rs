//! Where a chain's piece bytes come from, opened only while they are read.
//!
//! A [ChainReader](crate::ChainReader) asks its [PieceSources] for a piece's bytes each time it reads them and keeps
//! none open itself. [PieceFiles] are the files of one chain folder: they are opened through [OpenFiles], a bounded
//! set of open files that the chains of a run share, so a run of many chains and many pieces holds at most
//! [OpenFiles::max_open] files open, plus one for each read in progress on another thread. [PieceBytes] are pieces
//! already in memory.

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use logweaver_marks::event;
use ww_tape::ByteSource;
use ww_tape::sink::{MemError, MemPiece};
use ww_tape_fs::FsError;

use eventfull_core::RunId;

use crate::error::{StoreError, fs_err};
use crate::file_hold::{self, HeldBytes, Hold};
use crate::files::{FileSystem, StoreFile, StoreFiles, away};
use crate::head::{HeadError, HeadImage};
use crate::marks::Marks;
use crate::read::Numbered;
use crate::read_times::ReadEnd;
use crate::sink::{Found, MemTapes};
use crate::spill_file::SpilledPiece;
use crate::sync::Mutex;
use crate::track_folder::TrackFolder;
use crate::verdicts::PieceId;

/// Default of [OpenFiles::max_open]: files a run's readers keep open at once.
pub const OPEN_FILES_MAX: NonZeroUsize = NonZeroUsize::new(64).expect("64 is not 0");

/// The pieces of one chain: a count of sources, each opened when it is read.
pub trait PieceSources {
    /// Why a source's bytes don't read.
    type Error: core::fmt::Debug + Send + Sync + 'static;
    /// The bytes of one source.
    type Source: ByteSource<Error = Self::Error> + ?Sized;

    /// How many sources there have been: they are numbered from 0, those below [Self::first] no longer held.
    fn count(&self) -> usize;

    /// The number of the first source held: those before it were dropped ([MemoryChain], whose run's bound drops its
    /// oldest pieces). Sources that never drop any hold them all.
    fn first(&self) -> usize {
        0
    }

    /// The numbers of the sources held, as ranges in order that don't touch: one from [Self::first] to [Self::count] where
    /// none in between was dropped. A piece between that a keep rule let go of (CORE-277) is in none.
    fn held(&self) -> Vec<Range<usize>> {
        let held = self.first()..self.count();
        if held.is_empty() { Vec::new() } else { vec![held] }
    }

    /// Source `i`, one of [Self::held]; the reader drops it before it asks for another.
    fn open(&self, i: usize) -> Result<Arc<Self::Source>, StoreError>;

    /// Source `i`'s bytes when they are in memory as one byte string a chunk's parse may borrow: no copy is made.
    /// None reads a chunk's block into a buffer of its own.
    fn in_place(&self, i: usize) -> Option<Arc<[u8]>> {
        let _ = i;
        None
    }

    /// The seq of source `i`: its piece's number in the chain, the key a [ChunkCache](crate::ChunkCache) keeps its
    /// chunks by. Sources numbered from the chain's first piece have it as their number.
    fn seq(&self, i: usize) -> u64 {
        i as u64
    }

    /// The run and chain the sources are the pieces of, when they know it: a reader keeps the chunks it parses in a
    /// [ChunkCache](crate::ChunkCache) by it, shared with the other readers of the run. None: the reader keeps them under a
    /// place of its own.
    fn place(&self) -> Option<ChainPlace> {
        None
    }

    /// Whether the sources' bytes are all in memory, each the only copy: a residency read gives their chunks as in
    /// RAM. Files are not.
    fn in_memory(&self) -> bool {
        false
    }

    /// Whether each source is one piece, known by its number, and one may be missing between two: a track's own folder.
    fn numbers_pieces(&self) -> bool {
        false
    }

    /// Source `i` when it is a piece file, opened: an open keeps what it reads of it until it is done. None for bytes read
    /// another way.
    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        let _ = i;
        None
    }

    /// The path of source `i` when it is a piece file: with [Self::file], its index is read once for all its readers.
    fn path(&self, i: usize) -> Option<&Path> {
        let _ = i;
        None
    }

    /// Bytes of the sources that are in memory, where others are files; 0 where [Self::in_memory] tells of all.
    fn bytes_here(&self) -> u64 {
        0
    }

    /// Look for sources again, for a reader that follows a chain still being written
    /// ([ChainReader::refresh](crate::ChainReader::refresh)): a new one is appended, the first ones may be dropped, and some
    /// in between ([Self::held]). Sources that never change find nothing.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        Ok(Rescanned::default())
    }
}

/// Where a chain's pieces belong, so the readers of these pieces share the chunks they keep parsed.
///
/// Its run, its number (0 for the events chain, the track id for a series chain) and which bytes they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChainPlace {
    pub(crate) run: RunId,
    pub(crate) chain: u64,
    /// The pieces' bytes among the run's: the number of the verdict table of their writer, never 0
    pub(crate) files: u64,
}

/// What a [PieceSources::rescan] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rescanned {
    /// Sources appended, numbered from the old count on.
    pub added: usize,
    /// Sources dropped from the front, from the old [first](PieceSources::first) on: the others keep their numbers.
    pub dropped: usize,
    /// Sources dropped behind the first one held: the others keep their numbers.
    pub dropped_between: usize,
    /// Sources that came between those held: a reader that took the others in order reads anew. [Self::dropped] and
    /// [Self::dropped_between] are not told with them.
    pub came_between: usize,
}

/// Pieces already in memory, one byte string per source.
#[derive(Debug, Clone, Default)]
pub struct PieceBytes(Vec<Arc<[u8]>>);

impl From<Vec<Vec<u8>>> for PieceBytes {
    fn from(sources: Vec<Vec<u8>>) -> Self {
        Self(sources.into_iter().map(Arc::from).collect())
    }
}

impl PieceSources for PieceBytes {
    type Error = ww_tape::reader::OutOfRange;
    type Source = [u8];

    fn count(&self) -> usize {
        self.0.len()
    }

    fn open(&self, i: usize) -> Result<Arc<[u8]>, StoreError> {
        Ok(Arc::clone(self.0.get(i).expect("the reader asks only for sources below the count")))
    }

    fn in_place(&self, i: usize) -> Option<Arc<[u8]>> {
        self.0.get(i).cloned()
    }

    fn in_memory(&self) -> bool {
        true
    }
}

/// The pieces of a run kept in memory, as its reader reads them.
///
/// Made by [RunWriter::memory_chain](crate::RunWriter::memory_chain). Source `i` is the run's piece `i`. It holds the pieces it found until a
/// [rescan](PieceSources::rescan) finds them dropped, at the front or in between: their bytes are freed then, with the last
/// reader holding them.
#[derive(Debug, Clone)]
pub struct MemoryChain {
    tapes: MemTapes,
    /// Opens the file the pieces a spill moved out of memory lie in
    open: Arc<OpenFiles>,
    /// The run and chain the pieces are of
    place: ChainPlace,
    /// The pieces found and still there, by seq
    held: Numbered<Found>,
    /// How many of `held`, from the front, are in a file spilled to: a spill moves the oldest pieces out of memory
    /// first
    files: usize,
}

impl MemoryChain {
    /// The pieces of `tapes` there now, of chain `place`; the files of those spilled opened through `open`.
    pub(crate) fn new(tapes: MemTapes, place: ChainPlace, open: Arc<OpenFiles>) -> Result<Self, StoreError> {
        let first = place_of(tapes.first()?.unwrap_or(0));
        let mut chain = Self { tapes, open, place, held: Numbered::starting_at(first), files: 0 };
        chain.find_on()?;
        Ok(chain)
    }

    /// Piece `seq` of `tapes` alone, as [Self::new] finds it: none where it went.
    pub(crate) fn one(tapes: MemTapes, place: ChainPlace, open: Arc<OpenFiles>, seq: u64) -> Result<Self, StoreError> {
        let mut held = Numbered::starting_at(place_of(seq));
        let piece = tapes.find(seq)?.ok_or(StoreError::NoLongerHeld { piece: seq })?;
        let files = usize::from(matches!(piece, Found::Spilled(_)));
        held.push(piece);
        Ok(Self { tapes, open, place, held, files })
    }

    /// The seqs of the pieces held, in order.
    pub fn seqs(&self) -> impl Iterator<Item = u64> + '_ {
        self.held.numbers().iter().map(|i| *i as u64)
    }

    /// Append the pieces there past the last one held: how many.
    fn find_on(&mut self) -> Result<usize, StoreError> {
        let before = self.held.len();
        // some of those in memory may be gone already, others behind them not
        for seq in self.tapes.memory.keys().map_err(StoreError::read)? {
            if place_of(seq) >= self.held.end()
                && let Some(piece) = self.tapes.find(seq)?
            {
                self.held.push_at(place_of(seq), piece);
            }
        }
        while let Some(piece) = self.tapes.find(self.held.end() as u64)? {
            self.held.push(piece);
        }
        Ok(self.held.len() - before)
    }

    /// Take the pieces a spill moved since the last rescan from the file spilled to, letting go of their memory. The last piece
    /// held is looked for whatever is before it: a spill moves it while it grows, and it grows on in the new file alone.
    fn follow_spill(&mut self) -> Result<(), StoreError> {
        while let Some(&seq) = self.held.numbers().get(self.files) {
            if !matches!(self.held.get(seq), Some(Found::Memory(_))) {
                break;
            }
            let Some(Found::Spilled(file)) = self.tapes.find(seq as u64)? else {
                break;
            };
            if let Some(h) = self.held.get_mut(seq) {
                *h = Found::Spilled(file);
            }
            self.files += 1;
        }
        let last = self.held.last().map(|(seq, _)| seq);
        if let Some(last) = last
            && let Some(now) = self.tapes.find(last as u64)?
            && let Some(held) = self.held.get_mut(last)
        {
            *held = now;
        }
        Ok(())
    }
}

/// `numbers`, which are in order, as ranges that don't touch.
pub(crate) fn ranges_of(numbers: &[usize]) -> Vec<Range<usize>> {
    let mut held: Vec<Range<usize>> = Vec::new();
    for &i in numbers {
        match held.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => held.push(i..i + 1),
        }
    }
    held
}

/// The number of the source that is piece `seq`.
fn place_of(seq: u64) -> usize {
    usize::try_from(seq).expect("a run in memory holds fewer pieces than an address")
}

impl PieceSources for MemoryChain {
    type Error = PieceError;
    type Source = ProjectPiece;

    fn count(&self) -> usize {
        self.held.end()
    }

    fn first(&self) -> usize {
        self.held.first()
    }

    fn held(&self) -> Vec<Range<usize>> {
        ranges_of(self.held.numbers())
    }

    fn open(&self, i: usize) -> Result<Arc<ProjectPiece>, StoreError> {
        let seq = i as u64;
        match self.held.get(i).ok_or(StoreError::NoLongerHeld { piece: seq })? {
            Found::Memory(tape) if self.tapes.is_loaded(seq) => Ok(Arc::new(ProjectPiece::Loaded(tape.clone()))),
            Found::Memory(tape) => Ok(Arc::new(ProjectPiece::Memory(tape.clone()))),
            Found::Spilled(file) => Ok(Arc::new(ProjectPiece::Spilled(self.tapes.open_spilled(seq, file, &self.open)?))),
        }
    }

    fn place(&self) -> Option<ChainPlace> {
        Some(self.place)
    }

    // TODO(TL-87): borrow a closed piece's bytes (in_place) once ww_tape freezes it into one Arc<[u8]>
    // Until then a chunk's block is copied before its parse.

    /// In memory until the project spills.
    fn in_memory(&self) -> bool {
        self.tapes.file().is_none()
    }

    /// The pieces dropped are let go, the others keep their numbers; new pieces are appended. Pieces dropped at the front
    /// before this chain found them count as dropped too. Once the project spilled nothing is dropped: the pieces a spill
    /// moved are read from the file spilled to.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let mut found = Rescanned::default();
        if self.tapes.file().is_some() {
            self.follow_spill()?;
        } else {
            let there = self.tapes.memory.keys().map_err(StoreError::read)?;
            if let Some(first) = there.first().map(|seq| place_of(*seq)) {
                found.dropped = first.saturating_sub(self.held.first());
                self.held.drop_before(first);
                let held = self.held.len();
                self.held.retain(|i| there.binary_search(&(i as u64)).is_ok());
                found.dropped_between = held - self.held.len();
            }
        }
        found.added = self.find_on()?;
        Ok(found)
    }
}

/// The piece files of a project kept in a folder, one piece each
/// ([ProjectLayout::Pieces](crate::ProjectLayout::Pieces)): source `i` is piece `i`, found by its file's name.
///
/// The pieces before the first one found were trimmed. A [rescan](PieceSources::rescan) lets go of those trimmed
/// since and finds those cut since; a read of one trimmed after the last rescan answers
/// [StoreError::NoLongerHeld]. Pieces past a gap in the seqs are the chain; those before it were left by a trim cut
/// short.
#[derive(Debug, Clone)]
pub struct FolderChain {
    dir: PathBuf,
    open: Arc<OpenFiles>,
    place: Option<ChainPlace>,
    /// The seq of the first piece held
    first: u64,
    /// The files of the pieces found from `first` on, in order
    held: Vec<PathBuf>,
    /// The seqs of the pieces looked at: the others are not held
    within: std::ops::RangeInclusive<u64>,
}

impl FolderChain {
    /// The piece files in folder `dir` now, opened through `open`; of chain `place` when given.
    pub(crate) fn new(dir: PathBuf, open: Arc<OpenFiles>, place: Option<ChainPlace>) -> Result<Self, StoreError> {
        Self::within(dir, open, place, 0..=u64::MAX)
    }

    /// [Self::new] holding only the pieces of seqs `within`: a reader that needs none before or after them.
    pub(crate) fn within(
        dir: PathBuf,
        open: Arc<OpenFiles>,
        place: Option<ChainPlace>,
        within: std::ops::RangeInclusive<u64>,
    ) -> Result<Self, StoreError> {
        let mut chain = Self { dir, open, place, first: 0, held: Vec::new(), within };
        let (first, held) = chain.list()?;
        chain.first = first;
        chain.held = held;
        Ok(chain)
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The seqs of the pieces held, in order.
    pub fn seqs(&self) -> impl Iterator<Item = u64> + '_ {
        (self.first..).take(self.held.len())
    }

    /// The files of the pieces held, in order.
    pub fn paths(&self) -> &[PathBuf] {
        &self.held
    }

    /// The seq the next piece found gets.
    fn end(&self) -> u64 {
        self.first + self.held.len() as u64
    }

    /// The pieces in the folder: the first seq of the newest run of consecutive seqs, and their files.
    fn list(&self) -> Result<(u64, Vec<PathBuf>), StoreError> {
        let mut files = self.open.through().pieces(&self.dir).map_err(fs_err)?;
        files.retain(|f| self.within.contains(&f.seq));
        let start = files
            .windows(2)
            .rposition(|w| w.get(1).map(|b| b.seq) != w.first().map(|a| a.seq + 1))
            .map_or(0, |at| at + 1);
        let first = files.get(start).map_or(0, |f| f.seq);
        Ok((first, files.into_iter().skip(start).map(|f| f.path).collect()))
    }
}

impl PieceSources for FolderChain {
    type Error = FsError;
    type Source = PieceFile;

    fn count(&self) -> usize {
        usize::try_from(self.end()).expect("a folder holds fewer pieces than an address")
    }

    fn first(&self) -> usize {
        usize::try_from(self.first).expect("a folder holds fewer pieces than an address")
    }

    fn open(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        let seq = i as u64;
        let gone = StoreError::NoLongerHeld { piece: seq };
        let k = seq.checked_sub(self.first).ok_or(gone)?;
        let path = usize::try_from(k).ok().and_then(|k| self.held.get(k));
        let path = path.expect("the reader asks only for sources below the count");
        match self.open.get_fs(path) {
            Ok(file) => Ok(file),
            // trimmed since the last rescan
            Err(e) if crate::layout::Missing::missing(&e) => Err(StoreError::NoLongerHeld { piece: seq }),
            Err(e) => Err(fs_err(e)),
        }
    }

    fn seq(&self, i: usize) -> u64 {
        i as u64
    }

    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        self.open(i).ok()
    }

    fn path(&self, i: usize) -> Option<&Path> {
        self.held.get(i.checked_sub(self.first())?).map(PathBuf::as_path)
    }

    fn place(&self) -> Option<ChainPlace> {
        self.place
    }

    /// The pieces trimmed are let go from the front, their files closed, the others keep their numbers; new pieces
    /// are appended.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let (first, held) = self.list()?;
        let mut found = Rescanned::default();
        if first > self.first && !held.is_empty() {
            let gone = usize::try_from(first - self.first).expect("a folder holds fewer pieces than an address");
            for path in self.held.drain(..gone.min(self.held.len())) {
                self.open.forget(&path);
            }
            found.dropped = gone;
            self.first = first;
        }
        let have = self.held.len();
        let skip = usize::try_from(self.first.saturating_sub(first)).expect("a folder holds fewer pieces than an address") + have;
        let new: Vec<PathBuf> = held.into_iter().skip(skip).collect();
        found.added = new.len();
        self.held.extend(new);
        Ok(found)
    }
}

/// The pieces of one run's chain in a project, wherever the project keeps them: its file, or memory.
///
/// A [RunReader](crate::RunReader) reads a run of either through this one type, so the store reads a project in memory
/// ([Store::memory](crate::Store::memory)) as it reads a file.
#[derive(Debug, Clone)]
pub enum ProjectPieces {
    /// A project file or a stream file, opened through a shared [OpenFiles].
    File(PieceFiles),
    /// The pieces of a memory project.
    Memory(MemoryChain),
    /// The piece files of a project kept in a folder.
    Folder(FolderChain),
    /// The pieces of one track's folder, some of which a keep rule may have let go of, and some in memory still.
    Track(TrackFolder),
    /// A pruned track's stream file as its head keeps it ([crate::head]): one source, its payloads gone.
    Head(Arc<HeadImage>),
}

impl ProjectPieces {
    /// The files' paths, by source; none for pieces in memory or a head. Of a track's folder that of a piece in memory too, as it
    /// will be.
    pub fn paths(&self) -> &[PathBuf] {
        match self {
            Self::File(f) => f.paths(),
            Self::Folder(f) => f.paths(),
            Self::Track(f) => f.paths(),
            Self::Memory(_) | Self::Head(_) => &[],
        }
    }
}

/// One piece of [ProjectPieces].
#[derive(Debug)]
pub enum ProjectPiece {
    /// An open piece file.
    File(Arc<PieceFile>),
    /// A memory tape.
    Memory(MemPiece),
    /// A memory tape made from the bytes of a project file ([Store::from_file_bytes](crate::Store::from_file_bytes)):
    /// its payloads are checked as a file's.
    Loaded(MemPiece),
    /// A piece of a memory project in the file it spilled to.
    Spilled(SpilledPiece),
    /// A pruned track's head.
    Head(Arc<HeadImage>),
}

/// Why a piece of [ProjectPieces] doesn't read.
#[derive(Debug)]
pub enum PieceError {
    /// The file layer's error.
    File(FsError),
    /// The memory tape's error.
    Memory(MemError),
    /// A read of a pruned track's head reaching into a payload it doesn't keep.
    Head(HeadError),
}

impl core::fmt::Display for PieceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::File(e) => write!(f, "{e}"),
            Self::Memory(e) => write!(f, "{e}"),
            Self::Head(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for PieceError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::File(e) => Some(e),
            Self::Memory(e) => Some(e),
            Self::Head(e) => Some(e),
        }
    }
}

impl ByteSource for ProjectPiece {
    type Error = PieceError;

    fn size(&self) -> Result<u64, PieceError> {
        match self {
            Self::File(f) => f.size().map_err(PieceError::File),
            Self::Memory(m) | Self::Loaded(m) => m.size().map_err(PieceError::Memory),
            Self::Spilled(p) => p.size().map_err(PieceError::File),
            Self::Head(h) => Ok(h.len()),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), PieceError> {
        match self {
            Self::File(f) => f.read_at(offset, buf).map_err(PieceError::File),
            Self::Memory(m) | Self::Loaded(m) => m.read_at(offset, buf).map_err(PieceError::Memory),
            Self::Spilled(p) => p.read_at(offset, buf).map_err(PieceError::File),
            Self::Head(h) => h.read_at(offset, buf).map_err(PieceError::Head),
        }
    }

    fn start(&self) -> Result<u64, PieceError> {
        match self {
            Self::File(f) => f.start().map_err(PieceError::File),
            Self::Memory(m) | Self::Loaded(m) => m.start().map_err(PieceError::Memory),
            Self::Spilled(_) | Self::Head(_) => Ok(0),
        }
    }

    fn trusted(&self) -> bool {
        match self {
            Self::File(f) => f.trusted(),
            Self::Memory(m) => m.trusted(),
            Self::Spilled(p) => p.trusted(),
            Self::Loaded(_) | Self::Head(_) => false,
        }
    }
}

impl PieceSources for ProjectPieces {
    type Error = PieceError;
    type Source = ProjectPiece;

    fn count(&self) -> usize {
        match self {
            Self::File(f) => f.count(),
            Self::Folder(f) => f.count(),
            Self::Track(f) => f.count(),
            Self::Memory(m) => m.count(),
            Self::Head(_) => 1,
        }
    }

    fn first(&self) -> usize {
        match self {
            Self::File(f) => f.first(),
            Self::Folder(f) => f.first(),
            Self::Track(f) => f.first(),
            Self::Memory(m) => m.first(),
            Self::Head(_) => 0,
        }
    }

    fn held(&self) -> Vec<Range<usize>> {
        match self {
            Self::File(f) => f.held(),
            Self::Folder(f) => f.held(),
            Self::Track(f) => f.held(),
            Self::Memory(m) => m.held(),
            Self::Head(_) => std::iter::once(0..1).collect(),
        }
    }

    fn open(&self, i: usize) -> Result<Arc<ProjectPiece>, StoreError> {
        Ok(Arc::new(match self {
            Self::File(f) => ProjectPiece::File(f.open(i)?),
            Self::Folder(f) => ProjectPiece::File(f.open(i)?),
            Self::Track(f) => return f.open(i),
            Self::Memory(m) => return m.open(i),
            Self::Head(h) => ProjectPiece::Head(Arc::clone(h)),
        }))
    }

    fn in_place(&self, i: usize) -> Option<Arc<[u8]>> {
        match self {
            Self::File(f) => f.in_place(i),
            Self::Folder(f) => f.in_place(i),
            Self::Track(f) => f.in_place(i),
            Self::Memory(m) => m.in_place(i),
            Self::Head(_) => None,
        }
    }

    fn seq(&self, i: usize) -> u64 {
        match self {
            Self::File(f) => f.seq(i),
            Self::Folder(f) => f.seq(i),
            Self::Track(f) => f.seq(i),
            Self::Memory(m) => m.seq(i),
            Self::Head(_) => i as u64,
        }
    }

    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        match self {
            Self::File(f) => f.file(i),
            Self::Folder(f) => f.file(i),
            Self::Track(f) => f.file(i),
            Self::Memory(_) | Self::Head(_) => None,
        }
    }

    fn path(&self, i: usize) -> Option<&Path> {
        match self {
            Self::File(f) => f.path(i),
            Self::Folder(f) => f.path(i),
            Self::Track(f) => f.path(i),
            Self::Memory(_) | Self::Head(_) => None,
        }
    }

    fn place(&self) -> Option<ChainPlace> {
        match self {
            Self::File(f) => f.place(),
            Self::Folder(f) => f.place(),
            Self::Track(f) => f.place(),
            Self::Memory(m) => m.place(),
            Self::Head(_) => None,
        }
    }

    fn bytes_here(&self) -> u64 {
        if let Self::Track(f) = self { f.bytes_here() } else { 0 }
    }

    fn numbers_pieces(&self) -> bool {
        matches!(self, Self::Track(_))
    }

    fn in_memory(&self) -> bool {
        match self {
            Self::File(f) => f.in_memory(),
            Self::Folder(f) => f.in_memory(),
            Self::Track(f) => f.in_memory(),
            Self::Memory(m) => m.in_memory(),
            Self::Head(_) => false,
        }
    }

    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        match self {
            Self::File(f) => f.rescan(),
            Self::Folder(f) => f.rescan(),
            Self::Track(f) => f.rescan(),
            Self::Memory(m) => m.rescan(),
            // a head never changes
            Self::Head(_) => Ok(Rescanned::default()),
        }
    }
}

/// Bytes at the start of a file an opening asks another PC for: its head and the definitions after it, with the bundles of
/// their types.
const START_LEN: u64 = 96 << 10;
/// Bytes at the end of a stream file an opening asks another PC for: its close and the index of a track of some hours. A
/// longer index costs one more way there and back.
const STREAM_TAIL_LEN: u64 = 64 << 10;
/// Bytes at the end of a project file an opening asks another PC for: its newest piece, where that holds the whole state.
pub(crate) const PROJECT_TAIL_LEN: u64 = 256 << 10;

/// One open piece file, counted in its [OpenFiles] while it lives.
#[derive(Debug)]
pub struct PieceFile {
    path: PathBuf,
    source: Box<dyn StoreFile>,
    /// Whether it is a file of this PC: no byte of it is ever away
    is_here: bool,
    live: Arc<AtomicUsize>,
    /// What is kept of its bytes while an open holds it
    held: Mutex<HeldBytes>,
    read_to: ReadEnd,
}

impl Drop for PieceFile {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::Relaxed);
    }
}

impl PieceFile {
    /// Keep what is read of the file until every hold is dropped, so an open reads each place once
    /// ([crate::file_hold]). The bytes are the file's when read: a caller holds only a file that is as it was.
    pub(crate) fn hold(self: &Arc<Self>) -> Hold {
        Hold::new(Arc::clone(self))
    }

    /// Whether it is a file of this PC's file system.
    pub(crate) fn is_here(&self) -> bool {
        self.is_here
    }

    pub(crate) fn held_bytes(&self) -> std::sync::MutexGuard<'_, HeldBytes> {
        self.held.held("no panic holds the bytes kept of a file")
    }

    /// The file as it is now, opened as `path`; None when it can't be looked at.
    pub(crate) fn id_now(&self, path: &Path, newest: bool) -> Option<PieceId> {
        PieceId::of_open(path, &self.source.stat().ok()?, newest)
    }

    /// Whether the bytes `range` are here, asking for none ([StoreFile::is_here]).
    pub(crate) fn has(&self, range: std::ops::Range<u64>) -> bool {
        self.is_here || self.source.is_here(range)
    }

    /// Ask another PC for exactly `ranges`, all of them at once ([StoreFile::bring_exact]). None for a file of this PC.
    pub(crate) fn bring_exact(&self, ranges: &[std::ops::Range<u64>]) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        if self.is_here || ranges.is_empty() {
            return None;
        }
        let _hushed = self.held.marks().hush();
        self.source.bring_exact(ranges)
    }

    /// Ask another PC for what an opening of the file reads first: its start, and its last `tail_len` bytes, where a closed
    /// file says what it holds. None for a file of this PC.
    pub(crate) fn ask_ends(&self, tail_len: u64) -> Option<Box<dyn std::any::Any + Send + Sync>> {
        if self.is_here {
            return None;
        }
        let len = self.source.size().ok()?;
        let tail = len.saturating_sub(tail_len);
        if tail <= START_LEN {
            self.bring_exact(std::slice::from_ref(&(0..len)))
        } else {
            self.bring_exact(&[0..START_LEN, tail..len])
        }
    }

    /// Read `blocks` of the file in file order, neighbours together, and keep them for the reads to come. Nothing without
    /// a [hold](Self::hold). Bytes that don't read are left to the read that asks for them, which says so.
    ///
    /// Another PC is asked for all of them before the first read, so that no read waits a way there and back of its own.
    pub(crate) fn read_ahead(&self, blocks: Vec<std::ops::Range<u64>>) {
        if !self.held_bytes().is_on() {
            return;
        }
        let Ok(size) = self.source.size() else { return };
        let missing = self.held_bytes().missing(blocks, size);
        let _asked = self.bring_exact(&missing);
        // the bytes between two blocks of another PC were not asked for
        let within = if self.is_here { file_hold::WINDOW } else { 1 };
        let mut buf = Vec::new();
        for together in file_hold::reads_of(&missing, within) {
            let (Some(first), Some(last)) = (together.first(), together.last()) else {
                continue;
            };
            let Ok(len) = usize::try_from(last.end - first.start) else {
                continue;
            };
            buf.resize(len, 0);
            if away::unsaid(|| self.read_file(first.start, &mut buf)).is_ok() {
                self.held_bytes().keep_blocks(first.start, &buf, together);
            }
        }
    }

    /// Fill `buf` from the bytes kept, reading the windows it lies in that are not; false when it is to be read as asked:
    /// no hold, a longer read than the hold keeps, or bytes that don't read. A read longer than a window that no windows kept
    /// hold is one read of the file, and kept as it is.
    fn read_held(&self, offset: u64, buf: &mut [u8]) -> bool {
        {
            let held = self.held_bytes();
            if !held.is_on() {
                return false;
            }
            if held.copy_block(offset, buf) {
                return true;
            }
        }
        if buf.len() as u64 > file_hold::WINDOW {
            return self.held_bytes().copy_windows(offset, buf) || self.read_long(offset, buf);
        }
        let mut done = 0;
        while let Some(rest) = buf.get_mut(done..).filter(|r| !r.is_empty()) {
            let at = offset + done as u64;
            let window = at - at % file_hold::WINDOW;
            let len = usize::try_from(window + file_hold::WINDOW - at).map_or(rest.len(), |n| n.min(rest.len()));
            let part = rest.split_at_mut(len).0;
            let kept = self.held_bytes().copy_window(window, at, part);
            if !kept && !self.read_window(window, at, part) {
                return false;
            }
            done += len;
        }
        true
    }

    /// Fill `buf` by one read of the file at `offset` and keep the bytes for the reads to come; false when it is too long to
    /// keep or doesn't read.
    fn read_long(&self, offset: u64, buf: &mut [u8]) -> bool {
        let place = offset..offset.saturating_add(buf.len() as u64);
        if buf.len() as u64 > file_hold::AHEAD_READ_MAX {
            return false;
        }
        let _asked = self.bring_exact(std::slice::from_ref(&place));
        if away::unsaid(|| self.read_file(offset, buf)).is_err() {
            return false;
        }
        self.held_bytes().keep_read(place, buf);
        true
    }

    /// Read window `window` of the file and keep it, and fill `part` from `at` in it; false when it doesn't reach that far.
    fn read_window(&self, window: u64, at: u64, part: &mut [u8]) -> bool {
        let Ok(size) = self.source.size() else { return false };
        let Ok(len) = usize::try_from(size.saturating_sub(window).min(file_hold::WINDOW)) else {
            return false;
        };
        let skip = (at - window) as usize;
        if len < skip + part.len() {
            return false;
        }
        let mut bytes = vec![0; len];
        // no more than the window: an opening reads few places, far from each other
        let _asked = self.bring_exact(std::slice::from_ref(&(window..window.saturating_add(len as u64))));
        if away::unsaid(|| self.read_file(window, &mut bytes)).is_err() {
            return false;
        }
        if let Some(from) = bytes.get(skip..skip + part.len()) {
            part.copy_from_slice(from);
        }
        self.held_bytes().keep_window(window, bytes.into());
        true
    }

    /// One read of the file.
    fn read_file(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        if crate::files::ReadWait::is_stopped_here() {
            let range = offset..offset.saturating_add(buf.len() as u64);
            let path = self.path.clone();
            let error = crate::NotHere { path: path.clone(), range }.into();
            return Err(FsError::Io { what: "reading", path, error });
        }
        self.read_to.read(offset, buf.len(), || self.source.read_at(offset, buf))
    }
}

impl ByteSource for PieceFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.source.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        if self.read_held(offset, buf) {
            return Ok(());
        }
        self.read_file(offset, buf)
    }
}

/// The files of an [OpenFiles].
#[derive(Debug, Default)]
struct OpenSet {
    /// Those kept open, the least recently read first
    kept: VecDeque<(PathBuf, Arc<PieceFile>)>,
    /// Every file opened through the set that somebody may hold still: each run read from a project file holds it
    held: Vec<(PathBuf, Weak<PieceFile>)>,
}

impl OpenSet {
    /// Keep `file` of `path`, taking out the least recently read past `max`, for the caller to close outside the lock.
    fn keep(&mut self, path: &Path, file: &Arc<PieceFile>, max: usize) -> Option<(PathBuf, Arc<PieceFile>)> {
        // another thread may have filled the set meanwhile
        let evicted = if self.kept.len() >= max { self.kept.pop_front() } else { None };
        self.kept.push_back((path.to_path_buf(), Arc::clone(file)));
        evicted
    }
}

/// A bounded set of open piece files, the least recently read closed first; shared by the chains of a run.
///
/// A file closed here that a reader still holds is open once: who asks for it next shares the reader's, while it is the file
/// at its path (never where files have no identity). So the runs read from one project file hold one open file of it together, however many they are.
#[derive(Debug)]
pub struct OpenFiles {
    /// Where the files lie
    through: Arc<dyn StoreFiles>,
    max_open: usize,
    open: Mutex<OpenSet>,
    live: Arc<AtomicUsize>,
    peak: AtomicUsize,
}

impl OpenFiles {
    /// A set that keeps at most `max_open` files of the file system open.
    pub fn new(max_open: NonZeroUsize) -> Arc<Self> {
        Self::over(FileSystem::shared(), max_open)
    }

    /// [Self::over] for a store with `marks`.
    pub(crate) fn marking(files: Arc<dyn StoreFiles>, max_open: NonZeroUsize, marks: Marks) -> Arc<Self> {
        Arc::new(Self {
            through: files,
            max_open: max_open.get(),
            open: Mutex::new(marks.lock("open_files"), OpenSet::default()),
            live: Arc::new(AtomicUsize::new(0)),
            peak: AtomicUsize::new(0),
        })
    }

    /// Whether what is read through the set is marked.
    pub(crate) fn marks(&self) -> Marks {
        self.open.marks()
    }

    /// A set that keeps at most `max_open` files open, each opened through `files`.
    ///
    /// Reads through it are marks ([Marks]), as those of a store by default. A reader opened without a store has no
    /// option to turn them off: hold [logweaver_marks::suppress] round its reads.
    pub fn over(files: Arc<dyn StoreFiles>, max_open: NonZeroUsize) -> Arc<Self> {
        Self::marking(files, max_open, Marks::On)
    }

    /// What opens the files, and what a read asks for anything else of them.
    pub fn through(&self) -> &Arc<dyn StoreFiles> {
        &self.through
    }

    /// Most files kept open.
    pub fn max_open(&self) -> usize {
        self.max_open
    }

    /// Piece files open now, those a read in progress holds included.
    pub fn open_now(&self) -> usize {
        self.live.load(Ordering::Relaxed)
    }

    /// Most piece files that were open at once.
    pub fn open_most(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// The file at `path`, opened unless it is open already.
    pub(crate) fn get(&self, path: &Path) -> Result<Arc<PieceFile>, StoreError> {
        self.get_fs(path).map_err(fs_err)
    }

    /// [Self::get] with the error as the file layer gave it.
    pub(crate) fn get_fs(&self, path: &Path) -> Result<Arc<PieceFile>, FsError> {
        let (evicted, held) = {
            let mut open = self.lock();
            if let Some(at) = open.kept.iter().position(|(p, _)| p == path) {
                let entry = open.kept.remove(at).expect("the position was just found");
                let file = Arc::clone(&entry.1);
                open.kept.push_back(entry);
                drop(open);
                self.marks().note(|| event!(Level::Trace, "store.files.hit"));
                return Ok(file);
            }
            let held = open.held.iter().filter(|(p, _)| p == path).find_map(|(_, f)| f.upgrade());
            // closed before the new one opens, so the bound holds at the peak too
            let evicted = if open.kept.len() >= self.max_open {
                open.kept.pop_front()
            } else {
                None
            };
            (evicted, held)
        };
        drop(evicted);
        let file = if let Some(file) = held.filter(|f| self.is_at(path, f)) {
            self.marks().note(|| event!(Level::Trace, "store.files.hit"));
            file
        } else {
            self.marks().note(|| event!(Level::Debug, "store.files.miss"));
            let file = self.open_apart(path)?;
            let mut open = self.lock();
            open.held.retain(|(p, f)| p != path && f.strong_count() > 0);
            open.held.push((path.to_path_buf(), Arc::downgrade(&file)));
            file
        };
        let evicted = self.lock().keep(path, &file, self.max_open);
        drop(evicted);
        Ok(file)
    }

    /// Whether `file`, opened as `path`, is the one there now.
    fn is_at(&self, path: &Path, file: &PieceFile) -> bool {
        let opened = file.source.stat().ok().and_then(|s| s.id);
        opened.is_some() && self.through.stat(path).ok().and_then(|s| s.id) == opened
    }

    /// Ask another PC at once for what an opening of each stream file of `paths` reads first ([PieceFile::ask_ends]), of no
    /// more files than the set keeps open. A file that does not open says so to the reader that opens it.
    pub(crate) fn ask_ends(&self, paths: impl Iterator<Item = PathBuf>) -> Vec<Box<dyn std::any::Any + Send + Sync>> {
        if self.through.is_file_system() {
            return Vec::new();
        }
        let files = paths.take(self.max_open).filter_map(|p| self.get_fs(&p).ok());
        files.filter_map(|f| f.ask_ends(STREAM_TAIL_LEN)).collect()
    }

    /// The file at `path` opened anew and not kept in the set: it stays the file it is while its caller holds it, whatever
    /// takes its path.
    pub(crate) fn open_apart(&self, path: &Path) -> Result<Arc<PieceFile>, FsError> {
        let source = self.through.open(path)?;
        self.live.fetch_add(1, Ordering::Relaxed);
        let file = Arc::new(PieceFile {
            path: path.to_path_buf(),
            source,
            is_here: self.through.is_file_system(),
            live: Arc::clone(&self.live),
            held: Mutex::new(self.marks().lock("file_bytes"), Default::default()),
            read_to: ReadEnd::new(path, self.marks()),
        });
        self.peak.fetch_max(self.live.load(Ordering::Relaxed), Ordering::Relaxed);
        Ok(file)
    }

    /// The piece file at `path` as it is now, for its chain's verdicts; a file kept open that is no longer the one at
    /// `path` (replaced from outside), told by the open handle's metadata, is closed first, so reads from now on open
    /// the one there. Where the system gives no file identity ([PieceId::is_file]) a kept file is always closed: it
    /// is opened again rather than trusted. None when the file can't be looked at.
    pub(crate) fn look(&self, path: &Path, newest: bool) -> Option<PieceId> {
        let now = PieceId::of_open(path, &self.through.stat(path).ok()?, newest)?;
        let kept = self.lock().kept.iter().find(|(p, _)| p == path).map(|(_, f)| Arc::clone(f));
        if let Some(kept) = kept
            && !kept.source.stat().is_ok_and(|s| now.is_file(&s))
        {
            let mut gone = None;
            {
                let mut open = self.lock();
                if let Some(at) = open.kept.iter().position(|(_, f)| Arc::ptr_eq(f, &kept)) {
                    gone = open.kept.remove(at);
                }
            }
            drop(gone);
        }
        Some(now)
    }

    /// Close the file at `path` if it is kept open: a file removed is let go, so its space is freed once the reads
    /// in progress drop it.
    pub(crate) fn forget(&self, path: &Path) {
        let gone: Vec<_> = {
            let mut open = self.lock();
            let gone = open.kept.iter().filter(|(p, _)| p == path).cloned().collect();
            open.kept.retain(|(p, _)| p != path);
            open.held.retain(|(p, _)| p != path);
            gone
        };
        drop(gone);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OpenSet> {
        self.open.held("a reader that panicked holding the open files leaves them in no state to trust")
    }
}

/// The piece files of one chain, opened through a shared [OpenFiles].
#[derive(Debug, Clone)]
pub struct PieceFiles {
    paths: Vec<PathBuf>,
    open: Arc<OpenFiles>,
    /// The one file, held open from the start: read as it was opened, whatever is renamed over its path later
    pinned: Option<Arc<PieceFile>>,
}

impl PieceFiles {
    /// The files at `paths`, opened through `open`.
    pub fn new(paths: Vec<PathBuf>, open: Arc<OpenFiles>) -> Self {
        Self { paths, open, pinned: None }
    }

    /// The one file at `path`, opened now through `open` and held open: a file renamed over `path` later (a
    /// project file compacted) is not read, its bytes being at other places.
    pub fn pinned(path: PathBuf, open: Arc<OpenFiles>) -> Result<Self, StoreError> {
        let file = open.get(&path)?;
        Ok(Self { paths: vec![path], open, pinned: Some(file) })
    }

    /// The pinned file as it is now ([crate::verdicts::PieceId]), `newest` when a writer still writes it; None for
    /// files not pinned, or one that can't be looked at.
    pub(crate) fn pinned_id(&self, newest: bool) -> Option<crate::verdicts::PieceId> {
        let (file, path) = (self.pinned.as_ref()?, self.paths.first()?);
        file.id_now(path, newest)
    }

    /// Which file the pinned one is; None for files not pinned, or where files have no identity.
    pub(crate) fn pinned_file(&self) -> Result<Option<crate::files::FileId>, StoreError> {
        let stat = self.pinned.as_ref().map(|f| f.source.stat()).transpose().map_err(fs_err)?;
        Ok(stat.and_then(|s| s.id))
    }

    /// The files' paths, by source.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

impl PieceSources for PieceFiles {
    type Error = FsError;
    type Source = PieceFile;

    fn count(&self) -> usize {
        self.paths.len()
    }

    fn open(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        if let Some(file) = &self.pinned {
            return Ok(Arc::clone(file));
        }
        self.open.get(self.paths.get(i).expect("the reader asks only for sources below the count"))
    }

    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        self.open(i).ok()
    }

    fn path(&self, i: usize) -> Option<&Path> {
        self.paths.get(i).map(PathBuf::as_path)
    }
}

/// The default set of open files of the file system, [OPEN_FILES_MAX].
pub(crate) fn default_open_files() -> Arc<OpenFiles> {
    OpenFiles::new(OPEN_FILES_MAX)
}

/// A set of as many files opened through `files`.
pub(crate) fn open_files_over(files: &Arc<dyn StoreFiles>) -> Arc<OpenFiles> {
    OpenFiles::over(Arc::clone(files), OPEN_FILES_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(f: &PieceFile) -> Vec<u8> {
        let mut buf = vec![0; usize::try_from(f.size().expect("size")).expect("small")];
        f.read_at(0, &mut buf).expect("read");
        buf
    }

    /// How a file was asked for bytes, and for which.
    type Ask = (&'static str, Vec<std::ops::Range<u64>>);

    /// A file that keeps what is asked of it, in order.
    #[derive(Debug)]
    struct Asked {
        len: u64,
        asked: Arc<std::sync::Mutex<Vec<Ask>>>,
    }

    impl Asked {
        fn add(&self, how: &'static str, ranges: Vec<std::ops::Range<u64>>) {
            self.asked.lock().expect("no test panics here").push((how, ranges));
        }
    }

    impl ByteSource for Asked {
        type Error = FsError;

        fn size(&self) -> Result<u64, FsError> {
            Ok(self.len)
        }

        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
            self.add("read", std::iter::once(offset..offset + buf.len() as u64).collect());
            Ok(())
        }
    }

    impl StoreFile for Asked {
        fn stat(&self) -> Result<crate::files::FileStat, FsError> {
            unreachable!("a read ahead looks at no file")
        }

        fn bring_soon(&self, ranges: &[std::ops::Range<u64>]) -> Option<Box<dyn std::any::Any + Send + Sync>> {
            self.add("soon", ranges.to_vec());
            None
        }
    }

    /// Blocks far apart are all asked for before the first of them is read, and only those that are missing.
    #[test]
    fn blocks_read_ahead_are_asked_for_together() {
        let asked = Arc::default();
        let file = Arc::new(PieceFile {
            path: PathBuf::from("asked"),
            source: Box::new(Asked { len: 100 << 20, asked: Arc::clone(&asked) }),
            is_here: false,
            live: Arc::new(AtomicUsize::new(1)),
            held: Mutex::new(Marks::On.lock("file_bytes"), Default::default()),
            read_to: ReadEnd::new(Path::new("asked"), Marks::On),
        });
        let far = |n: u64| (n * (10 << 20))..(n * (10 << 20) + 100);
        let _hold = file.hold();
        file.read_ahead(vec![far(1)]);
        file.read_ahead(vec![far(3), far(1), far(2)]);
        let asked = std::mem::take(&mut *asked.lock().expect("no test panics here"));
        let want = [
            ("soon", vec![far(1)]),
            ("read", vec![far(1)]),
            ("soon", vec![far(2), far(3)]),
            ("read", vec![far(2)]),
            ("read", vec![far(3)]),
        ];
        assert_eq!(asked, want);
    }

    /// A piece replaced by a rename while a reader holds it open: a look by path closes the kept file, the next get
    /// opens the new one, and the reader still holding the old handle reads the old bytes, never a mix.
    #[test]
    fn a_piece_renamed_over_is_dropped_and_opened_again() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join(ww_tape_fs::piece_name(0));
        std::fs::write(&path, b"old bytes").expect("write");
        let open = OpenFiles::new(NonZeroUsize::new(4).expect("4"));
        let held = open.get(&path).expect("open");
        assert_eq!(read_all(&held), b"old bytes");
        assert!(open.look(&path, true).is_some());
        // elsewhere a look can't tell the file and always closes it
        #[cfg(unix)]
        assert!(Arc::ptr_eq(&held, &open.get(&path).expect("open")), "an unchanged file stays open");

        let aside = dir.path().join("copy.tmp");
        std::fs::write(&aside, b"new bytes, longer").expect("write");
        std::fs::rename(&aside, &path).expect("rename");
        assert!(Arc::ptr_eq(&held, &open.get(&path).expect("open")), "kept until a look");
        assert!(open.look(&path, true).is_some());
        let again = open.get(&path).expect("open");
        assert!(!Arc::ptr_eq(&held, &again), "the replaced file is closed");
        assert_eq!(read_all(&again), b"new bytes, longer");
        assert_eq!(read_all(&held), b"old bytes", "the reader of the old file keeps it");
        drop(held);
        assert_eq!(open.open_now(), 1);
    }
}
