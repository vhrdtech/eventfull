//! What crashed moves leave in the locations, and ending or taking back each such move.

use std::path::{Path, PathBuf};

use eventfull_store::ProjectFile;

use super::files::{entries_of, remove_any, rename};
use super::{
    FILES_SUFFIX, MoveKind, MoveRecord, MoveRecords, Moved, PARTIAL_DIR, PROBE_PREFIX, PROJECT_EXTENSION, Placing, Project, ProjectShape,
    Recorded, STAGED_PREFIX, Side, TRASH_PREFIX, end_move, relative_text, trash,
};
use crate::{Error, Location, LocationId, Locations, MoveError};

/// How many folders deep below a location's folder [`Locations::leftovers`] looks by default:
/// `<location>/<a>/<b>/<project>`, as Zyablik keeps `<streamer>/projects/<broadcast>`.
pub const LEFTOVER_DEPTH_DEFAULT: usize = 3;

/// Most folder entries [`Locations::leftovers`] reads in one location.
pub const LEFTOVER_ENTRIES_MAX: usize = 1_000_000;

/// What a move that did not end left in a location.
#[derive(Debug)]
pub enum Leftover {
    /// A staged copy, a source being removed or a probe in a location's `.partial/`, which goes.
    Debris {
        /// It.
        path: PathBuf,
    },
    /// A project holding a move file: the copy of a move that did not end, or a source a rename never moved.
    Moved {
        /// The project.
        at: Project,
        /// Its move file.
        record: MoveRecord,
    },
    /// A move file that does not read.
    Unreadable {
        /// The file.
        path: PathBuf,
        /// Why.
        error: Error,
    },
}

/// Why the recovery left a move as it found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptBecause {
    /// The move file does not read.
    Unreadable,
    /// The copy's project file does not read as a project.
    NotAProject,
    /// The app has no record of the project.
    NotRecorded,
    /// The app's record names a project in a third location.
    RecordedElsewhere,
    /// The record names the copy, and the source was written after the copy was taken: both stay.
    BothWritten,
    /// The record names the copy, and the source's location is offline: the move ends at a recovery that finds it
    /// online.
    SourceOffline,
}

/// What the recovery did with one thing a move left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovered {
    /// A staged copy, a source being removed or a probe, removed.
    Cleared {
        /// It.
        path: PathBuf,
    },
    /// A move ended: the record names the copy, the source is gone.
    Ended {
        /// The copy.
        copy: Project,
    },
    /// The record now names the copy; the source stays on a location that is offline, and goes at a recovery that
    /// finds it online.
    Switched {
        /// The copy.
        copy: Project,
    },
    /// A copy placed before its record was switched, while the source changed since the copy or was never left: the
    /// copy goes, the source stays recorded.
    TakenBack {
        /// The copy, now gone.
        copy: Project,
    },
    /// A copy from another library placed before its record was written: the copy goes, the source there stays.
    Dropped {
        /// The copy, now gone.
        copy: Project,
    },
    /// The move file of a rename that never happened, removed.
    Stale {
        /// The project, where it stays.
        at: Project,
    },
    /// Left as it was.
    Kept {
        /// The project or the move file.
        path: PathBuf,
        /// Why.
        why: KeptBecause,
    },
}

impl Locations {
    /// What moves that did not end left in the online locations: debris in each `.partial/`, and each project holding
    /// a move file, down to `depth_max` folders below a location's folder. Hidden folders are passed over, and so is
    /// what is below a project.
    ///
    /// # Errors
    ///
    /// [`MoveError::TooMany`] past [`LEFTOVER_ENTRIES_MAX`] entries in one location, and the errors of reading the
    /// folders.
    pub fn leftovers(&self, depth_max: usize) -> Result<Vec<Leftover>, Error> {
        let mut found = Vec::new();
        for location in self.all().into_iter().filter(|l| self.online(l).is_ok()) {
            for (name, path) in entries_of(&location.root.join(PARTIAL_DIR))? {
                if [STAGED_PREFIX, TRASH_PREFIX, PROBE_PREFIX].iter().any(|p| name.starts_with(p)) {
                    found.push(Leftover::Debris { path });
                }
            }
            self.moved_in(&location, depth_max, &mut found)?;
        }
        Ok(found)
    }

    /// Adds the projects holding a move file in `location` to `found`.
    fn moved_in(&self, location: &Location, depth_max: usize, found: &mut Vec<Leftover>) -> Result<(), Error> {
        let move_file = self.app().move_file;
        let mut entries = 0usize;
        let mut folders = vec![(String::new(), location.root.clone(), 0usize)];
        while let Some((prefix, dir, depth)) = folders.pop() {
            if depth >= depth_max {
                continue;
            }
            for (name, path) in entries_of(&dir)? {
                entries += 1;
                if entries > LEFTOVER_ENTRIES_MAX {
                    return Err(MoveError::TooMany { dir: location.root.clone(), max: LEFTOVER_ENTRIES_MAX }.into());
                }
                if name.starts_with('.') || !path.is_dir() {
                    continue;
                }
                let relative = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let file_shape = name.ends_with(FILES_SUFFIX);
                let record_path = path.join(move_file);
                if record_path.is_file() {
                    found.push(leftover(location.id, &relative, file_shape, &record_path));
                } else if !file_shape {
                    folders.push((relative, path, depth + 1));
                }
            }
        }
        Ok(())
    }

    /// Removes debris a move left in a location's `.partial/` ([`Leftover::Debris`]).
    ///
    /// # Errors
    ///
    /// The error of removing it.
    ///
    /// # Panics
    ///
    /// When `path` is not in a location's `.partial/`.
    pub fn clear(&self, path: &Path) -> Result<(), Error> {
        let inside = self.all().iter().any(|l| path.parent() == Some(l.root.join(PARTIAL_DIR).as_path()));
        assert!(inside, "only what is in a location's .partial/ is cleared, not {}", path.display());
        remove_any(path)
    }

    /// Ends or takes back every move that did not end, as the move files and `records` tell, and clears the debris.
    /// Run it when the app starts, before it moves anything, with no project open to write.
    ///
    /// A move whose copy was placed ends: `records` is switched to the copy and the source removed. It is taken back
    /// instead when its record still names the source and the source was written after the copy was taken. A copy
    /// whose source location is offline waits for a recovery that finds it online.
    ///
    /// # Errors
    ///
    /// The errors of [`Locations::leftovers`], of `records`, and of renaming and removing files.
    pub fn recover_moves(&self, records: &dyn MoveRecords, depth_max: usize) -> Result<Vec<Recovered>, Error> {
        let mut done = Vec::new();
        for leftover in self.leftovers(depth_max)? {
            done.push(match leftover {
                Leftover::Debris { path } => {
                    self.clear(&path)?;
                    Recovered::Cleared { path }
                }
                Leftover::Moved { at, record } => self.end_moved(&at, &record, records)?,
                Leftover::Unreadable { path, .. } => Recovered::Kept { path, why: KeptBecause::Unreadable },
            });
        }
        Ok(done)
    }

    /// Ends or takes back the move whose copy is `at`, as its move file `record` and `records` tell.
    fn end_moved(&self, at: &Project, record: &MoveRecord, records: &dyn MoveRecords) -> Result<Recovered, Error> {
        let here = self.location(at.location).expect("a leftover's location is one of these");
        let copy = Side::of(self.app(), &here.root, at)?;
        let kept = |why| Ok(Recovered::Kept { path: copy.container(), why });
        let source_project = Project {
            location: record.from,
            path: record.source.as_ref().map_or_else(|| at.path.clone(), |s| s.split('/').collect()),
            shape: at.shape.clone(),
        };
        let from = self.location(record.from).filter(|l| self.online(l).is_ok());
        let source = from.as_ref().map(|l| Side::of(self.app(), &l.root, &source_project)).transpose()?;
        if record.from == at.location {
            end_move(&copy)?;
            return Ok(Recovered::Stale { at: at.clone() });
        }
        if !copy.file_path().is_file() {
            return take_back_half(at, &copy, record, source.as_ref());
        }
        let Ok(id) = ProjectFile::read_id(&copy.file_path()) else {
            return kept(KeptBecause::NotAProject);
        };
        let kind = if record.copy { MoveKind::Copy } else { MoveKind::Move };
        let moved = Moved { id, source: source_project, copy: at.clone(), kind };
        let recorded = records.recorded(&moved)?;
        if kind == MoveKind::Copy {
            if recorded == Recorded::Copy {
                end_move(&copy)?;
                return Ok(Recovered::Ended { copy: at.clone() });
            }
            trash(&copy)?;
            return Ok(Recovered::Dropped { copy: at.clone() });
        }
        let switched = match recorded {
            Recorded::Source => false,
            Recorded::Copy => true,
            Recorded::Elsewhere => return kept(KeptBecause::RecordedElsewhere),
            Recorded::Nothing => return kept(KeptBecause::NotRecorded),
        };
        let source = source.filter(Side::present);
        let changed = match &source {
            Some(source) => !record.matches((&source.dir, &copy.dir), source.tops.as_ref(), &source.skip)?,
            None => false,
        };
        if changed && switched {
            return kept(KeptBecause::BothWritten);
        }
        if changed {
            trash(&copy)?;
            return Ok(Recovered::TakenBack { copy: at.clone() });
        }
        if !switched {
            records.switch(&moved)?;
        }
        match (from, source) {
            (Some(_), source) => {
                if let Some(source) = source {
                    trash(&source)?;
                }
                end_move(&copy)?;
                Ok(Recovered::Ended { copy: at.clone() })
            }
            (None, _) if switched => kept(KeptBecause::SourceOffline),
            (None, _) => Ok(Recovered::Switched { copy: at.clone() }),
        }
    }
}

/// Takes back a project file's copy whose folder of files was placed and whose project file was not: renamed back
/// to the source when it was renamed, else removed.
fn take_back_half(at: &Project, copy: &Side, record: &MoveRecord, source: Option<&Side>) -> Result<Recovered, Error> {
    if record.placing == Placing::Renamed {
        let Some(source) = source else {
            return Ok(Recovered::Kept { path: copy.container(), why: KeptBecause::SourceOffline });
        };
        rename(&copy.container(), &source.container())?;
        end_move(source)?;
    } else {
        trash(copy)?;
    }
    if record.copy {
        return Ok(Recovered::Dropped { copy: at.clone() });
    }
    Ok(Recovered::TakenBack { copy: at.clone() })
}

/// The leftover whose move file is `record_path`, in the folder `relative` of the location `location`: a project's
/// folder, or a project file's folder of files when `file_shape`.
fn leftover(location: LocationId, relative: &str, file_shape: bool, record_path: &Path) -> Leftover {
    let record = match MoveRecord::read(record_path) {
        Ok(Some(record)) => record,
        Ok(None) => {
            let error = Error::Io {
                path: record_path.to_owned(),
                source: std::io::ErrorKind::NotFound.into(),
            };
            return Leftover::Unreadable { path: record_path.to_owned(), error };
        }
        Err(error) => return Leftover::Unreadable { path: record_path.to_owned(), error },
    };
    if record.file_shape != file_shape {
        let why = if file_shape {
            "a project file's folder holds a folder's move file"
        } else {
            "a folder holds a project file's move file"
        };
        let error = MoveError::MoveFile { path: record_path.to_owned(), why: why.to_owned() }.into();
        return Leftover::Unreadable { path: record_path.to_owned(), error };
    }
    let bad_path = record.source.iter().chain(&record.file).find(|path| {
        let file_end = file_shape && path.as_str() == record.source.as_deref().unwrap_or_default();
        relative_text(Path::new(path)).is_none() || (file_end && !path.ends_with(&format!(".{PROJECT_EXTENSION}")))
    });
    if let Some(path) = bad_path {
        let error = MoveError::BadPath { path: PathBuf::from(path) }.into();
        return Leftover::Unreadable { path: record_path.to_owned(), error };
    }
    let at = if file_shape {
        let path = relative.strip_suffix(FILES_SUFFIX).map(|stem| format!("{stem}.{PROJECT_EXTENSION}"));
        let path = path.expect("the caller found the folder by its suffix");
        Project {
            location,
            path: path.split('/').collect(),
            shape: ProjectShape::File,
        }
    } else {
        let name = relative.rsplit('/').next().unwrap_or(relative);
        let file = record.file.clone().unwrap_or_else(|| format!("{name}.{PROJECT_EXTENSION}"));
        Project {
            location,
            path: relative.split('/').collect(),
            shape: ProjectShape::Folder { file: file.split('/').collect() },
        }
    };
    Leftover::Moved { at, record }
}
