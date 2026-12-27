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
//! A file that ends with a close is let go and looked at again only when it grows: a measure holds open the files
//! still written, at most [Measure::new]'s `open_max` of them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ww_tape::{Cut, PieceTapes};
use ww_tape_fs::follow::{FollowError, FollowOptions, FollowStart, POLL_DEFAULT};

use crate::error::{Refused, StoreError};
use crate::files::{FileId, FileSystem, FollowChain, StoreFiles};
use crate::follow::{follow_error, identity};
use crate::layout::{files_dir, parse_stream_file};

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
    /// The stream files of the project's folder, by name.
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
        let project = self.project.measure()?;
        let entries = match self.through.list(&self.files) {
            Ok(entries) => entries.collect::<Result<Vec<_>, _>>().map_err(crate::error::io("listing", &self.files))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(crate::error::io("listing", &self.files)(e)),
        };
        for path in entries {
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            if parse_stream_file(&name).is_some() && !self.streams.contains_key(&name) {
                self.streams.insert(name, Walk::new(Arc::clone(&self.through), path, PieceTapes::One));
            }
        }
        let mut streams = Vec::with_capacity(self.streams.len());
        for walk in self.streams.values_mut() {
            streams.extend(walk.measure()?);
        }
        let open = self.streams.values().filter(|w| w.chain.is_some()).count();
        if open > usize::try_from(self.open_max).unwrap_or(usize::MAX) {
            return Err(StoreError::Refused(Refused::OwnChainsMax { max: self.open_max }));
        }
        Ok(Measured { project, streams })
    }
}

/// One file, or a folder of piece files, walked by a follower that is let go once the file is closed.
struct Walk {
    /// Where the file lies
    through: Arc<dyn StoreFiles>,
    path: PathBuf,
    tapes: PieceTapes,
    chain: Option<Box<dyn FollowChain>>,
    /// The file's identity when it was last measured; none for a folder, or a file not there.
    identity: Option<FileId>,
    /// The end of the last block handed out, by piece sequence number (0 for a chain of one file).
    ends: BTreeMap<u64, u64>,
    closed: bool,
    damaged: bool,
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
        }
    }

    /// Read what the file gained; its ends.
    fn measure(&mut self) -> Result<Vec<FileEnd>, StoreError> {
        // taken before the walk opens the file: a file renamed over it between is seen at the next measure
        let now = match self.tapes {
            PieceTapes::One if self.is_there()? => identity(&*self.through, &self.path)?,
            _ => None,
        };
        let replaced = self.identity.is_some() && now != self.identity;
        if replaced {
            *self = Self::new(Arc::clone(&self.through), std::mem::take(&mut self.path), self.tapes);
        }
        self.identity = now;
        if self.closed && self.grew()? {
            self.closed = false;
        }
        if !self.closed {
            self.walk()?;
        }
        self.file_ends(replaced)
    }

    /// Hand out every block there now, noting where each ends; let the follower go at a close.
    fn walk(&mut self) -> Result<(), StoreError> {
        if self.chain.is_none() {
            let options = FollowOptions { start: FollowStart::First, poll: POLL_DEFAULT, tapes: self.tapes };
            self.chain = Some(self.through.follow(&self.path, options, None).map_err(follow_error)?);
        }
        let chain = self.chain.as_mut().expect("opened above");
        loop {
            match chain.try_next() {
                Ok(Some(f)) => {
                    let end = f.offset + f.block.bytes().len() as u64;
                    let at = self.ends.entry(f.piece).or_default();
                    *at = (*at).max(end);
                }
                Ok(None) => break,
                Err(FollowError::Io(e)) => return Err(StoreError::read(e)),
                // a block whose definitions don't hold is handed out still; the next block's end covers it
                Err(_) => {}
            }
        }
        self.damaged = chain.stopped().is_some_and(|c| !matches!(c, Cut::Truncated { .. }));
        if chain.is_closed() {
            self.closed = true;
            self.chain = None;
        }
        Ok(())
    }

    /// Whether a closed file holds more than was handed out of it: a writer appended after its close.
    fn grew(&self) -> Result<bool, StoreError> {
        for (seq, path) in self.files()? {
            let len = self.through.stat(&path).map_err(crate::error::io("reading the length of", &path))?.len;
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
            PieceTapes::Each => self
                .through
                .pieces(&self.path)
                .map_err(crate::error::fs_err)?
                .into_iter()
                .map(|f| (f.seq, f.path))
                .collect(),
        })
    }

    fn file_ends(&self, replaced: bool) -> Result<Vec<FileEnd>, StoreError> {
        let files = self.files()?;
        let newest = files.last().map(|(seq, _)| *seq);
        // the walk stops in the newest piece it handed a block of
        let walked = self.ends.keys().next_back().copied();
        Ok(files
            .into_iter()
            .filter_map(|(seq, path)| {
                let end = *self.ends.get(&seq)?;
                Some(FileEnd {
                    path,
                    end,
                    // a piece before the newest ended with the tail that named the next
                    closed: Some(seq) != newest || self.closed,
                    damaged: Some(seq) == walked && self.damaged,
                    replaced,
                })
            })
            .collect())
    }
}
