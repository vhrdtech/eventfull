//! Paths of an open project (CORE-236): files, tables, scripts and settings under a name such as `data/bench/gain`.
//!
//! [Store::edit_paths] changes several by one entry, all or none, which one undo takes back. [Store::path_value] reads what is
//! there, [Store::paths_below] lists names a page at a time and [Store::path_versions] tells what was there before,
//! [Store::path_trail] under the names it had earlier too. [Store::move_paths] renames a path or a folder,
//! [Store::restore_path] puts an older version back.
//! The rules of a path and its value are [eventfull_core::EditPaths]'s.
//!
//! The bytes a value names are stored first ([Store::blob_writer]), the runs begun first; an edit that names others is
//! refused ([Missing](eventfull_core::Missing)). The bytes of every version stay, so an older one can be put back.
//!
//! From the first path on, builds that know none refuse the file ([Refused::WireLine](crate::Refused::WireLine)).

mod history;
pub(crate) mod of_writer;
mod typed;
mod undo;
mod watch;
mod write;

pub(crate) use watch::Watches;

pub use typed::{PathEntry, PathReads, PathType, PathTypeRefused, PathValueType, RootTypes};
pub use watch::{PathChange, PathWatch};

use core::ops::Bound;

use eventfull_core::{Actor, EntryMark, EntryRef, PathEditOwned, PathValueOwned, PathVersion};
use exact_units::{Count, units};

use crate::{Store, StoreError};

pub use history::{PathStep, PathTrail};

/// Some of the paths below a folder, in the order of their bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathPage {
    /// Their names, whole
    pub paths: Vec<String>,
    /// Whether there are more after the last of them
    pub more: bool,
}

/// One version of a path: a value put or a removal, by an entry in force.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredPathVersion {
    /// The entry, who made it and when
    pub by: EntryMark,
    /// The value from then on; none for a removal
    pub value: Option<PathValueOwned>,
    /// The path the value was at before, whose versions go on from here backwards
    pub moved_from: Option<String>,
}

impl From<PathVersion<'_>> for StoredPathVersion {
    fn from(v: PathVersion<'_>) -> Self {
        Self {
            by: v.by,
            value: v.value.cloned(),
            moved_from: v.moved_from.map(str::to_owned),
        }
    }
}

impl Store {
    /// Change paths by one entry of the open's actor, all or none, durable as every entry is. Subscribers hear of it.
    ///
    /// At most [EDIT_PATHS_MAX](eventfull_core::EDIT_PATHS_MAX) paths ([Refused::TooManyPaths](crate::Refused::TooManyPaths)).
    /// The entry holds the values put and those they replace, for an undo: together at most
    /// [PATH_EDIT_BYTES_MAX](eventfull_core::PATH_EDIT_BYTES_MAX), and the entry with all its names at most
    /// [ENTRY_BYTES_MAX](crate::project::ENTRY_BYTES_MAX) ([Refused::EntryTooLong](crate::Refused::EntryTooLong)).
    /// Larger values go into blobs ([Store::blob_writer]). A removal keeps the versions, so it makes no room in a state that is full
    /// ([Refused::StateFull](crate::Refused::StateFull)).
    pub fn edit_paths(&self, edits: Vec<PathEditOwned>) -> Result<EntryRef, StoreError> {
        self.edit_paths_as(self.inner.options.project.actor, edits)
    }

    /// [Store::edit_paths] by `actor`.
    pub fn edit_paths_as(&self, actor: Actor, edits: Vec<PathEditOwned>) -> Result<EntryRef, StoreError> {
        self.edit_paths_made(actor, |_| Ok(edits))
    }

    /// What is at `path` now; none where nothing is. In a store open to read, as of its last whole refresh.
    pub fn path_value(&self, path: &str) -> Option<PathValueOwned> {
        self.inner.project.inner().with_state(|s| s.paths.get(path).cloned())
    }

    /// At most `count` of the paths in folder `folder` and the folders in it, `data` or `files/bench`, those after `after`
    /// where one is given: the last of the page before, which need not be there any more. A path named as the folder
    /// itself is not among them. In a store open to read, as of its last whole refresh.
    pub fn paths_below(&self, folder: &str, after: Option<&str>, count: Count<units::Item, u32>) -> PathPage {
        let folder = format!("{}/", folder.trim_end_matches('/'));
        let from = after.filter(|a| **a > *folder).unwrap_or(&folder);
        self.inner.project.inner().with_state(|s| {
            let rest = s.paths.range::<str, _>((Bound::Excluded(from), Bound::Unbounded));
            let mut below = rest.map(|(path, _)| path).take_while(|path| path.starts_with(&folder));
            let paths = below.by_ref().take(count.get() as usize).cloned().collect();
            PathPage { paths, more: below.next().is_some() }
        })
    }

    /// The runs whose data the paths need: those that a value at a path names now, or an older version in force.
    pub fn runs_of_paths(&self) -> std::collections::BTreeSet<eventfull_core::RunId> {
        self.inner.project.inner().with_model(eventfull_core::ProjectModel::runs_of_paths)
    }

    /// The versions of `path` in force, the oldest first; a path that was moved here starts at the move. In a store open to
    /// read, those of the entries read so far: fewer while a file that a compact replaced is read again.
    pub fn path_versions(&self, path: &str) -> Vec<StoredPathVersion> {
        self.inner
            .project
            .inner()
            .with_model(|m| m.path_versions(path).map(StoredPathVersion::from).collect())
    }
}
