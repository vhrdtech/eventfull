//! A chain followed and a tape mapped through any [StoreFiles](super::StoreFiles): [FollowChain], [MapTape].

#[cfg(any(unix, windows))]
use ww_tape::Chunk;
use ww_tape::{Cut, PieceTapes};
#[cfg(any(unix, windows))]
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{ChainFiles, ChainFollower, ChainWake, Ended, FollowError, Followed};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{MapError, MapSource, MappedBytes, MappedChunk, MappedTape};

/// A chain read on as it grows, wherever its files lie: a [ChainFollower] over the files of an implementation.
pub trait FollowChain: Send + Sync {
    /// The next block when one is there now ([ChainFollower::try_next]). Bytes that are not here yet are a
    /// [FollowError::Io] with [NotHere](super::NotHere) inside, and the blocks before them are handed out first.
    fn try_next(&mut self) -> Result<Option<Followed>, FollowError>;

    /// Why the last read stopped short of the end ([ChainFollower::stopped]). None also after a look that read as much as one
    /// reads at once: ask after [Self::try_next] gave no block.
    fn stopped(&self) -> Option<Cut>;

    /// Why nothing more comes, whatever is written ([ChainFollower::ended]).
    fn ended(&self) -> Option<Ended>;

    /// Whether the chain is closed ([ChainFollower::is_closed]).
    fn is_closed(&self) -> bool;

    /// A wait for the files to change, without the follower ([ChainFollower::wake]).
    fn wake(&self) -> Box<dyn ChainWake>;
}

/// The files of a chain that may lack pieces between others: a walk goes on at the next piece there, as it does where the oldest
/// went.
///
/// A keep rule lets go of pieces between kept ones, and a writer that holds pieces in memory puts a later one on the disk first. A
/// [ChainFollower] looks past a missing piece only where none before it is left, and waits for it else. Whoever follows a track's
/// folder is to follow it through this; one that comes behind the walk is the folder's reader to find.
#[derive(Debug, Clone)]
pub struct OverHoles<F> {
    files: F,
    /// The piece asked for last
    asked: u64,
}

impl<F> OverHoles<F> {
    /// Those of `files`, whose walk is to go on past missing pieces.
    pub fn new(files: F) -> Self {
        Self { files, asked: 0 }
    }
}

impl<F: ChainFiles> ChainFiles for OverHoles<F> {
    type File = F::File;
    type Wake = F::Wake;

    fn tapes(&self) -> PieceTapes {
        self.files.tapes()
    }

    /// Those from the piece asked for last on.
    fn pieces(&self) -> std::io::Result<Vec<u64>> {
        let mut pieces = self.files.pieces()?;
        pieces.retain(|seq| *seq >= self.asked);
        Ok(pieces)
    }

    fn open(&mut self, piece: u64) -> std::io::Result<F::File> {
        self.asked = piece;
        self.files.open(piece)
    }

    fn wake(&self) -> F::Wake {
        self.files.wake()
    }
}

impl<F> FollowChain for ChainFollower<F>
where
    F: ChainFiles + Send + Sync,
    F::File: Send + Sync,
    F::Wake: 'static,
{
    fn try_next(&mut self) -> Result<Option<Followed>, FollowError> {
        Self::try_next(self)
    }

    fn stopped(&self) -> Option<Cut> {
        Self::stopped(self)
    }

    fn ended(&self) -> Option<Ended> {
        Self::ended(self)
    }

    fn is_closed(&self) -> bool {
        Self::is_closed(self)
    }

    fn wake(&self) -> Box<dyn ChainWake> {
        Box::new(Self::wake(self))
    }
}

/// A tape file mapped, wherever it lies: a [MappedTape] over the file of an implementation.
#[cfg(any(unix, windows))]
pub trait MapTape: Send + Sync {
    /// Look at the file again ([MappedTape::refresh]).
    fn refresh(&mut self) -> Result<bool, MapError>;

    /// Up to where the file is known whole ([MappedTape::sealed]).
    fn sealed(&self) -> u64;

    /// The chunk whose block starts at `offset` ([MappedTape::chunk_at]).
    fn chunk_at(&mut self, offset: u64) -> Result<Box<dyn MapChunk>, MapError>;
}

/// A chunk of a [MapTape].
#[cfg(any(unix, windows))]
pub trait MapChunk: Send {
    /// The chunk parsed ([MappedChunk::chunk]).
    fn chunk(&self) -> Result<Chunk<'_>, MapError>;

    /// The bytes of item `i`, in place ([MappedChunk::item]).
    fn item(&self, i: usize) -> Result<MappedBytes, MapError>;
}

#[cfg(any(unix, windows))]
impl<S> MapTape for MappedTape<S>
where
    S: MapSource<Error = FsError> + Send + Sync + 'static,
    S::Identity: Send + Sync,
{
    fn refresh(&mut self) -> Result<bool, MapError> {
        Self::refresh(self)
    }

    fn sealed(&self) -> u64 {
        Self::sealed(self)
    }

    fn chunk_at(&mut self, offset: u64) -> Result<Box<dyn MapChunk>, MapError> {
        Ok(Box::new(Self::chunk_at(self, offset)?))
    }
}

#[cfg(any(unix, windows))]
impl<S> MapChunk for MappedChunk<S>
where
    S: MapSource<Error = FsError> + Send + Sync + 'static,
{
    fn chunk(&self) -> Result<Chunk<'_>, MapError> {
        Self::chunk(self)
    }

    fn item(&self, i: usize) -> Result<MappedBytes, MapError> {
        Self::item(self, i)
    }
}
