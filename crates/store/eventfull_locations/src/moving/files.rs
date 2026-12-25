//! The file work of a move: listing a project's files, copying and reading them back, syncing folders.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use exact_units::Bytes;
use exact_units::origins::UnixNanos;

use super::record::{Hasher, Sha256};
use crate::{Error, MoveError};

/// Most files a moved project holds.
pub const MOVE_FILES_MAX: usize = 65_536;

/// What a copy and a read-back take at a time.
const CHUNK: Bytes<u64> = Bytes::new(1024 * 1024);

/// The files of a project in the folder `dir`, each as its path there with parts joined by `/` and its size, in
/// order of path. `tops` names the project file and its folder in `dir`, or none when the whole of `dir` is the
/// project. The file at `skip`, the move file, is left out.
///
/// # Errors
///
/// [`MoveError::NotPlain`] for something that is neither a file nor a folder or a name that is no text,
/// [`MoveError::TooMany`] past [`MOVE_FILES_MAX`], and the errors of reading.
pub(crate) fn files_of(dir: &Path, tops: Option<&[String; 2]>, skip: &str) -> Result<Vec<(String, Bytes<u64>)>, Error> {
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut take = |relative: String, path: PathBuf, kind: std::fs::FileType, folders: &mut Vec<(String, PathBuf)>| -> Result<(), Error> {
        let io_error = |source| Error::Io { path: path.clone(), source };
        if kind.is_dir() {
            folders.push((relative, path));
        } else if kind.is_file() {
            if relative != skip {
                if files.len() >= MOVE_FILES_MAX {
                    return Err(MoveError::TooMany { dir: dir.to_owned(), max: MOVE_FILES_MAX }.into());
                }
                files.push((relative, Bytes::new(std::fs::metadata(&path).map_err(io_error)?.len())));
            }
        } else {
            return Err(MoveError::NotPlain { path }.into());
        }
        Ok(())
    };
    match tops {
        None => folders.push((String::new(), dir.to_owned())),
        Some(tops) => {
            for top in tops {
                let path = dir.join(top);
                match std::fs::symlink_metadata(&path) {
                    Ok(meta) => take(top.clone(), path, meta.file_type(), &mut folders)?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(source) => return Err(Error::Io { path, source }),
                }
            }
        }
    }
    while let Some((prefix, folder)) = folders.pop() {
        let entries = std::fs::read_dir(&folder).map_err(|source| Error::Io { path: folder.clone(), source })?;
        for entry in entries {
            let entry = entry.map_err(|source| Error::Io { path: folder.clone(), source })?;
            let path = entry.path();
            let Ok(name) = entry.file_name().into_string() else {
                return Err(MoveError::NotPlain { path }.into());
            };
            let relative = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let kind = entry.file_type().map_err(|source| Error::Io { path: path.clone(), source })?;
            take(relative, path, kind, &mut folders)?;
        }
    }
    files.sort();
    Ok(files)
}

/// Copies the file `from` to the new file `to` through `buffer`, hashing the bytes, and syncs it; `through` hears the
/// bytes of each piece and answers whether to stop. Answers the size and the hash.
pub(crate) fn copy_file(
    from: &Path,
    to: &Path,
    buffer: &mut [u8],
    through: &mut dyn FnMut(u64) -> bool,
) -> Result<(Bytes<u64>, Sha256), Error> {
    let mut reader = File::open(from).map_err(|source| Error::Io { path: from.to_owned(), source })?;
    let file = File::create_new(to).map_err(|source| Error::Io { path: to.to_owned(), source })?;
    let mut writer = Hasher::new(file);
    loop {
        let n = read_some(&mut reader, buffer, from)?;
        if n == 0 {
            break;
        }
        let piece = buffer.get(..n).ok_or_else(|| short_buffer(from))?;
        writer.write_all(piece).map_err(|source| Error::Io { path: to.to_owned(), source })?;
        if through(n as u64) {
            return Err(MoveError::Cancelled.into());
        }
    }
    let (file, sha256, size) = writer.finish();
    file.sync_all().map_err(|source| Error::Io { path: to.to_owned(), source })?;
    Ok((size, sha256))
}

/// Reads the file `path` back from the disk through `buffer`, past the page cache where the system lets it; `through`
/// hears the bytes of each piece and answers whether to stop. Answers the hash and the size.
pub(crate) fn read_back(path: &Path, buffer: &mut [u8], through: &mut dyn FnMut(u64) -> bool) -> Result<(Sha256, Bytes<u64>), Error> {
    let mut reader = File::open(path).map_err(|source| Error::Io { path: path.to_owned(), source })?;
    drop_cached(&reader);
    let mut hasher = Hasher::new(io::sink());
    loop {
        let n = read_some(&mut reader, buffer, path)?;
        if n == 0 {
            break;
        }
        let piece = buffer.get(..n).ok_or_else(|| short_buffer(path))?;
        hasher.write_all(piece).map_err(|source| Error::Io { path: path.to_owned(), source })?;
        if through(n as u64) {
            return Err(MoveError::Cancelled.into());
        }
    }
    let (_, sha256, size) = hasher.finish();
    Ok((sha256, size))
}

/// A buffer of [`CHUNK`] bytes.
pub(crate) fn chunk_buffer() -> Vec<u8> {
    vec![0u8; usize::try_from(CHUNK.get()).expect("a chunk of a MiB fits in memory")]
}

/// The error of a read that reports more bytes than its buffer holds.
fn short_buffer(path: &Path) -> Error {
    Error::Io {
        path: path.to_owned(),
        source: io::Error::other("a read reported more bytes than its buffer holds"),
    }
}

/// Reads what `reader` gives next into `buffer`, again after an interrupt.
fn read_some(reader: &mut File, buffer: &mut [u8], path: &Path) -> Result<usize, Error> {
    loop {
        match reader.read(buffer) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(source) => return Err(Error::Io { path: path.to_owned(), source }),
        }
    }
}

/// Asks the system to drop the cached pages of `file`, so a read comes from the disk. Only a hint: a test cannot tell
/// whether the disk answered.
fn drop_cached(file: &File) {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    {
        // a refusal leaves the cache answering; the hash still compares the bytes the file holds
        let _hint = rustix::fs::fadvise(file, 0, None, rustix::fs::Advice::DontNeed);
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let _ = file;
}

/// Whether `a` and `b` are one file: two links of the same file on one file system.
#[cfg(unix)]
pub(crate) fn same_file(a: &Path, b: &Path) -> Result<bool, Error> {
    use std::os::unix::fs::MetadataExt;
    let meta = |path: &Path| std::fs::metadata(path).map_err(|source| Error::Io { path: path.to_owned(), source });
    let (a, b) = (meta(a)?, meta(b)?);
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

/// Elsewhere a file's identity is not told; only Zyablik 0.9.2 on unix linked files.
#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature of the unix twin, which reads the files' metadata"
)]
pub(crate) fn same_file(_a: &Path, _b: &Path) -> Result<bool, Error> {
    Ok(false)
}

/// The file at `path`, parts joined by `/`, in the folder `dir`.
pub(crate) fn in_dir(dir: &Path, path: &str) -> PathBuf {
    let mut joined = dir.to_owned();
    joined.extend(path.split('/'));
    joined
}

/// When the file `path` was last written.
pub(crate) fn modified(path: &Path) -> Result<UnixNanos<i64>, Error> {
    let io_error = |source| Error::Io { path: path.to_owned(), source };
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).map_err(io_error)?;
    let since = modified
        .duration_since(UNIX_EPOCH)
        .map_err(|e| io_error(io::Error::new(io::ErrorKind::InvalidData, e)))?;
    i64::try_from(since.as_nanos())
        .map(UnixNanos::from_raw)
        .map_err(|e| io_error(io::Error::new(io::ErrorKind::InvalidData, e)))
}

/// The entries of the folder `dir` named in UTF-8, each as its name and path, in order of name; none while `dir` does
/// not exist.
pub(crate) fn entries_of(dir: &Path) -> Result<Vec<(String, PathBuf)>, Error> {
    let io_error = |source| Error::Io { path: dir.to_owned(), source };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_error(e)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if let Ok(name) = entry.file_name().into_string() {
            found.push((name, entry.path()));
        }
    }
    found.sort();
    Ok(found)
}

/// Makes the folder `dir` and those above it.
pub(crate) fn make_dir(dir: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(dir).map_err(|source| Error::Io { path: dir.to_owned(), source })
}

/// Renames `from` to `to` and syncs the folders of both names.
pub(crate) fn rename(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::rename(from, to).map_err(|source| Error::Io { path: to.to_owned(), source })?;
    sync_parent(to)?;
    if from.parent() != to.parent() {
        sync_parent(from)?;
    }
    Ok(())
}

/// Removes the file or the folder `path`; one gone already is no error.
pub(crate) fn remove_any(path: &Path) -> Result<(), Error> {
    let removed = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match removed {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(Error::Io { path: path.to_owned(), source }),
    }
}

/// Removes the folder `dir` when it is empty; one that holds anything, or is gone, stays as it is.
pub(crate) fn remove_if_empty(dir: &Path) -> Result<(), Error> {
    match std::fs::remove_dir(dir) {
        Ok(()) => sync_parent(dir),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty) => Ok(()),
        Err(source) => Err(Error::Io { path: dir.to_owned(), source }),
    }
}

/// Syncs the folder `dir`, so the names in it are on the disk.
#[cfg(unix)]
pub(crate) fn sync_dir(dir: &Path) -> Result<(), Error> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|source| Error::Io { path: dir.to_owned(), source })
}

/// Nothing to do on Windows: a folder does not open as a file there, and NTFS journals the names in it.
#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the same signature as the unix sync")]
pub(crate) fn sync_dir(_dir: &Path) -> Result<(), Error> {
    Ok(())
}

/// Syncs the folder that holds `path`.
pub(crate) fn sync_parent(path: &Path) -> Result<(), Error> {
    path.parent().map_or(Ok(()), sync_dir)
}
