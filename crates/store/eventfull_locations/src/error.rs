//! Why a location could not be made, used, removed or forgotten, or a project not moved.

use std::io;
use std::path::PathBuf;

use exact_units::Bytes;

use eventfull_core::ProjectId;
use eventfull_store::StoreError;

use crate::{LocationId, Offline};

/// Why a location could not be made, used, removed or forgotten, or a project not moved.
#[derive(Debug)]
pub enum Error {
    /// A file or folder of a location could not be read or written.
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// A location's marker file does not read as one.
    Marker {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        why: String,
    },
    /// A location is offline, so nothing is written to it.
    Offline {
        /// Its name.
        name: String,
        /// Its folder.
        root: PathBuf,
        /// Why.
        why: Offline,
    },
    /// The call is refused.
    Refused(Refusal),
    /// A project could not move.
    Move(MoveError),
    /// The app's record of where a project is could not be read or written ([`MoveRecords`](crate::MoveRecords)).
    Record(Box<dyn core::error::Error + Send + Sync>),
}

/// Why a project could not move ([`ProjectMove`](crate::ProjectMove)).
#[derive(Debug)]
pub enum MoveError {
    /// The project is in the location it would move to.
    Here {
        /// The location's name.
        name: String,
    },
    /// The target location holds something at the project's path.
    Taken {
        /// What is there.
        path: PathBuf,
    },
    /// The project holds a move file: a move of it has not ended ([`Locations::recover_moves`](crate::Locations::recover_moves)).
    Unfinished {
        /// The move file.
        path: PathBuf,
    },
    /// The project is open to write.
    Busy {
        /// Its project file.
        path: PathBuf,
    },
    /// The project holds something that is neither a file nor a folder, or a name that is no text.
    NotPlain {
        /// It.
        path: PathBuf,
    },
    /// A folder holds more entries than a move or a recovery takes.
    TooMany {
        /// The folder.
        dir: PathBuf,
        /// How many it takes.
        max: usize,
    },
    /// A project file does not read as a project, or does not open.
    NotAProject {
        /// The file.
        path: PathBuf,
        /// The cause, boxed: a store's error is large.
        source: Box<StoreError>,
    },
    /// The copy's project file is another project.
    NotTheProject {
        /// The copy's project file.
        path: PathBuf,
        /// The source's id.
        expected: ProjectId,
        /// The copy's id.
        found: ProjectId,
    },
    /// A copy differs from its source.
    Differs {
        /// The copy.
        path: PathBuf,
        /// How.
        why: Differ,
    },
    /// A move file does not read as one.
    MoveFile {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        why: String,
    },
    /// The move was cancelled before its copy was placed.
    Cancelled,
    /// A project's path is not a relative path of named parts in text, or not a project file `<name>.wwt`.
    BadPath {
        /// The path.
        path: PathBuf,
    },
}

/// How a copy differs from its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Differ {
    /// A file's size.
    Size,
    /// A file's bytes, read back from the disk.
    Hash,
    /// The files the copy holds.
    Listing,
}

impl core::fmt::Display for MoveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Here { name } => write!(f, "the project is in `{name}` already"),
            Self::Taken { path } => write!(f, "{} is taken", path.display()),
            Self::Unfinished { path } => write!(f, "a move of the project has not ended: {} is there", path.display()),
            Self::Busy { path } => write!(f, "{} is open to write; close it first", path.display()),
            Self::NotPlain { path } => write!(f, "{} is no plain file or folder named in text", path.display()),
            Self::TooMany { dir, max } => write!(f, "{} holds more than {max} entries", dir.display()),
            Self::NotAProject { path, .. } => write!(f, "{} is no project that opens", path.display()),
            Self::NotTheProject { path, expected, found } => {
                write!(f, "{} is project {found:?}, not {expected:?}", path.display())
            }
            Self::Differs { path, why: Differ::Size } => write!(f, "{} has another size than its source", path.display()),
            Self::Differs { path, why: Differ::Hash } => write!(f, "{} reads back other bytes than its source", path.display()),
            Self::Differs { path, why: Differ::Listing } => write!(f, "{} holds other files than its source", path.display()),
            Self::MoveFile { path, why } => write!(f, "{} is no move file: {why}", path.display()),
            Self::Cancelled => write!(f, "the move was cancelled"),
            Self::BadPath { path } => write!(f, "{} is no relative path of a project in text", path.display()),
        }
    }
}

impl core::error::Error for MoveError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::NotAProject { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<MoveError> for Error {
    fn from(error: MoveError) -> Self {
        Self::Move(error)
    }
}

/// Why a call on the locations is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The name is not 1 to 64 bytes of text without a control character or a space at either end.
    BadName {
        /// The name given.
        name: String,
    },
    /// The path is not an absolute path to a folder that exists.
    NotAFolder {
        /// The path given.
        root: PathBuf,
    },
    /// This PC remembers as many locations as it takes.
    TooMany {
        /// How many it takes beside the base.
        max: usize,
    },
    /// The folder is a location already, or its marker is online at another path too.
    Known {
        /// The folder.
        root: PathBuf,
        /// The location's name.
        name: String,
    },
    /// The folder holds the marker of another library's location ([`Membership::BaseLibrary`](crate::Membership)).
    OtherLibrary {
        /// The folder.
        root: PathBuf,
        /// The library its marker names; none for a marker that names none.
        library: Option<LocationId>,
    },
    /// The folder holds files and no marker: only an empty folder becomes a location.
    NotEmpty {
        /// The folder.
        root: PathBuf,
    },
    /// The base is never removed or forgotten.
    Base,
    /// This PC has not seen the location.
    NoSuch {
        /// Its id.
        id: LocationId,
    },
    /// New projects go to the location.
    NewProjects {
        /// Its name.
        name: String,
    },
    /// The location is online: a forget would last until the next refresh finds it again.
    Online {
        /// Its name.
        name: String,
    },
    /// The location holds files beside its marker.
    HoldsFiles {
        /// Its name.
        name: String,
    },
    /// The location has less free space than a new project leaves, or than a moved project takes and leaves.
    Full {
        /// Its name.
        name: String,
        /// Its free space.
        free: Bytes<u64>,
        /// The free space to leave.
        min: Bytes<u64>,
    },
}

impl core::fmt::Display for Refusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadName { name } => {
                write!(
                    f,
                    "location name {name:?} is not 1 to 64 bytes without a control character or a space at either end"
                )
            }
            Self::NotAFolder { root } => write!(f, "{} is not an absolute path to a folder", root.display()),
            Self::TooMany { max } => write!(f, "this PC remembers {max} locations beside the base, as many as it takes; forget one first"),
            Self::Known { root, name } => write!(f, "{} is the location `{name}` already", root.display()),
            Self::OtherLibrary { root, library: Some(library) } => {
                write!(f, "{} is a location of another library, {library}", root.display())
            }
            Self::OtherLibrary { root, library: None } => write!(f, "{} is a location of no library", root.display()),
            Self::NotEmpty { root } => write!(f, "{} holds files and no marker; only an empty folder becomes a location", root.display()),
            Self::Base => write!(f, "the base is never removed or forgotten"),
            Self::NoSuch { id } => write!(f, "this PC has not seen location {id}"),
            Self::NewProjects { name } => write!(f, "new projects go to `{name}`; send them to another location first"),
            Self::Online { name } => write!(f, "`{name}` is online and would show again at once; remove it instead"),
            Self::HoldsFiles { name } => write!(f, "`{name}` holds files beside its marker; move them first"),
            Self::Full { name, free, min } => write!(f, "`{name}` has {} bytes free, below the {} to leave free", free.get(), min.get()),
        }
    }
}

impl core::error::Error for Refusal {}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Marker { path, why } => write!(f, "{} is no location's marker: {why}", path.display()),
            Self::Offline { name, root, why } => write!(f, "location `{name}` at {} is offline: {why}", root.display()),
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::Move(error) => write!(f, "{error}"),
            Self::Record(error) => write!(f, "the project's record: {error}"),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            // printed by `Display` after the path: only what is under it is a cause
            Self::Io { source, .. } => source.source(),
            // transparent: its own text is the refusal's
            Self::Refused(refusal) => refusal.source(),
            Self::Move(error) => error.source(),
            Self::Record(error) => Some(error.as_ref()),
            Self::Marker { .. } | Self::Offline { .. } => None,
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
