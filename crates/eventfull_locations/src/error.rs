//! Why a location could not be made, used, removed or forgotten.

use std::io;
use std::path::PathBuf;

use exact_units::Bytes;

use crate::{LocationId, Offline};

/// Why a location could not be made, used, removed or forgotten.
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
    /// The location has less free space than a new project leaves.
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
            Self::Marker { .. } | Self::Offline { .. } => None,
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
