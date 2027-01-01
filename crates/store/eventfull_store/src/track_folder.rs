//! The pieces of a track that has a folder to itself, a file each (CORE-277), as a reader finds them.
//!
//! A keep rule lets go of pieces wherever they lie, so the files that are there have numbers missing at the front and in
//! between. What is missing is a hole where an entry of the project names it, and lost where none does: the reader tells them
//! apart, not this.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ww_tape_fs::FsError;

use crate::error::{StoreError, fs_err};
use crate::files::StoreFiles;
use crate::read::Numbered;
use crate::sources::{ChainPlace, OpenFiles, PieceFile, PieceSources, Rescanned, ranges_of};

/// The piece files of one track's folder: source `i` is piece `i`, found by its file's name.
///
/// It holds the pieces it found until a [rescan](PieceSources::rescan) finds their files gone. A read of one that went after
/// the last rescan answers [StoreError::NoLongerHeld].
#[derive(Debug, Clone)]
pub struct TrackFolder {
    dir: PathBuf,
    open: Arc<OpenFiles>,
    place: Option<ChainPlace>,
    held: Numbered<PathBuf>,
}

impl TrackFolder {
    /// The piece files in folder `dir` now, opened through `open`; of chain `place` when given.
    pub(crate) fn new(dir: PathBuf, open: Arc<OpenFiles>, place: Option<ChainPlace>) -> Result<Self, StoreError> {
        let files = piece_paths(&**open.through(), &dir)?;
        let first = files.first().map_or(0, |(i, _)| *i);
        let mut held = Numbered::starting_at(first);
        for (i, path) in files {
            held.push_at(i, path);
        }
        Ok(Self { dir, open, place, held })
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The files of the pieces held, in order.
    pub fn paths(&self) -> &[PathBuf] {
        self.held.as_slice()
    }

    /// The seqs of the pieces held, in order.
    pub fn seqs(&self) -> impl Iterator<Item = u64> + '_ {
        self.held.numbers().iter().map(|i| *i as u64)
    }
}

/// The piece files in folder `dir`, by the number of their source. A name with a label is none of a track's.
pub(crate) fn piece_paths(files: &dyn StoreFiles, dir: &Path) -> Result<Vec<(usize, PathBuf)>, StoreError> {
    let files = files.pieces(dir).map_err(fs_err)?;
    let own = files.into_iter().filter(|f| f.label.is_none());
    // a seq past an address is no piece that a writer made
    Ok(own.filter_map(|f| Some((usize::try_from(f.seq).ok()?, f.path))).collect())
}

impl PieceSources for TrackFolder {
    type Error = FsError;
    type Source = PieceFile;

    fn count(&self) -> usize {
        self.held.end()
    }

    fn first(&self) -> usize {
        self.held.first()
    }

    fn held(&self) -> Vec<Range<usize>> {
        ranges_of(self.held.numbers())
    }

    fn open(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        let gone = || StoreError::NoLongerHeld { piece: i as u64 };
        match self.open.get_fs(self.held.get(i).ok_or_else(gone)?) {
            Ok(file) => Ok(file),
            // let go of since the last rescan
            Err(e) if crate::layout::Missing::missing(&e) => Err(gone()),
            Err(e) => Err(fs_err(e)),
        }
    }

    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        self.open(i).ok()
    }

    fn path(&self, i: usize) -> Option<&Path> {
        self.held.get(i).map(PathBuf::as_path)
    }

    fn place(&self) -> Option<ChainPlace> {
        self.place
    }

    fn numbers_pieces(&self) -> bool {
        true
    }

    /// The pieces whose files are gone are let go, the others keep their numbers; new pieces are appended.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let files = piece_paths(&**self.open.through(), &self.dir)?;
        let mut found = Rescanned::default();
        let is_there = |i: usize| files.binary_search_by_key(&i, |(i, _)| *i).is_ok();
        for (i, path) in self.held.numbered() {
            if !is_there(i) {
                self.open.forget(path);
            }
        }
        if let Some((first, _)) = files.first() {
            found.dropped = first.saturating_sub(self.held.first());
            self.held.drop_before(*first);
        }
        let held = self.held.len();
        self.held.retain(is_there);
        found.dropped_between = held - self.held.len();
        let held = self.held.len();
        let end = self.held.end();
        for (i, path) in files.into_iter().filter(|(i, _)| *i >= end) {
            self.held.push_at(i, path);
        }
        found.added = self.held.len() - held;
        Ok(found)
    }
}
