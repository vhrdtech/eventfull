//! The programs in the module folders.

use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

use eventfull_module_api::SHAPE_FILE_SUFFIX;

use crate::shape_file::link_refused;
use crate::{ModuleFile, ModuleFileError, read_module};

/// The entries of a module folder, files that are no module among them.
const MODULES_MAX: usize = 1024;
/// The entries of the folder of one module.
const ENTRIES_MAX: usize = 256;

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
    /// The program. The module's own folder where that is what can't be used.
    pub program: PathBuf,
    /// Whose folder it is in.
    pub place: Place,
    /// What its files say, or why it can't be used, shown in the list of modules.
    pub module: Result<ModuleFile, ModuleFileError>,
}

/// Lists the programs in `folders`, in that order, then by name. Starts nothing.
///
/// - A file `X.shape` in a module's folder names the program `X`, there or not. Other files beside it are not listed.
/// - In a folder without any shape file, each program is listed as one that has none.
/// - A link is not followed: a program, a shape file or a module's own folder that is one is listed as refused. What
///   the person allowed must not change with a target somewhere else. The folders in `folders` themselves may be links.
/// - It reads every program whole to hash it, so it does not belong on the thread of a window.
///
/// # Errors
///
/// A folder that exists and can't be read, or has more than 1,024 entries. What is wrong with one module is in its
/// [Found], also when its own folder has more than 256 entries.
pub fn find(folders: &[ModuleFolder]) -> Result<Vec<Found>, FindError> {
    let mut found = vec![];
    for folder in folders {
        let modules = match entries(&folder.path, MODULES_MAX) {
            Ok(modules) => modules,
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => continue,
            Err(cause) => return Err(FindError { folder: folder.path.clone(), cause }),
        };
        for own in modules {
            let place = folder.place;
            match programs(&own) {
                Ok(programs) => found.extend(programs.into_iter().map(|program| Found { module: read_module(&program), program, place })),
                Err(cause) => found.push(Found {
                    program: own.clone(),
                    place,
                    module: Err(ModuleFileError::Io { file: own, cause }),
                }),
            }
        }
    }
    Ok(found)
}

/// The programs in `own`, an entry of a module folder. A file there is no module and has none.
fn programs(own: &Path) -> io::Result<Vec<PathBuf>> {
    let kind = fs::symlink_metadata(own)?.file_type();
    if kind.is_symlink() {
        // a link to a file is no more a module than the file is
        let to_file = fs::metadata(own).is_ok_and(|target| !target.is_dir());
        return if to_file { Ok(vec![]) } else { Err(link_refused()) };
    }
    if !kind.is_dir() {
        return Ok(vec![]);
    }
    let files = entries(own, ENTRIES_MAX)?;
    let mut programs: Vec<PathBuf> = files.iter().filter(|file| is_shape_file(file)).map(|file| file.with_extension("")).collect();
    if programs.is_empty() {
        programs = files.into_iter().filter(|file| is_program(file)).collect();
    }
    programs.sort();
    Ok(programs)
}

/// What is in `folder`, by name.
fn entries(folder: &Path, max: usize) -> io::Result<Vec<PathBuf>> {
    let mut entries = vec![];
    for entry in fs::read_dir(folder)? {
        if entries.len() == max {
            return Err(io::Error::other(format!("it has more than {max} files and folders")));
        }
        entries.push(entry?.path());
    }
    entries.sort();
    Ok(entries)
}

/// Whether the name of `file` is that of a shape file with a program's name before the suffix.
fn is_shape_file(file: &Path) -> bool {
    file.extension().and_then(|extension| extension.to_str()) == SHAPE_FILE_SUFFIX.strip_prefix('.')
}

/// Whether the system would start `file` as a program.
#[cfg(unix)]
fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    /// The right to execute, of the owner, the group or others.
    const EXECUTE: u32 = 0o111;

    fs::metadata(file).is_ok_and(|about| about.is_file() && about.permissions().mode() & EXECUTE != 0)
}

/// Whether the system would start `file` as a program.
#[cfg(not(unix))]
fn is_program(file: &Path) -> bool {
    file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) && file.is_file()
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
