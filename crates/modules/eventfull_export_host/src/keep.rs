//! The finished files of an export put in the place of their targets: all of them, or the old ones come back.

use std::ffi::OsString;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};

use crate::file::Part;
use crate::{ExportError, Left};

/// Names tried for an old file set aside before giving up.
const ASIDE_TRIES_MAX: u32 = 64;

/// Whether something has the name `path`: a file, a folder or a link, also one that leads nowhere. What the system does
/// not tell counts as there.
pub fn is_there(path: &Path) -> bool {
    !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == ErrorKind::NotFound)
}

/// A hidden name beside `target`, the `tried`-th for `what`.
pub(crate) fn beside(target: &Path, what: &str, tried: u32) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(target.file_name().unwrap_or_default());
    name.push(format!(".{what}-{}-{tried}", std::process::id()));
    target.with_file_name(name)
}

/// The first of `targets` that is there and not one of `replace` ends the export.
pub(crate) fn refuse_others(targets: &[PathBuf], replace: &[PathBuf]) -> Result<(), ExportError> {
    match targets.iter().find(|target| !replace.contains(target) && is_there(target)) {
        Some(other) => Err(ExportError::Exists(other.clone())),
        None => Ok(()),
    }
}

/// Puts each of `parts` in the place of its target once the disk has all of them, over the old file only where `replace`
/// names it. The first, which the person named, comes last: while it is the old one, the export has not happened.
pub(crate) fn keep(parts: &[Part], targets: &[PathBuf], replace: &[PathBuf]) -> Result<(), ExportError> {
    for part in parts {
        part.file().sync_all()?;
    }
    refuse_others(targets, replace)?;
    let mut placed = Vec::with_capacity(parts.len());
    for (part, target) in parts.iter().zip(targets).rev() {
        let mut one = Placed { target, old: None, is_new: false };
        let done = one.put(part.path(), replace.contains(target));
        placed.push(one);
        if let Err(cause) = done {
            return Err(undone(placed, cause));
        }
    }
    for old in placed.into_iter().filter_map(|one| one.old) {
        // the export has happened; an old file that cannot be removed is hidden and named so
        drop(std::fs::remove_file(old));
    }
    Ok(())
}

/// `cause`, after what was `placed` is taken back; with what could not be.
fn undone(placed: Vec<Placed<'_>>, cause: ExportError) -> ExportError {
    let left: Vec<Left> = placed.into_iter().rev().filter_map(Placed::undo).collect();
    if left.is_empty() {
        cause
    } else {
        ExportError::NotPutBack { cause: Box::new(cause), left }
    }
}

/// A target while its new file takes the place.
struct Placed<'t> {
    target: &'t Path,
    /// Where the old file is.
    old: Option<PathBuf>,
    /// Whether the target is the new file.
    is_new: bool,
}

impl Placed<'_> {
    /// Gives `part` the name of the target, over the old file where it `may_replace` it.
    fn put(&mut self, part: &Path, may_replace: bool) -> Result<(), ExportError> {
        let done = if may_replace {
            self.set_aside().and_then(|()| std::fs::rename(part, self.target))
        } else {
            name_anew(part, self.target)
        };
        self.is_new = done.is_ok();
        done.map_err(|error| match error.kind() {
            ErrorKind::AlreadyExists if !may_replace => ExportError::Exists(self.target.to_owned()),
            _ => ExportError::File { doing: "put in place", path: self.target.to_owned(), error },
        })
    }

    /// Keeps the old file under a name beside it.
    fn set_aside(&mut self) -> Result<(), Error> {
        let old = match std::fs::symlink_metadata(self.target) {
            Ok(old) => old,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if old.is_dir() {
            return Err(ErrorKind::IsADirectory.into());
        }
        let free = (0..ASIDE_TRIES_MAX).map(|tried| beside(self.target, "old", tried)).find(|aside| !is_there(aside));
        let aside = free.ok_or(ErrorKind::AlreadyExists)?;
        // With a second name the target is there at every moment. A link has none that all systems agree on, and some disks
        // give none at all: those are moved.
        if old.is_symlink() || std::fs::hard_link(self.target, &aside).is_err() {
            std::fs::rename(self.target, &aside)?;
        }
        self.old = Some(aside);
        Ok(())
    }

    /// Puts the old file back, or takes the new one away where there was none; what stays when that fails.
    fn undo(self) -> Option<Left> {
        let undone = match &self.old {
            Some(old) => std::fs::rename(old, self.target).map(|()| {
                // both names were of one file: the system leaves them as they are
                drop(std::fs::remove_file(old));
            }),
            None if self.is_new => std::fs::remove_file(self.target),
            None => Ok(()),
        };
        let error = undone.err()?;
        Some(Left { path: self.target.to_owned(), old: self.old, error })
    }
}

/// Gives `part` the name `target`, which nothing may have.
fn name_anew(part: &Path, target: &Path) -> Result<(), Error> {
    match std::fs::hard_link(part, target) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => {
            // a disk without second names: looked at, then moved
            if is_there(target) {
                return Err(ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(part, target)
        }
        done => done,
    }
}
