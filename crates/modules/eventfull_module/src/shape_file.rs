//! The shape file beside a module's program.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::{fmt, io};

use eventfull_module_api::{Contract, SHAPE_FILE_SUFFIX, SHAPE_MAX, Shape, ShapeError, ShapeOwned, Unfit};
use shrink_wrap::SerializeShrinkWrapOwned;

/// How many names are tried for the file written first. A name is taken only by a run that was killed while it wrote.
const NAMES_MAX: u32 = 16;

/// The path of the shape file of `program`: its whole name with [SHAPE_FILE_SUFFIX] after it.
pub fn shape_file_of(program: &Path) -> PathBuf {
    with_suffix(program, SHAPE_FILE_SUFFIX)
}

/// `path` with `suffix` after its whole name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes the shape file of `program`, a module of `contract`. Gives its path.
///
/// The file goes beside `program` as the path names it. `--shape` takes the path from the system, which on Linux follows
/// links: started by a link to a build folder, a module writes its shape file into that folder, not beside the link.
///
/// The bytes go to a file of another name in the same folder, which then takes the place of the old shape file. So a
/// reader finds the old file or the new one, never a part of one.
///
/// # Errors
///
/// A shape no host would take or start for `contract`, or a file that can't be written. The old shape file is then as it was, and nothing else
/// is left in the folder.
pub fn write_shape_file(program: &Path, shape: &ShapeOwned, contract: &Contract) -> Result<PathBuf, ShapeFileError> {
    let file = shape_file_of(program);
    let bytes = bytes(shape, contract)?;
    match replace(&file, &bytes) {
        Ok(()) => Ok(file),
        Err(cause) => Err(ShapeFileError::Io { file, cause }),
    }
}

/// Puts a file with `bytes` in the place of `file`, in one step.
fn replace(file: &Path, bytes: &[u8]) -> io::Result<()> {
    let (beside, new) = create_beside(file)?;
    let written = fill(new, bytes).and_then(|()| std::fs::rename(&beside, file));
    if written.is_err() {
        // the first error tells more than one of the removal
        drop(std::fs::remove_file(&beside));
    }
    written
}

/// Writes `bytes` to `new` down to the disk and closes it.
fn fill(mut new: File, bytes: &[u8]) -> io::Result<()> {
    new.write_all(bytes)?;
    new.sync_all()
}

/// A new file in the folder of `file`, under a name no other run uses.
fn create_beside(file: &Path) -> io::Result<(PathBuf, File)> {
    let run = std::process::id();
    let mut taken = io::Error::from(ErrorKind::AlreadyExists);
    for n in 0..NAMES_MAX {
        let beside = with_suffix(file, &format!(".{run}-{n}.new"));
        match OpenOptions::new().write(true).create_new(true).open(&beside) {
            Ok(new) => return Ok((beside, new)),
            Err(cause) if cause.kind() == ErrorKind::AlreadyExists => taken = cause,
            Err(cause) => return Err(cause),
        }
    }
    Err(taken)
}

/// Whether the shape file of `program`, a module of `contract`, holds `shape`, byte for byte.
///
/// A module's own tests call this with the built program and the module's shape. So they fail when the file that ships
/// beside the program was not written again after a change.
///
/// # Errors
///
/// A shape no host would take or start for `contract`, no file, or a file with other bytes.
pub fn check_shape_file(program: &Path, shape: &ShapeOwned, contract: &Contract) -> Result<(), ShapeFileError> {
    let file = shape_file_of(program);
    let bytes = bytes(shape, contract)?;
    match read_up_to_max(&file) {
        Ok(found) if found == bytes => Ok(()),
        Ok(_) => Err(ShapeFileError::OutOfDate { file }),
        Err(cause) if cause.kind() == ErrorKind::NotFound => Err(ShapeFileError::Missing { file }),
        Err(cause) => Err(ShapeFileError::Io { file, cause }),
    }
}

/// The bytes of `file`, at most one more than a shape may have: enough to tell that it holds no shape.
fn read_up_to_max(file: &Path) -> io::Result<Vec<u8>> {
    let mut found = vec![];
    File::open(file)?.take(SHAPE_MAX as u64 + 1).read_to_end(&mut found)?;
    Ok(found)
}

/// The bytes of `shape`, as a host will read them before it starts the module for `contract`.
fn bytes(shape: &ShapeOwned, contract: &Contract) -> Result<Vec<u8>, ShapeFileError> {
    let bytes = shape.to_ww_bytes_owned().map_err(ShapeFileError::Encode)?;
    Shape::read(&bytes).map_err(ShapeFileError::Shape)?;
    contract.check(shape).map_err(ShapeFileError::Unfit)?;
    Ok(bytes)
}

/// Why a shape file could not be written, or is not the module's.
#[derive(Debug)]
#[non_exhaustive]
pub enum ShapeFileError {
    /// The shape has no wire form.
    Encode(shrink_wrap::Error),
    /// A host would refuse the shape.
    Shape(ShapeError),
    /// No host would start the module for its contract.
    Unfit(Unfit),
    /// The file could not be read or written.
    Io {
        /// The shape file.
        file: PathBuf,
        /// What the system said.
        cause: io::Error,
    },
    /// No shape file is beside the program.
    Missing {
        /// Where it should be.
        file: PathBuf,
    },
    /// The file holds another shape than the program has.
    OutOfDate {
        /// The shape file.
        file: PathBuf,
    },
}

impl fmt::Display for ShapeFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(_) => f.write_str("the shape can't be written"),
            Self::Shape(_) => f.write_str("a host would refuse the shape"),
            Self::Unfit(_) => f.write_str("no host would start a module of this shape"),
            Self::Io { file, .. } => write!(f, "the shape file {} can't be read or written", file.display()),
            Self::Missing { file } => write!(f, "the shape file {} is missing: run the program with --shape", file.display()),
            Self::OutOfDate { file } => write!(f, "the shape file {} is out of date: run the program with --shape", file.display()),
        }
    }
}

impl std::error::Error for ShapeFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(cause) => Some(cause),
            Self::Shape(cause) => Some(cause),
            Self::Unfit(cause) => Some(cause),
            Self::Io { cause, .. } => Some(cause),
            Self::Missing { .. } | Self::OutOfDate { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_file_has_the_whole_name_of_its_program() {
        for (program, shape_file) in [
            ("export_mf4", "export_mf4.shape"),
            ("export_mf4.exe", "export_mf4.exe.shape"),
            ("export.mf4.v1.2", "export.mf4.v1.2.shape"),
        ] {
            let folder = Path::new("modules").join("mf4");
            assert_eq!(shape_file_of(&folder.join(program)), folder.join(shape_file));
        }
    }

    #[test]
    fn a_name_left_by_a_killed_run_is_passed_over() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("module.shape");
        let (left, _) = create_beside(&file).expect("the first name");
        replace(&file, b"shape").expect("another name is free");
        assert_eq!(std::fs::read(&file).expect("the file"), b"shape");
        assert_eq!(std::fs::read(&left).expect("not ours to remove"), b"");
    }

    #[test]
    fn a_failed_write_names_its_cause_after_every_name_is_taken() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("module.shape");
        for _ in 0..NAMES_MAX {
            create_beside(&file).expect("a free name");
        }
        assert_eq!(replace(&file, b"shape").expect_err("none is free").kind(), ErrorKind::AlreadyExists);
        assert!(!file.exists());
    }
}
