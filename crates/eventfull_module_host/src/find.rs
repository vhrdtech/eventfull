//! The programs in the module folders.

use std::path::PathBuf;
use std::{fmt, io};

use crate::{ModuleFile, ModuleFileError};

/// A folder with modules, each in a folder of its own: `<folder>/<name>/<program>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleFolder {
    /// The folder. One that does not exist has no modules.
    pub path: PathBuf,
    /// Whose it is.
    pub place: Place,
}

/// Whose folder a module is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// `modules` beside the app: came with it.
    App,
    /// The person's own folder.
    Person,
}

/// A program in a module folder.
#[derive(Debug)]
pub struct Found {
    /// The program.
    pub program: PathBuf,
    /// Whose folder it is in.
    pub place: Place,
    /// What its files say, or why it can't be used, shown in the list of modules.
    pub module: Result<ModuleFile, ModuleFileError>,
}

/// Lists the programs in `folders`, in that order, then by name. Starts nothing.
///
/// # Errors
///
/// A folder that exists and can't be read. What is wrong with one module is in its [Found].
pub fn find(folders: &[ModuleFolder]) -> Result<Vec<Found>, FindError> {
    // TODO(MOD-3): the programs of each folder
    let _ = folders;
    Ok(vec![])
}

/// A module folder that can't be read.
#[derive(Debug)]
pub struct FindError {
    /// The folder.
    pub folder: PathBuf,
    /// What the system said.
    pub cause: io::Error,
}

impl fmt::Display for FindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the module folder {} can't be read", self.folder.display())
    }
}

impl std::error::Error for FindError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}
