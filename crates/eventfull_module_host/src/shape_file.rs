//! A module as its two files tell it: the program and the shape file beside it.

use std::path::{Path, PathBuf};
use std::{fmt, io};

use eventfull_module_api::{ShapeError, ShapeOwned};

/// A program, its shape and the hash of both files. Read without starting the program.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ModuleFile {
    /// The program.
    pub program: PathBuf,
    /// What it says about itself, within every limit.
    pub shape: ShapeOwned,
    /// The program and its shape file together.
    pub hash: ModuleHash,
}

/// The SHA-256 of a program and its shape file together: either one changed is another module.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleHash(pub(crate) [u8; 32]);

impl fmt::Display for ModuleHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ModuleHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModuleHash({self})")
    }
}

/// Reads the shape file of `program` and hashes both files. Never starts the program.
///
/// # Errors
///
/// No shape file, one that is too long or not a shape, or a file that can't be read.
pub fn read_module(program: &Path) -> Result<ModuleFile, ModuleFileError> {
    // TODO(MOD-3): the shape file through Shape::read, at most SHAPE_MAX bytes; the hash of both files
    Err(ModuleFileError::NoShape { program: program.to_owned() })
}

/// Why a program is not a module the host can use.
#[derive(Debug)]
#[non_exhaustive]
pub enum ModuleFileError {
    /// No shape file is beside the program. It is never started to find out.
    NoShape {
        /// The program.
        program: PathBuf,
    },
    /// The shape file is longer than a shape may be.
    TooLong {
        /// The shape file.
        file: PathBuf,
    },
    /// The shape file does not hold a shape the host takes.
    Shape {
        /// The shape file.
        file: PathBuf,
        /// What is wrong with it.
        cause: ShapeError,
    },
    /// The program or its shape file could not be read, or is not a plain file.
    Io {
        /// Which file.
        file: PathBuf,
        /// What the system said.
        cause: io::Error,
    },
}

impl fmt::Display for ModuleFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoShape { program } => write!(f, "{} has no shape file beside it", program.display()),
            Self::TooLong { file } => write!(f, "the shape file {} is too long", file.display()),
            Self::Shape { file, .. } => write!(f, "the shape file {} is refused", file.display()),
            Self::Io { file, .. } => write!(f, "{} can't be read", file.display()),
        }
    }
}

impl std::error::Error for ModuleFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoShape { .. } | Self::TooLong { .. } => None,
            Self::Shape { cause, .. } => Some(cause),
            Self::Io { cause, .. } => Some(cause),
        }
    }
}
