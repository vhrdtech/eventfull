//! Measuring a project's files for a copy that grows as they grow ([Measure]).
//!
//! A copier that mirrors a project another process writes copies each file up to the end of the last block a
//! [ChainFollower](ww_tape_fs::follow::ChainFollower) handed out of it. No writer that resumes after a crash takes those bytes back, so the copy only
//! ever gains what the file will keep. A follower of the copy reads it as it reads the file: a copy that stalls is a
//! writer that has not written on yet, a block copied in part is a block being written.
//!
//! [Measure::measure] measures the project file first, then the stream files of its folder ([files_dir]). Copy in
//! the other order, each stream file up to its end first, then the project file up to its end. A run's close in the
//! project file ends the follow of its stream files, so their bytes must be in the copy before the close is.
//!
//! The piece files of a track's folder go by its keep rule (CORE-277), each after the entry that names it. A copy lets one go only
//! once it has that entry: the folders are listed before the project file is measured, and a piece that goes after that is
//! told once more, as the last measure told it. One that no measure told makes the measure begin again, a few times at most;
//! then its folder is told as the last measure told it, all of it.
//!
//! A file that ends with a close is let go and looked at again only when it grows: a measure holds open the files
//! still written, at most [Measure::new]'s `open_max` of them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ww_tape::PieceTapes;
use ww_tape_fs::follow::{FollowOptions, FollowStart, POLL_DEFAULT};

use crate::error::{Refused, StoreError};
use crate::files::{FileId, FileSystem, StoreFiles};
use crate::follow::follow_error;
use crate::layout::{files_dir, parse_stream_file, parse_stream_folder};
use crate::walk::{ANEW_MAX, ChainWalk, Looks, Step, id_at, replaced_too_often};

/// Default of [Measure::new]'s `open_max`: stream files followed at once, each holding a file open.
pub const MEASURE_OPEN_MAX_DEFAULT: u32 = 512;

/// A file of a project and how far a copy of it may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEnd {
    /// The file.
    pub path: PathBuf,
    /// The end of the last block handed out: bytes `0..end` of the file are final.
    pub end: u64,
    /// The file ends with the tail of a close that names no next piece.
    pub closed: bool,
    /// The walk stopped at bytes that are not a good block and that no writer is writing: the file holds nothing
    /// more past `end` until it is replaced.
    pub damaged: bool,
    /// The file at `path` is another file than at the last measure (a compact renamed its copy over it): copy it
    /// again from its first byte.
    pub replaced: bool,
}

/// The files of a project as one [Measure::measure] found them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measured {
    /// The project file; for a project of piece files, each piece file by sequence number.
    pub project: Vec<FileEnd>,
    /// The stream files of the project's folder, by name; of a track in a folder of its own each piece file there, by sequence
    /// number. One that is missing from a later measure went by the track's keep rule (CORE-277), and the entry that says so is in
    /// [Self::project]: a copy lets it go too. Until then it is listed with the end told before, though its file is gone.
    pub streams: Vec<FileEnd>,
}

/// Measures a project's files as another process writes them; see the [module docs](self).
pub struct Measure {
    /// Where the files lie
    through: Arc<dyn StoreFiles>,
    project: Walk,
    files: PathBuf,
    streams: BTreeMap<String, Walk>,
    open_max: u32,
}

impl Measure {
    /// A measure of the project at `project`, a file or a folder of piece files, holding at most `open_max` stream
    /// files open. Nothing is read before [Self::measure]; the project need not be there yet.
    pub fn new(project: &Path, open_max: u32) -> Self {
        Self::over(FileSystem::shared(), project, open_max)
    }

    /// [Self::new] of the project at `project` of `files`.
    pub fn over(files: Arc<dyn StoreFiles>, project: &Path, open_max: u32) -> Self {
        let tapes = if files.is_dir(project) { PieceTapes::Each } else { PieceTapes::One };
        Self {
            project: Walk::new(Arc::clone(&files), project.to_path_buf(), tapes),
            through: files,
            files: files_dir(project),
            streams: BTreeMap::new(),
            open_max,
        }
    }

    /// Read what each file gained since the last measure: the project file, then the stream files there now. Refused
    /// with [Refused::OwnChainsMax] when more than `open_max` stream files are not closed.
    pub fn measure(&mut self) -> Result<Measured, StoreError> {
        let mut anew_left = ANEW_MAX;
        let (project, streams) = loop {
            self.find_streams()?;
            for walk in self.streams.values_mut() {
                walk.look()?;
            }
            let project = self.project.measure()?;
            // those of a run begun meanwhile, which the project file doesn't say anything of yet
            self.find_streams()?;
            let mut streams = Vec::with_capacity(self.streams.len());
            let mut lacks = false;
            for walk in self.streams.values_mut() {
                let ends = walk.measure()?;
                lacks |= walk.lacks;
                if walk.lacks {
                    walk.telling.clone_from(&walk.told);
                    streams.extend(walk.told.values().cloned());
                } else {
                    streams.extend(ends);
                }
            }
            if anew_left == 0 || !lacks {
                break (project, streams);
            }
            anew_left -= 1;
        };
        let open = self.streams.values().filter(|w| w.chain.is_some()).count();
        if open > usize::try_from(self.open_max).unwrap_or(usize::MAX) {
            return Err(StoreError::Refused(Refused::OwnChainsMax { max: self.open_max }));
        }
        for walk in self.streams.values_mut().chain([&mut self.project]) {
            (walk.is_told, walk.replaced) = (walk.is_told || !walk.ends.is_empty(), false);
            walk.told = std::mem::take(&mut walk.telling);
        }
        Ok(Measured { project, streams })
    }

    /// Take the stream files and folders there that are not known yet.
    fn find_streams(&mut self) -> Result<(), StoreError> {
        let entries = match self.through.list(&self.files) {
            Ok(entries) => entries.collect::<Result<Vec<_>, _>>().map_err(crate::error::io("listing", &self.files))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(crate::error::io("listing", &self.files)(e)),
        };
        for path in entries {
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            if self.streams.contains_key(&name) {
                continue;
            }
            let tapes = if parse_stream_file(&name).is_some() {
                PieceTapes::One
            } else if parse_stream_folder(&name).is_some() && self.through.is_dir(&path) {
                PieceTapes::Each
            } else {
                continue;
            };
            self.streams.insert(name, Walk::new(Arc::clone(&self.through), path, tapes));
        }
        Ok(())
    }
}

/// One file, or a folder of piece files, walked by a follower that is let go once the file is closed.
struct Walk {
    /// Where the file lies
    through: Arc<dyn StoreFiles>,
    path: PathBuf,
    tapes: PieceTapes,
    chain: Option<ChainWalk>,
    /// The file's identity when it was last measured; none for a folder, or a file not there.
    identity: Option<FileId>,
    /// The end of the last block handed out, by piece sequence number (0 for a chain of one file).
    ends: BTreeMap<u64, u64>,
    closed: bool,
    damaged: bool,
    /// A measure that worked told ends of the file
    is_told: bool,
    /// Another file took the place of the one measured, and no measure that worked said so yet
    replaced: bool,
    /// The piece files of a folder before the project file was measured
    before: BTreeSet<u64>,
    /// What the last measure that worked told of a folder's piece files there, and what this one tells
    told: BTreeMap<u64, FileEnd>,
    telling: BTreeMap<u64, FileEnd>,
    /// A piece that no measure told went after the project file was measured
    lacks: bool,
}

impl Walk {
    fn new(through: Arc<dyn StoreFiles>, path: PathBuf, tapes: PieceTapes) -> Self {
        Self {
            through,
            path,
            tapes,
            chain: None,
            identity: None,
            ends: BTreeMap::new(),
            closed: false,
            damaged: false,
            is_told: false,
            replaced: false,
            before: BTreeSet::new(),
            told: BTreeMap::new(),
            telling: BTreeMap::new(),
            lacks: false,
        }
    }

    /// Of a folder: note the piece files there, before the project file is measured.
    fn look(&mut self) -> Result<(), StoreError> {
        if self.tapes == PieceTapes::Each {
            self.before = self.files()?.into_iter().map(|(seq, _)| seq).collect();
        }
        Ok(())
    }

    /// The pieces of a folder that went since [Self::look], `there` being those there now, each as the last measure told it.
    fn went(&mut self, there: &BTreeSet<u64>) -> Vec<(u64, FileEnd)> {
        // one that came and went since the look has a number behind all that were there, and before one that is there
        let next = self.before.last().map_or(0, |seq| seq + 1);
        let came = there.last().map_or(next..next, |last| next..*last);
        let went = self.before.iter().copied().chain(came).filter(|seq| !there.contains(seq));
        let all: Vec<(u64, Option<FileEnd>)> = went.map(|seq| (seq, self.told.get(&seq).cloned())).collect();
        self.lacks = all.iter().any(|(_, told)| told.is_none());
        all.into_iter().filter_map(|(seq, told)| Some((seq, told?))).collect()
    }

    /// Read what the file gained; its ends, all of one file: one replaced while it is read is read anew, at most
    /// [ANEW_MAX] times.
    fn measure(&mut self) -> Result<Vec<FileEnd>, StoreError> {
        let mut now = self.identity_now()?;
        if self.identity.is_some() && now != self.identity {
            self.begin_anew(now);
        }
        for left in (0..=ANEW_MAX).rev() {
            // taken before the walk opens the file
            self.identity = now;
            let read = self.read_there();
            now = self.identity_now()?;
            // one replaced or removed since the last look is seen at the next measure
            if now == self.identity || left == 0 {
                match read {
                    Ok(true) => return self.file_ends(),
                    Ok(false) => {}
                    Err(e) => return Err(e),
                }
            }
            self.begin_anew(now);
        }
        Err(replaced_too_often())
    }

    /// Read what the file there gained, one let go at its close only when it grew. False when the walk lost its file.
    fn read_there(&mut self) -> Result<bool, StoreError> {
        if self.closed && self.grew()? {
            self.closed = false;
        }
        if self.closed { Ok(true) } else { self.walk() }
    }

    /// Let go of what was read, to read file `now`: another one, or the same after a read that failed.
    fn begin_anew(&mut self, now: Option<FileId>) {
        let is_other = now.is_none() || now != self.identity;
        let replaced = self.replaced || self.is_told && is_other;
        let anew = Self::new(Arc::clone(&self.through), std::mem::take(&mut self.path), self.tapes);
        *self = Self { replaced, is_told: self.is_told, ..anew };
    }

    /// Which file is there now; None for a folder, or where none is.
    fn identity_now(&self) -> Result<Option<FileId>, StoreError> {
        match self.tapes {
            PieceTapes::One => id_at(&*self.through, &self.path),
            PieceTapes::Each => Ok(None),
        }
    }

    /// Hand out every block there now, noting where each ends; let the follower go at a close. False when the walk lost
    /// its file: another one is there.
    fn walk(&mut self) -> Result<bool, StoreError> {
        if self.chain.is_none() {
            let options = FollowOptions { start: FollowStart::First, poll: POLL_DEFAULT, tapes: self.tapes };
            let chain = self.through.follow(&self.path, options, None).map_err(follow_error)?;
            self.chain = Some(ChainWalk::new(chain, Looks::EachBlock));
        }
        let chain = self.chain.as_mut().expect("opened above");
        loop {
            // one look at the path after the last block covers them all ([Self::measure])
            match chain.next(|| Ok(false))? {
                Step::Block(f) => {
                    let end = f.offset + f.block.bytes().len() as u64;
                    let at = self.ends.entry(f.piece).or_default();
                    *at = (*at).max(end);
                }
                // a block whose definitions don't hold is handed out still; the next block's end covers it
                // so is the first block after a piece removed
                Step::Passed | Step::Removed => {}
                Step::End | Step::Stuck => break,
                Step::Replaced => return Ok(false),
            }
        }
        self.damaged = chain.is_damaged();
        if chain.is_closed() {
            self.closed = true;
            self.chain = None;
        }
        Ok(true)
    }

    /// Whether a closed file holds more than was handed out of it: a writer appended after its close.
    fn grew(&self) -> Result<bool, StoreError> {
        for (seq, path) in self.files()? {
            let len = match self.through.stat(&path) {
                Ok(stat) => stat.len,
                // a piece that a keep rule let go of after the folder was listed
                Err(e) if self.tapes == PieceTapes::Each && e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(crate::error::io("reading the length of", &path)(e)),
            };
            if self.ends.get(&seq).is_none_or(|&end| len > end) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the walk's file, or its folder, is there.
    fn is_there(&self) -> Result<bool, StoreError> {
        self.through.try_exists(&self.path).map_err(crate::error::io("looking at", &self.path))
    }

    /// The files of the walk by piece sequence number: the one file, or each piece file of the folder.
    fn files(&self) -> Result<Vec<(u64, PathBuf)>, StoreError> {
        Ok(match self.tapes {
            PieceTapes::One => {
                if self.is_there()? {
                    vec![(0, self.path.clone())]
                } else {
                    Vec::new()
                }
            }
            // a track's folder goes with a prune
            PieceTapes::Each if !self.is_there()? => Vec::new(),
            PieceTapes::Each => self
                .through
                .pieces(&self.path)
                .map_err(crate::error::fs_err)?
                .into_iter()
                .map(|f| (f.seq, f.path))
                .collect(),
        })
    }

    fn file_ends(&mut self) -> Result<Vec<FileEnd>, StoreError> {
        let files = self.files()?;
        let there: BTreeSet<u64> = files.iter().map(|(seq, _)| *seq).collect();
        let newest = files.last().map(|(seq, _)| *seq);
        // the walk stops in the newest piece it handed a block of
        let walked = self.ends.keys().next_back().copied();
        let ends = files.into_iter().filter_map(|(seq, path)| {
            let end = match self.ends.get(&seq) {
                Some(end) => *end,
                // it came behind the walk, whole: its writer had it in memory until then
                None if walked.is_some_and(|walked| seq < walked) => self.through.stat(&path).ok()?.len,
                None => return None,
            };
            let end = FileEnd {
                path,
                end,
                // a piece before the newest ended with the tail that named the next
                closed: Some(seq) != newest || self.closed,
                damaged: Some(seq) == walked && self.damaged,
                replaced: self.replaced,
            };
            Some((seq, end))
        });
        let mut ends: BTreeMap<u64, FileEnd> = ends.collect();
        if self.tapes == PieceTapes::Each {
            self.telling.clone_from(&ends);
            ends.extend(self.went(&there));
        }
        Ok(ends.into_values().collect())
    }
}
