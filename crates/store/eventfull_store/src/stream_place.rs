//! Where the pieces of a track with a chain of its own lie beside its project file: in one stream file, or a file each in a folder
//! where a keep rule may let go of them one by one (CORE-277). Whoever reads, follows, copies or removes such a chain asks here,
//! so that each of them knows both.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};

use crate::error::{Refused, StoreError, io};
use crate::files::{FileKind, FileStat, StoreFiles};
use crate::held_pieces::HeldPieces;
use crate::layout::{stream_file, stream_folder};
use crate::sources::{OpenFiles, PieceFiles, ProjectPieces};
use crate::track_folder::{TrackFolder, piece_paths};

/// Where a track with a chain of its own has its pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StreamPlace {
    /// All in one file, which may be missing.
    File(PathBuf),
    /// A file each, in this folder.
    Folder(PathBuf),
}

/// Where the pieces of track `track` of run `run` are, in the project's folder `dir` of `files`: its folder where that is there,
/// else its stream file, there or not.
///
/// # Errors
///
/// Both are there: which one holds the track is not guessed ([Refused::TwoPlaces]).
pub(crate) fn find_stream(files: &dyn StoreFiles, dir: &Path, run: RunId, track: TrackId) -> Result<StreamPlace, StoreError> {
    let (file, folder) = (stream_file(dir, run, track), stream_folder(dir, run, track));
    if !files.stat(&folder).is_ok_and(|s| s.kind == FileKind::Folder) {
        return Ok(StreamPlace::File(file));
    }
    if files.stat(&file).is_ok() {
        return Err(StoreError::Refused(Refused::TwoPlaces { run, track }));
    }
    Ok(StreamPlace::Folder(folder))
}

/// Whether track `track` of run `run` has a stream file or a folder in the project's folder `dir`.
pub(crate) fn is_there(dir: &Path, run: RunId, track: TrackId) -> bool {
    stream_file(dir, run, track).exists() || stream_folder(dir, run, track).is_dir()
}

/// The stream file and the folder that track `track` of run `run` may have in the project's folder `dir`.
pub(crate) fn both(dir: &Path, run: RunId, track: TrackId) -> [StreamPlace; 2] {
    [
        StreamPlace::File(stream_file(dir, run, track)),
        StreamPlace::Folder(stream_folder(dir, run, track)),
    ]
}

/// The newest file of a chain, and what a look at it gave.
pub(crate) struct Newest {
    pub path: PathBuf,
    pub stat: std::io::Result<FileStat>,
}

impl Newest {
    /// Whether there is a file; an error where that can't be told.
    pub(crate) fn exists(self) -> Result<bool, StoreError> {
        match self.stat {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(io("looking for a stream file", &self.path)(e)),
        }
    }
}

impl StreamPlace {
    /// Where the chain read through `pieces` lies, its stream file being `file`.
    pub(crate) fn of(pieces: &ProjectPieces, file: PathBuf) -> Self {
        if let ProjectPieces::Track(folder) = pieces {
            Self::Folder(folder.dir().to_path_buf())
        } else {
            Self::File(file)
        }
    }

    pub(crate) fn is_folder(&self) -> bool {
        matches!(self, Self::Folder(_))
    }

    /// The file or the folder.
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::File(path) | Self::Folder(path) => path,
        }
    }

    /// Its files there now, in order of their pieces: of a stream file that one, there or not.
    pub(crate) fn files(&self, files: &dyn StoreFiles) -> Result<Vec<PathBuf>, StoreError> {
        match self {
            Self::File(path) => Ok(vec![path.clone()]),
            Self::Folder(dir) => Ok(piece_paths(files, dir)?.into_iter().map(|(_, path)| path).collect()),
        }
    }

    /// The file that the chain is written on in, looked at. A folder without a piece is a file that is not there.
    pub(crate) fn newest(&self, files: &dyn StoreFiles) -> Newest {
        let path = match self.files(files) {
            Ok(paths) => paths.into_iter().next_back(),
            Err(e) => {
                let stat = Err(std::io::Error::other(e));
                return Newest { path: self.path().to_path_buf(), stat };
            }
        };
        match path {
            Some(path) => Newest { stat: files.stat(&path), path },
            None => Newest {
                path: self.path().to_path_buf(),
                stat: Err(ErrorKind::NotFound.into()),
            },
        }
    }

    /// Its pieces to read, opened through `open`; of a folder those in `held` are in memory.
    pub(crate) fn pieces(&self, open: &Arc<OpenFiles>, held: HeldPieces) -> Result<ProjectPieces, StoreError> {
        Ok(match self {
            Self::File(path) => ProjectPieces::File(PieceFiles::new(vec![path.clone()], Arc::clone(open))),
            Self::Folder(dir) => ProjectPieces::Track(TrackFolder::new(dir.clone(), held, Arc::clone(open), None)?),
        })
    }

    /// Let go of its files kept open.
    pub(crate) fn forget(&self, open: &OpenFiles) {
        for path in self.files(&**open.through()).unwrap_or_default() {
            open.forget(&path);
        }
    }

    /// Remove it, and sync the folder it was in, so that the removal survives a crash; one not there is removed already.
    ///
    /// Of a folder the piece files go first, the newest of them last: what is left of one cut short still says that it is the
    /// track's. Files that are no pieces of it stay, and the folder with them.
    pub(crate) fn remove(&self) -> Result<(), StoreError> {
        if self.remove_unsynced()? {
            self.path().parent().map_or(Ok(()), crate::project::compact::sync_folder)?;
        }
        Ok(())
    }

    /// [Self::remove] without the sync; whether anything was there.
    pub(crate) fn remove_unsynced(&self) -> Result<bool, StoreError> {
        let removed = match self {
            Self::File(path) => std::fs::remove_file(path),
            Self::Folder(dir) if !dir.exists() => return Ok(false),
            Self::Folder(dir) => {
                crate::held_pieces::remove_parts(dir)?;
                for path in self.files(&crate::files::FileSystem)? {
                    std::fs::remove_file(&path).map_err(io("removing a piece file", &path))?;
                }
                std::fs::remove_dir(dir)
            }
        };
        match removed {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(io("removing a stream file", self.path())(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_in_a_file_and_in_a_folder_is_refused() {
        let dir = tempfile::tempdir().expect("a folder");
        let (run, track) = (RunId { record: [0; 16], nonce: 1 }, TrackId(2));
        let find = || find_stream(&crate::files::FileSystem, dir.path(), run, track);
        let (file, folder) = (stream_file(dir.path(), run, track), stream_folder(dir.path(), run, track));
        assert_eq!(find().expect("none there"), StreamPlace::File(file.clone()));
        std::fs::create_dir(&folder).expect("made");
        assert_eq!(find().expect("a folder"), StreamPlace::Folder(folder));
        std::fs::write(&file, b"").expect("written");
        assert!(matches!(find(), Err(StoreError::Refused(Refused::TwoPlaces { .. }))));
    }

    #[test]
    fn a_folder_goes_with_its_pieces_and_keeps_what_is_not_of_it() {
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("track");
        std::fs::create_dir(&folder).expect("made");
        for name in ["00000003.wwt", "00000004.wwt", "notes.txt"] {
            std::fs::write(folder.join(name), b"1").expect("written");
        }
        let place = StreamPlace::Folder(folder.clone());
        let newest = place.newest(&crate::files::FileSystem);
        assert_eq!(newest.path, folder.join("00000004.wwt"));
        assert!(newest.stat.is_ok());
        place.remove().expect_err("a file that is no piece stays");
        assert!(folder.join("notes.txt").exists() && !folder.join("00000004.wwt").exists());
        std::fs::remove_file(folder.join("notes.txt")).expect("removed");
        place.remove().expect("removed");
        assert!(!folder.exists());
        place.remove().expect("removed already");
    }
}
