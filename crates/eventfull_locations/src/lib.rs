//! Storage locations of an app's projects over several drives, as Steam keeps library folders.
//!
//! A location is a folder whose root holds the app's marker file ([`Marker`]: its id, its name). The base is the
//! app's own folder ([`init_base`]); every other location is made once by [`Locations::add`], which writes the marker
//! into an empty folder. From then on the folder is a location on every PC: online while its drive is plugged in,
//! offline while not, never adopted per PC. A PC remembers the locations it has seen ([`Locations::seen`], kept in the
//! app's machine settings) only to show them while they are offline; [`Locations::forget`] drops one, and
//! [`Locations::remove`] deletes a location's marker so it is a location nowhere.
//!
//! Every use checks the marker again ([`Locations::online`]): nothing is written to a location whose marker is not
//! there, so an empty mount point is never filled. An app may hold a location offline longer ([`LocationGate`]).
//! [`Locations::states`] gives each location's state and free space, [`Locations::new_projects`] the location new
//! projects go to while it is online and has room, or the base in its place.
//!
//! [`Locations::refresh`] scans the mount points ([`ScanRoot::system`]) for markers, at a mount's root and one folder
//! down: a new marker is a new location, a known one at another path heals that location's path. A [`Watch`] runs it
//! on a thread at the app's poll interval ([`WatchSettings`]) and reports each change.
//!
//! [`LocationsFinder`] is the store's [`Finder`](eventfull_store::Finder) over the online locations: a project
//! referenced by its id is found after it moved to another location.
//!
//! Whether a marker of another library is a location is the app's choice ([`Membership`]). Each app names its own
//! marker file ([`App`]); a marker Zyablik wrote reads unchanged.
//!
//! [`Locations::plan_move`] moves a project to another location ([`ProjectMove`]): renamed on one file system, else
//! copied, read back past the page cache and compared by hash and by project id. A crash or a cancel at any step leaves
//! the source or the copy whole; [`Locations::recover_moves`] ends or takes back what a crash left, as a move file in
//! the copy ([`MoveRecord`]) and the app's records ([`MoveRecords`]) tell. A move file Zyablik wrote reads unchanged.
//!
//! Its items in `FEATURES.md`: `LOC-1`, `LOC-2`, `LOC-3`, `LOC-5`.

mod discover;
mod error;
mod finder;
mod id;
mod locations;
mod marker;
mod moving;
mod watch;

pub use crate::discover::{Change, Refresh, SCAN_ENTRIES_MAX, ScanRoot, scan};
pub use crate::error::{Differ, Error, MoveError, Refusal};
pub use crate::finder::{DEPTH_MAX_DEFAULT, FILES_MAX_DEFAULT, FinderOptions, LocationsFinder};
pub use crate::id::LocationId;
pub use crate::locations::{
    Fallback, LOCATIONS_MAX, Location, LocationGate, LocationState, Locations, Offline, Target, capacity_bytes, free_bytes, init_base,
};
pub use crate::marker::{App, Marker, Membership, NAME_LEN_MAX};
pub use crate::moving::{
    KeptBecause, LEFTOVER_DEPTH_DEFAULT, LEFTOVER_ENTRIES_MAX, Leftover, MOVE_FILES_MAX, MoveKind, MoveProgress, MoveRecord, MoveRecords,
    MoveSnapshot, MoveStep, MoveWatch, Moved, MovedFile, NoRecords, Placing, Project, ProjectLock, ProjectMove, ProjectShape, Recorded,
    Recovered, Sha256,
};
pub use crate::watch::{POLL_DEFAULT, POLL_MIN, Watch, WatchError, WatchSettings};
