//! The tracks of a project in a file whose pieces are files in a folder of their own (CORE-277), and one way to the chains of a
//! project of either kind.
//!
//! A track that is to take a keep rule is written as a file per piece, so that pieces go by a delete. They count as the pieces of
//! a memory project do ([OwnChains]), but no bound stands above the rules. A batch of pieces goes in these steps, and a kill
//! after any of them loses nothing that no entry names:
//!
//! 1. The marks of the judges that let the pieces go are put, and an entry names what goes.
//! 2. The project file is synced.
//! 3. Readers in the process are told, and the track's writer hears the numbers of the pieces.
//! 4. The close of its chain's next piece names the holes, synced.
//! 5. The files are deleted, oldest first ([super::piece_deleter]).
//!
//! None of it runs on the thread that writes the track, but in a project of deterministic options, where that thread waits for each step:
//! 1 to 3 are [super::keep_beside]'s, the sync of 4 is [crate::syncs]'s.
//!
//! What an entry names reads as let go of though its file is there still: the next open to write deletes it.

use std::ops::{Deref, DerefMut};
use std::sync::MutexGuard;

use super::memory::Ring;
use super::own_chains::{Items, OwnChains, OwnKey};
use super::{Home, ProjectInner};
use crate::error::StoreError;

/// Bytes a piece file is cut at where neither a rule nor the run's cut policy says less.
pub(crate) const TRACK_PIECE_BYTES_MAX: u64 = super::keep_window::FILE_PIECE_BYTES_MAX;

/// Bytes a piece file of a run written with `options` is cut at where no rule says otherwise.
pub(crate) fn piece_bytes(options: &crate::write::RunOptions) -> u64 {
    options.cut.bytes.get().clamp(1, TRACK_PIECE_BYTES_MAX)
}

/// The chains in folders of their own, with the count of their pieces finished so far.
#[derive(Default)]
pub(crate) struct OwnFiles {
    chains: OwnChains,
    finished: u64,
}

impl OwnFiles {
    pub(crate) fn new() -> Self {
        Self { chains: OwnChains::new(TRACK_PIECE_BYTES_MAX), finished: 0 }
    }
}

/// The tracks of a project in chains of their own, held: a memory project's among its pieces, or those in folders.
pub(crate) enum OwnGuard<'a> {
    Ring(MutexGuard<'a, Ring>),
    Files(MutexGuard<'a, OwnFiles>),
}

impl Deref for OwnGuard<'_> {
    type Target = OwnChains;

    fn deref(&self) -> &OwnChains {
        match self {
            Self::Ring(ring) => ring.own(),
            Self::Files(files) => &files.chains,
        }
    }
}

impl DerefMut for OwnGuard<'_> {
    fn deref_mut(&mut self) -> &mut OwnChains {
        match self {
            Self::Ring(ring) => ring.own_mut(),
            Self::Files(files) => &mut files.chains,
        }
    }
}

impl OwnGuard<'_> {
    /// Whether the chains' pieces are files.
    pub(crate) fn in_files(&self) -> bool {
        matches!(self, Self::Files(_))
    }

    /// The writer of the track `key` wrote into piece `seq`, a chunk of `items` when given; a memory project's bound is kept.
    pub(crate) fn wrote(&mut self, key: OwnKey, seq: u64, items: Option<Items>) -> Result<(), StoreError> {
        match self {
            Self::Ring(ring) => ring.own_wrote(key, seq, items),
            Self::Files(files) => {
                let files = &mut **files;
                let Some(chain) = files.chains.get_mut(key) else { return Ok(()) };
                chain.wrote(seq, items, &mut files.finished).map(drop)
            }
        }
    }

    /// Piece `seq` of the track `key`, written before the chain was taken up again, holds the chunks `items`; pieces are given in
    /// order, the one written next last.
    pub(super) fn taken_up(&mut self, key: OwnKey, seq: u64, items: &[Items]) -> Result<(), StoreError> {
        let Self::Files(files) = self else { return Ok(()) };
        let files = &mut **files;
        let Some(chain) = files.chains.get_mut(key) else { return Ok(()) };
        for chunk in items {
            chain.wrote(seq, Some(*chunk), &mut files.finished)?;
        }
        if items.is_empty() {
            chain.wrote(seq, None, &mut files.finished)?;
        }
        Ok(())
    }

    /// The writer of the track `key` closed its chain.
    pub(crate) fn closed(&mut self, key: OwnKey) -> Result<(), StoreError> {
        match self {
            Self::Ring(ring) => ring.own_closed(key),
            Self::Files(files) => {
                let files = &mut **files;
                files.chains.get_mut(key).map_or(Ok(()), |c| c.closed(&mut files.finished))
            }
        }
    }

    /// A rule let go of pieces: whether a memory project's bound refuses data is asked anew.
    pub(crate) fn went(&mut self) -> Result<(), StoreError> {
        match self {
            Self::Ring(ring) => ring.went(),
            Self::Files(_) => Ok(()),
        }
    }
}

impl ProjectInner {
    /// The tracks in chains of their own.
    pub(crate) fn own_chains(&self) -> OwnGuard<'_> {
        match &self.home {
            Home::Memory { ring, .. } => OwnGuard::Ring(ring.held("no panic holds the memory project's pieces")),
            Home::File(_) | Home::Pieces(_) => OwnGuard::Files(self.own_files.held("no panic holds the tracks in folders")),
        }
    }
}
