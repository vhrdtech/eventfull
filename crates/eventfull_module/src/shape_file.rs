//! The shape file beside a module's program.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fmt, io};

use eventfull_module_api::{SHAPE_FILE_SUFFIX, Shape, ShapeError, ShapeOwned};
use shrink_wrap::SerializeShrinkWrapOwned;

/// The path of the shape file of `program`: its whole name with [SHAPE_FILE_SUFFIX] after it.
pub fn shape_file_of(program: &Path) -> PathBuf {
    let mut name = OsString::from(program);
    name.push(SHAPE_FILE_SUFFIX);
    PathBuf::from(name)
}

/// Writes the shape file of `program`. Gives its path.
///
/// # Errors
///
/// A shape no host would take, or a file that can't be written.
pub fn write_shape_file(program: &Path, shape: &ShapeOwned) -> Result<PathBuf, ShapeFileError> {
    let file = shape_file_of(program);
    let bytes = bytes(shape)?;
    // TODO(MOD-2): written beside and renamed, so a reader never sees half a file
    match std::fs::write(&file, bytes) {
        Ok(()) => Ok(file),
        Err(cause) => Err(ShapeFileError::Io { file, cause }),
    }
}

/// Whether the shape file of `program` holds `shape`, byte for byte.
///
/// # Errors
///
/// A shape no host would take, no file, or a file with other bytes.
pub fn check_shape_file(program: &Path, shape: &ShapeOwned) -> Result<(), ShapeFileError> {
    let file = shape_file_of(program);
    let bytes = bytes(shape)?;
    // TODO(MOD-2): read at most SHAPE_MAX and one byte more
    match std::fs::read(&file) {
        Ok(found) if found == bytes => Ok(()),
        Ok(_) => Err(ShapeFileError::OutOfDate { file }),
        Err(cause) => Err(ShapeFileError::Io { file, cause }),
    }
}

/// The bytes of `shape`, as a host will read them.
fn bytes(shape: &ShapeOwned) -> Result<Vec<u8>, ShapeFileError> {
    let bytes = shape.to_ww_bytes_owned().map_err(ShapeFileError::Encode)?;
    Shape::read(&bytes).map_err(ShapeFileError::Shape)?;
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
    /// The file could not be read or written.
    Io {
        /// The shape file.
        file: PathBuf,
        /// What the system said.
        cause: io::Error,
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
            Self::Io { file, .. } => write!(f, "the shape file {} can't be read or written", file.display()),
            Self::OutOfDate { file } => write!(f, "the shape file {} is out of date: run the program with --shape", file.display()),
        }
    }
}

impl std::error::Error for ShapeFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(cause) => Some(cause),
            Self::Shape(cause) => Some(cause),
            Self::Io { cause, .. } => Some(cause),
            Self::OutOfDate { .. } => None,
        }
    }
}
