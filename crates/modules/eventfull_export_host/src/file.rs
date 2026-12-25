//! Files written beside their targets and renamed over them.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use eventfull_export_api::VerdictOwned;

use crate::ExportError;
use crate::job::{Pace, Told};
use crate::keep::{beside, keep};

/// Names tried for the file beside the target before giving up.
const PART_TRIES_MAX: u32 = 64;
/// Bytes gathered before a write to the file.
const BUFFER: usize = 1 << 16;

/// Where an export writes: a file, or a buffer.
pub trait Output: Write + Seek {}

impl<T: Write + Seek> Output for T {}

/// The files `verdict` names, for a person who chose `path`: that one first and as it is, then the others with their suffix
/// and extension behind its name.
pub fn targets(path: &Path, verdict: &VerdictOwned) -> Vec<PathBuf> {
    let mut files = verdict.files.iter();
    let Some(first) = files.next() else { return Vec::new() };
    let name = path.file_name().unwrap_or_default();
    let stem = stem(name, &first.extension);
    let others = files.map(|file| {
        let mut name = stem.clone();
        name.push(&file.suffix);
        name.push(".");
        name.push(&file.extension);
        path.with_file_name(name)
    });
    core::iter::once(path.to_owned()).chain(others).collect()
}

/// `name` without its `extension`, which may have dots of its own; all of it where it ends otherwise.
fn stem(name: &std::ffi::OsStr, extension: &str) -> OsString {
    let whole = || name.to_owned();
    let Some(text) = name.to_str() else {
        // a name that is no Unicode: only the usual one-part extension can be told
        let path = Path::new(name);
        let same = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension));
        return if same {
            path.file_stem().map_or_else(whole, ToOwned::to_owned)
        } else {
            whole()
        };
    };
    let cut = text.len().checked_sub(extension.len() + 1).filter(|at| *at > 0);
    let split = cut.and_then(|at| text.split_at_checked(at));
    match split.and_then(|(stem, end)| Some((stem, end.strip_prefix('.')?))) {
        Some((stem, end)) if end.eq_ignore_ascii_case(extension) => stem.into(),
        _ => whole(),
    }
}

/// Writes a file at `path` through `write`: beside, then renamed, over the one that is there. For what no module makes,
/// such as a picture. `pace` is asked at each write to the disk.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it; else what failed.
pub fn to_file(
    path: &Path,
    pace: Pace<'_>,
    write: impl FnOnce(Box<dyn Output + '_>) -> Result<(), ExportError>,
) -> Result<(), ExportError> {
    let told = Told::new(None, pace);
    told.go_on()?;
    let part = Part::create(path)?;
    let stopped = Cell::new(false);
    let out = BufWriter::with_capacity(BUFFER, Paced { out: &part.file, told: &told, stopped: &stopped });
    let written = write(Box::new(out));
    if stopped.get() {
        return Err(ExportError::Stopped);
    }
    written?;
    told.go_on()?;
    let target = [path.to_owned()];
    keep(&[part], &target, &target)
}

/// An output that asks at each write whether to go on.
struct Paced<'a> {
    out: &'a File,
    told: &'a Told<'a>,
    stopped: &'a Cell<bool>,
}

impl Write for Paced<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.stopped.get() || self.told.go_on().is_err() {
            self.stopped.set(true);
            return Err(std::io::Error::other(ExportError::Stopped));
        }
        self.out.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl Seek for Paced<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.out.seek(to)
    }
}

/// A file beside its target. Dropped, its hidden name goes; the file stays where [keep] gave it the target's.
pub(crate) struct Part {
    file: File,
    path: PathBuf,
}

impl Part {
    /// A new file beside `target`, hidden, with a name no file has.
    pub(crate) fn create(target: &Path) -> Result<Self, ExportError> {
        if target.file_name().is_none() {
            return Err(ExportError::NoFileName(target.to_owned()));
        }
        let mut tried = 0;
        loop {
            let path = beside(target, "part", tried);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { file, path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && tried < PART_TRIES_MAX => tried += 1,
                Err(error) => return Err(ExportError::File { doing: "created", path, error }),
            }
        }
    }

    /// The file, to write.
    pub(crate) const fn file(&self) -> &File {
        &self.file
    }

    /// Where it is.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // The name is gone where the file moved to its target. One that cannot be removed is hidden and named a part.
        drop(std::fs::remove_file(&self.path));
    }
}
