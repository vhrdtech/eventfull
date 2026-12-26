//! The types an application takes at the paths of a folder, and what a value of another one is shown as (CORE-238).
//!
//! An application says them when it opens the store ([StoreOptions::with_path_types]); the file says nothing of them. An
//! edit that puts another type there is refused whole ([PathTypeRefused]). What the file holds already is never refused:
//! it stays, undo and redo bring it back, and [Store::path_entry] tells whether the application reads it.

use core::fmt;
use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{
    CallOwned, PathContentOwned, PathEditOwned, PathRoot, PathValueOwned, ProjectModel, PutPathOwned, TypeRefOwned, WireVersion, reads_wire,
};

use crate::{Store, StoreError, StoreOptions};

/// A type an application takes at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathType {
    /// Bytes in the project file, whatever they are.
    Bytes,
    /// Values of the type at `path` in crate `krate`, read by the definition of wire version `reads`: those of its line,
    /// up to its revision ([reads_wire]). A crate that reads two lines allows the type once for each.
    Typed { krate: String, path: String, reads: WireVersion },
}

impl PathType {
    /// Values of the type at `path` in crate `krate` as `reads` and older revisions of its line write them.
    ///
    /// Both names are compared as they are written: a type exported at the root of its crate is allowed under each name
    /// that values state.
    pub fn typed(krate: impl Into<String>, path: impl Into<String>, reads: WireVersion) -> Self {
        Self::Typed { krate: krate.into(), path: path.into(), reads }
    }

    /// The wire version its values are read by, where `stored` names the same type.
    fn reads_of(&self, stored: &TypeRefOwned) -> Option<WireVersion> {
        match self {
            Self::Typed { krate, path, reads } if *krate == stored.krate.crate_id && *path == stored.path => Some(*reads),
            _ => None,
        }
    }
}

impl fmt::Display for PathType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes => write!(f, "bytes"),
            Self::Typed { krate, path, reads } => write!(f, "{krate}::{path} up to {reads}"),
        }
    }
}

/// What a value at a path is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathValueType {
    /// Bytes in the project file.
    Bytes,
    /// A value of this type.
    Typed(TypeRefOwned),
    /// Something only a newer eventfull knows.
    Unknown,
}

impl PathValueType {
    fn of(content: &PathContentOwned) -> Self {
        match content {
            PathContentOwned::Blob(_) => Self::Bytes,
            PathContentOwned::Typed(item) => Self::Typed(item.ty.clone()),
            PathContentOwned::Unknown(_) => Self::Unknown,
        }
    }
}

impl fmt::Display for PathValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bytes => write!(f, "bytes"),
            Self::Typed(ty) => {
                write!(f, "{}::{}", ty.krate.crate_id, ty.path)?;
                match ty.wire {
                    Some(wire) => write!(f, " of {wire}"),
                    None => write!(f, " of no stated version"),
                }
            }
            Self::Unknown => write!(f, "a value of a newer version"),
        }
    }
}

/// The types an application takes, by folder.
///
/// The deepest folder that has any decides alone for the paths in it, and for the path of its own name. Where no folder
/// above a path has any, every value goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootTypes {
    folders: BTreeMap<String, Vec<PathType>>,
}

impl RootTypes {
    /// None yet: every value goes everywhere.
    pub fn new() -> Self {
        Self::default()
    }

    /// Take values of `ty` in folder `prefix`, a root such as `data` or a folder under one, beside those allowed there
    /// before.
    ///
    /// # Panics
    ///
    /// When `prefix` names no folder of a project: it does not start with a root ([PathRoot]), or a part of it is not one
    /// of a path.
    pub fn allow(&mut self, prefix: &str, ty: PathType) -> &mut Self {
        let folder = prefix.trim_end_matches('/');
        let fault = PathRoot::of(&format!("{folder}/x")).err();
        assert!(fault.is_none(), "{prefix:?} is no folder of a project: {fault:?}");
        let types = self.folders.entry(folder.to_owned()).or_default();
        if !types.contains(&ty) {
            types.push(ty);
        }
        self
    }

    /// The deepest folder that decides for `path`, and what it takes.
    fn deciding(&self, path: &str) -> Option<(&str, &[PathType])> {
        let mut at = path;
        loop {
            if let Some((folder, types)) = self.folders.get_key_value(at) {
                return Some((folder.as_str(), types.as_slice()));
            }
            at = at.rsplit_once('/')?.0;
        }
    }

    /// How the application reads `content` at `path`.
    fn reads(&self, path: &str, content: &PathContentOwned) -> PathReads {
        self.deciding(path).map_or(PathReads::Known, |(_, allowed)| reads(allowed, content))
    }

    /// Refused when `call` puts a value at a path that takes no such type. One the project holds already goes: a value put
    /// back from the versions of its path, or moved between paths that the same folder decides for.
    pub(crate) fn check(&self, call: &CallOwned, model: &ProjectModel) -> Result<(), StoreError> {
        if self.folders.is_empty() {
            return Ok(());
        }
        for edit in call.path_edits() {
            let PathEditOwned::Put(put) = edit else { continue };
            let Some((folder, allowed)) = self.deciding(&put.path) else {
                continue;
            };
            if reads(allowed, &put.value.content) == PathReads::Known || self.is_held(put, folder, model) {
                continue;
            }
            return Err(StoreError::PathType(Box::new(PathTypeRefused {
                path: put.path.clone(),
                ty: PathValueType::of(&put.value.content),
                folder: folder.to_owned(),
                allowed: allowed.to_vec(),
            })));
        }
        Ok(())
    }

    /// Whether the project holds what `put` puts, at its path or at the one it comes from, where `folder` decides too.
    fn is_held(&self, put: &PutPathOwned, folder: &str, model: &ProjectModel) -> bool {
        let moved_from = put.moved_from.as_deref().filter(|from| self.deciding(from).is_some_and(|(f, _)| f == folder));
        [Some(put.path.as_str()), moved_from].into_iter().flatten().any(|path| {
            let now = model.state.paths.get(path);
            let before = model.path_versions(path).filter_map(|v| v.value);
            now.into_iter().chain(before).any(|v| v.content == put.value.content)
        })
    }
}

/// How an application that takes `allowed` reads `content`.
fn reads(allowed: &[PathType], content: &PathContentOwned) -> PathReads {
    let ty = PathValueType::of(content);
    let PathValueType::Typed(stored) = &ty else {
        let is_known = ty == PathValueType::Bytes && allowed.contains(&PathType::Bytes);
        return if is_known { PathReads::Known } else { PathReads::Other { ty } };
    };
    let by: Vec<WireVersion> = allowed.iter().filter_map(|t| t.reads_of(stored)).collect();
    if by.iter().any(|r| reads_wire(*r, stored.wire)) {
        return PathReads::Known;
    }
    // past the revision of a line that is read, or on a line after each of them
    let is_newer = |w: WireVersion| by.iter().any(|r| r.same_line(&w) && w > *r) || (!by.is_empty() && by.iter().all(|r| w > *r));
    let wire = stored.wire;
    match wire {
        Some(wire) if is_newer(wire) => PathReads::Newer { wire },
        _ => PathReads::Other { ty },
    }
}

/// Whether the application reads a value, as its [RootTypes] say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathReads {
    /// It does. So is every value where no types were given.
    Known,
    /// The type is one it takes, stored on `wire`, which only a newer version of the application reads.
    Newer { wire: WireVersion },
    /// It is `ty`, which the application does not take there.
    Other { ty: PathValueType },
}

/// What is at a path, and whether the application reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct PathEntry {
    pub value: PathValueOwned,
    pub reads: PathReads,
}

/// Why an edit of paths is refused: it puts a type that the application does not take there. No path was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathTypeRefused {
    /// The first path at fault
    pub path: String,
    /// What the edit puts there
    pub ty: PathValueType,
    /// The folder whose types hold for the path
    pub folder: String,
    /// The types taken there
    pub allowed: Vec<PathType>,
}

impl fmt::Display for PathTypeRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "refused: {:?} can't hold {}; {:?} takes ", self.path, self.ty, self.folder)?;
        for (k, ty) in self.allowed.iter().enumerate() {
            let comma = if k == 0 { "" } else { ", " };
            write!(f, "{comma}{ty}")?;
        }
        Ok(())
    }
}

impl std::error::Error for PathTypeRefused {}

impl StoreOptions {
    /// These options with `types` as what the application takes at paths. They hold for every edit made through the open
    /// store, an agent's too, and are not written into the file.
    pub fn with_path_types(mut self, types: RootTypes) -> Self {
        self.project.path_types = Arc::new(types);
        self
    }
}

impl Store {
    /// What is at `path` now and whether the application reads it, as the types it gave say
    /// ([StoreOptions::with_path_types]); none where nothing is.
    pub fn path_entry(&self, path: &str) -> Option<PathEntry> {
        let value = self.path_value(path)?;
        let reads = self.inner.options.project.path_types.reads(path, &value.content);
        Some(PathEntry { value, reads })
    }
}
