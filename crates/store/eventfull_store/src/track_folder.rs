//! The pieces of a track that has a folder to itself, a file each (CORE-277), as a reader finds them. In the process that writes the
//! track some are in memory, and move to the folder while they are read ([HeldPieces]).
//!
//! A keep rule lets go of pieces wherever they lie, so the files that are there have numbers missing at the front and in
//! between. What is missing is a hole where an entry of the project names it, and lost where none does: the reader tells them
//! apart, not this.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ww_tape::sink::MemPiece;

use crate::error::{StoreError, fs_err};
use crate::files::StoreFiles;
use crate::held_pieces::HeldPieces;
use crate::read::Numbered;
use crate::sources::{ChainPlace, OpenFiles, PieceError, PieceFile, PieceSources, ProjectPiece, Rescanned, ranges_of};

/// Pieces by number: those in memory, and the files of all, which those in memory get once they move.
type Looked = (BTreeMap<usize, MemPiece>, BTreeMap<usize, PathBuf>);

/// The pieces of one track's folder: source `i` is piece `i`, found by its file's name, or in memory.
///
/// It holds the pieces it found until a [rescan](PieceSources::rescan) finds their files gone. A read of one that went after
/// the last rescan answers [StoreError::NoLongerHeld]; one in memory reads on.
#[derive(Debug, Clone)]
pub struct TrackFolder {
    dir: PathBuf,
    open: Arc<OpenFiles>,
    place: Option<ChainPlace>,
    /// Each with the file it has, or gets once it moves there
    held: Numbered<PathBuf>,
    /// Those that were in memory when they were last looked for
    here: BTreeMap<usize, MemPiece>,
    memory: HeldPieces,
}

impl TrackFolder {
    /// The piece files in folder `dir` now, opened through `open`, and those of its pieces that `memory` has; of chain `place` when
    /// given.
    pub(crate) fn new(dir: PathBuf, memory: HeldPieces, open: Arc<OpenFiles>, place: Option<ChainPlace>) -> Result<Self, StoreError> {
        let held = Numbered::starting_at(0);
        let mut folder = Self { dir, open, place, held, here: BTreeMap::new(), memory };
        let (here, all) = folder.look()?;
        folder.hold(here, all);
        Ok(folder)
    }

    /// Piece `seq` of `memory` alone, of the track with the folder `dir`; None where it is not there: its file is in the folder by
    /// then, unless it went.
    pub(crate) fn one(dir: &Path, memory: &HeldPieces, open: Arc<OpenFiles>, seq: u64) -> Result<Option<Self>, StoreError> {
        // no source has a number past an address ([Self::look])
        let Some((i, piece)) = usize::try_from(seq).ok().zip(memory.get(seq)?) else {
            return Ok(None);
        };
        let mut folder = Self {
            dir: dir.to_path_buf(),
            open,
            place: None,
            held: Numbered::starting_at(0),
            here: BTreeMap::new(),
            memory: memory.clone(),
        };
        let path = dir.join(ww_tape_fs::piece_name(seq));
        folder.hold(BTreeMap::from([(i, piece)]), BTreeMap::from([(i, path)]));
        Ok(Some(folder))
    }

    /// The pieces there now: those in memory, and all of them by number.
    fn look(&self) -> Result<Looked, StoreError> {
        // memory first: one that moves meanwhile is among the files then
        let mut here = BTreeMap::new();
        for seq in self.memory.seqs()? {
            if let Some((i, piece)) = usize::try_from(seq).ok().zip(self.memory.get(seq)?) {
                here.insert(i, piece);
            }
        }
        let mut all: BTreeMap<usize, PathBuf> = piece_paths(&**self.open.through(), &self.dir)?.into_iter().collect();
        for i in here.keys() {
            all.entry(*i).or_insert_with(|| self.dir.join(ww_tape_fs::piece_name(*i as u64)));
        }
        Ok((here, all))
    }

    /// The file of piece `i`, which is not in memory.
    fn open_file(&self, i: usize) -> Result<Arc<PieceFile>, StoreError> {
        let gone = || StoreError::NoLongerHeld { piece: i as u64 };
        match self.open.get_fs(self.held.get(i).ok_or_else(gone)?) {
            Ok(file) => Ok(file),
            // let go of since the last rescan
            Err(e) if crate::layout::Missing::missing(&e) => Err(gone()),
            Err(e) => Err(fs_err(e)),
        }
    }

    /// Hold the pieces `all`, and no other, those of `here` in memory.
    fn hold(&mut self, here: BTreeMap<usize, MemPiece>, all: BTreeMap<usize, PathBuf>) {
        self.held = Numbered::starting_at(all.keys().next().copied().unwrap_or(0));
        for (i, path) in all {
            self.held.push_at(i, path);
        }
        self.here = here;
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
        if let Some(piece) = self.here.get(&i) {
            return Ok(Arc::new(ProjectPiece::Memory(piece.clone())));
        }
        Ok(Arc::new(ProjectPiece::File(self.open_file(i)?)))
    }

    fn file(&self, i: usize) -> Option<Arc<PieceFile>> {
        if self.here.contains_key(&i) { None } else { self.open_file(i).ok() }
    }

    fn path(&self, i: usize) -> Option<&Path> {
        self.held.get(i).filter(|_| !self.here.contains_key(&i)).map(PathBuf::as_path)
    }

    fn place(&self) -> Option<ChainPlace> {
        self.place
    }

    fn numbers_pieces(&self) -> bool {
        true
    }

    fn bytes_here(&self) -> u64 {
        self.here.values().filter_map(|p| p.held().ok()).sum()
    }

    /// The pieces that are gone are let go, the others keep their numbers; new pieces are appended. One that came between others, as
    /// another process wrote what it had in memory, is held too, and told.
    fn rescan(&mut self) -> Result<Rescanned, StoreError> {
        let (here, all) = self.look()?;
        let mut found = Rescanned::default();
        for (i, path) in self.held.numbered() {
            if !all.contains_key(&i) {
                self.open.forget(path);
            }
        }
        self.here = here;
        let end = self.held.end();
        found.came_between = all.keys().take_while(|i| **i < end).filter(|i| self.held.get(**i).is_none()).count();
        if found.came_between > 0 {
            found.added = all.keys().filter(|i| **i >= end).count();
            let here = std::mem::take(&mut self.here);
            self.hold(here, all);
            return Ok(found);
        }
        if let Some(first) = all.keys().next() {
            found.dropped = first.saturating_sub(self.held.first());
            self.held.drop_before(*first);
        }
        let held = self.held.len();
        self.held.retain(|i| all.contains_key(&i));
        found.dropped_between = held - self.held.len();
        let held = self.held.len();
        for (i, path) in all.into_iter().filter(|(i, _)| *i >= end) {
            self.held.push_at(i, path);
        }
        found.added = self.held.len() - held;
        Ok(found)
    }
}
