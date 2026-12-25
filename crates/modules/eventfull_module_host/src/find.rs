//! The programs in the module folders.

use std::path::{Path, PathBuf};
use std::{fs, io};

use eventfull_module_api::SHAPE_FILE_SUFFIX;

use crate::shape_file::{ReadRoom, link_refused, read_within};
use crate::{ModuleFile, ModuleFileError};

/// The entries of a module folder, files that are no module among them.
const MODULES_MAX: usize = 1024;
/// The entries of the folder of one module.
const ENTRIES_MAX: usize = 256;
/// The programs read in the folder of one module. More than one is rare.
const PROGRAMS_MAX: usize = 16;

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
    /// The program. The module's own folder, or the whole module folder, where that is what can't be used. Its name may
    /// hold any character: a dialog shows it through [path_text](crate::path_text).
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
///   the person allowed must not change with a target somewhere else. The folders in `folders` themselves may be links;
///   one whose target is not there is listed with that error.
/// - It reads every program whole to hash it, up to the limits below: seconds, and minutes from a slow disk. Never call it
///   on the thread of a window.
/// - A folder that can't be read, or has more than 1,024 entries, is listed itself with its error, and so is a
///   module's own folder with more than 256. The others are still listed. A folder that does not exist has no modules.
/// - It reads at most 16 programs of one module's folder, and in all 4 GiB of programs and 64 MiB of shape files. Each
///   program past that is listed as [TooMany](ModuleFileError::TooMany) or [Skipped](ModuleFileError::Skipped). So the
///   app's own folder goes first: large files in the person's can't keep its modules from being read.
pub fn find(folders: &[ModuleFolder]) -> Vec<Found> {
    let mut found = vec![];
    let mut room = ReadRoom::of_all();
    for folder in folders {
        let place = folder.place;
        match entries(&folder.path, MODULES_MAX) {
            Ok(modules) => {
                for own in modules {
                    match programs(&own) {
                        Ok(programs) => {
                            found.extend(programs.into_iter().enumerate().map(|(at, program)| {
                                let module = if at < PROGRAMS_MAX {
                                    read_within(&program, &mut room)
                                } else {
                                    Err(ModuleFileError::TooMany { program: program.clone(), max: PROGRAMS_MAX })
                                };
                                Found { program, place, module }
                            }));
                        }
                        Err(cause) => found.push(unreadable(&own, place, cause)),
                    }
                }
            }
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => {
                if is_link(&folder.path) {
                    let cause = io::Error::new(cause.kind(), "it is a link whose target is not there");
                    found.push(unreadable(&folder.path, place, cause));
                }
            }
            Err(cause) => found.push(unreadable(&folder.path, place, cause)),
        }
    }
    found
}

/// A folder that can't be used, in the list of modules.
fn unreadable(folder: &Path, place: Place, cause: io::Error) -> Found {
    Found {
        program: folder.to_owned(),
        place,
        module: Err(ModuleFileError::Io { file: folder.to_owned(), cause }),
    }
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
        programs = files.into_iter().filter(|file| is_program(file) || is_broken_link(file)).collect();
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

/// Whether `path` itself is a link.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink())
}

/// Whether `file` is a link that leads nowhere. What it stood for can't be told, so it may have been a program.
fn is_broken_link(file: &Path) -> bool {
    is_link(file) && fs::metadata(file).is_err()
}

/// Whether the system would start `file` as a program, or the file it links to.
#[cfg(unix)]
fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    /// The right to execute, of the owner, the group or others.
    const EXECUTE: u32 = 0o111;

    fs::metadata(file).is_ok_and(|about| about.is_file() && about.permissions().mode() & EXECUTE != 0)
}

/// Whether the system would start `file` as a program, or the file it links to.
#[cfg(not(unix))]
fn is_program(file: &Path) -> bool {
    file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe")) && file.is_file()
}
