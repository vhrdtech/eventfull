//! The files of a run file and where their closed stretches end.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use eventfull_store::layout;
use ww_tape::{BlockKind, FileBlocks, FileError, Medium, WalkPoint};

use crate::frame::{FILES_MAX, FileName};
use crate::{StreamError, io};

/// The path of `file` of the run file at `project`.
pub(crate) fn path_of(project: &Path, file: FileName) -> PathBuf {
    match file {
        FileName::Project => project.to_path_buf(),
        FileName::Stream(run, track) => layout::stream_file(&layout::files_dir(project), run, track),
    }
}

/// The stream files beside the run file at `project`, at most [FILES_MAX], in order.
pub(crate) fn stream_files(project: &Path) -> Result<Vec<FileName>, StreamError> {
    let dir = layout::files_dir(project);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("listing the stream files in", &dir)(e)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io("listing the stream files in", &dir))?;
        let name = entry.file_name();
        let Some((run, track)) = name.to_str().and_then(layout::parse_stream_file) else { continue };
        if out.len() == FILES_MAX - 1 {
            return Err(StreamError::TooLarge { what: "files in a run file" });
        }
        out.push(FileName::Stream(run, track));
    }
    out.sort();
    Ok(out)
}

/// A walk of a growing file that notes where each tail ends: the bytes before the last are closed, and never change.
#[derive(Debug)]
pub(crate) struct ClosedWalk {
    point: WalkPoint,
    /// The end of each tail walked, ascending
    tails: Vec<u64>,
}

impl ClosedWalk {
    pub(crate) fn new() -> Self {
        Self { point: WalkPoint::start(Medium::File), tails: Vec::new() }
    }

    /// Where the last tail walked ends: the closed prefix; 0 before the first.
    pub(crate) fn closed(&self) -> u64 {
        self.tails.last().copied().unwrap_or(0)
    }

    /// The first tail end past `offset`.
    pub(crate) fn tail_after(&self, offset: u64) -> Option<u64> {
        let i = self.tails.partition_point(|t| *t <= offset);
        self.tails.get(i).copied()
    }

    /// Whether a tail ends at `offset`.
    pub(crate) fn is_tail_end(&self, offset: u64) -> bool {
        self.tails.binary_search(&offset).is_ok()
    }

    /// Walk the file at `path` on from where the last walk stopped; a file not there yet walks nothing. Refused when the
    /// file is shorter than its closed prefix: it was written anew.
    pub(crate) fn walk(&mut self, path: &Path) -> Result<(), StreamError> {
        let mut file = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.tails.is_empty() => return Ok(()),
            Err(e) => return Err(io("opening", path)(e)),
        };
        let len = file.metadata().map_err(io("reading the length of", path))?.len();
        if len < self.point.offset() {
            return Err(StreamError::Diverged { path: path.to_path_buf() });
        }
        file.seek(SeekFrom::Start(self.point.offset())).map_err(io("seeking in", path))?;
        let mut blocks = FileBlocks::resume(file, self.point);
        loop {
            let tail = match blocks.next_block() {
                None => break,
                Some(Ok(b)) => (b.kind == BlockKind::Tail).then(|| b.len()),
                // the end being written, or a torn end a resume cuts back: read again at the next walk
                Some(Err(FileError::Cut { .. })) => break,
                Some(Err(FileError::Io(e))) => return Err(io("reading", path)(e)),
                // passed over: the walk goes on
                Some(Err(_)) => None,
            };
            if let Some(len) = tail {
                let end = blocks.offset().saturating_add(u64::try_from(len).expect("a block's length fits a u64"));
                self.tails.push(end);
            }
            if let Some(p) = blocks.point() {
                self.point = p;
            }
        }
        Ok(())
    }
}

/// Read `buf.len()` bytes of the file at `path` from `at`.
pub(crate) fn read_at(path: &Path, at: u64, buf: &mut [u8]) -> Result<(), StreamError> {
    let mut file = File::open(path).map_err(io("opening", path))?;
    file.seek(SeekFrom::Start(at)).map_err(io("seeking in", path))?;
    file.read_exact(buf).map_err(io("reading", path))
}
