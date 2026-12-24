//! Files written beside their targets and renamed over them.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use eventfull_export_api::VerdictOwned;

use crate::ExportError;
use crate::job::{Pace, Told};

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

/// Writes a file at `path` through `write`: beside, then renamed, as an export does. For what no module makes, such as a
/// picture. `pace` is asked at each write to the disk.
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
    keep(vec![part], &[path.to_owned()])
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

/// A file beside its target, removed when it is dropped before [keep].
pub(crate) struct Part {
    file: File,
    path: PathBuf,
    kept: bool,
}

impl Part {
    /// A new file beside `target`, hidden, with a name no file has.
    pub(crate) fn create(target: &Path) -> Result<Self, ExportError> {
        let name = target.file_name().ok_or_else(|| ExportError::NoFileName(target.to_owned()))?;
        let mut tried = 0;
        loop {
            let mut part = OsString::from(".");
            part.push(name);
            part.push(format!(".part-{}-{tried}", std::process::id()));
            let path = target.with_file_name(part);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { file, path, kept: false }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && tried < PART_TRIES_MAX => tried += 1,
                Err(error) => return Err(ExportError::File { doing: "created", path, error }),
            }
        }
    }

    /// The file, to write.
    pub(crate) const fn file(&self) -> &File {
        &self.file
    }
}

/// Puts each of `parts` in the place of its target once the disk has all of them. The first, which the person named, comes
/// last: while it is the old one, the export has not happened.
pub(crate) fn keep(mut parts: Vec<Part>, targets: &[PathBuf]) -> Result<(), ExportError> {
    for part in &parts {
        part.file.sync_all()?;
    }
    for (part, target) in parts.iter_mut().zip(targets).rev() {
        std::fs::rename(&part.path, target).map_err(|error| ExportError::File { doing: "put in place", path: target.clone(), error })?;
        part.kept = true;
    }
    Ok(())
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.kept {
            // The export already ends with the error that matters; a file that cannot be removed is hidden and named a part.
            drop(std::fs::remove_file(&self.path));
        }
    }
}
