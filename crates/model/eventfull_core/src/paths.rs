//! Paths of a project (CORE-236): files, tables, scripts and settings, each a value under a name such as
//! `data/bench/gain`.
//!
//! A path starts with one of four roots ([PathRoot]) and names a [PathValue], or nothing once removed. One
//! [EditPaths] changes several, all or none, and one undo takes it back. A value replaced or removed stays as a version
//! of its path ([ProjectModel::path_versions]).
//!
//! Paths are compared by their exact bytes. What a name may be on a disk is the application's to check: the rules here
//! keep a path readable and its parts apart.

use shrink_wrap::prelude::*;

use crate::ids::{BlobRef, RunId};
use ww_tape::TypedItem;
#[cfg(feature = "std")]
use ww_tape::TypedItemOwned;

#[cfg(feature = "std")]
use crate::{
    CallOwned, EntryMark, EntryRef, Missing, ProjectModel, Refusal, UserRefusal,
    model::{Applied, Subject},
    slots::{PathVersionKey, PathVersionSlotOwned},
};
#[cfg(feature = "std")]
use std::{
    cell::LazyCell,
    collections::{BTreeMap, BTreeSet},
};

/// Bytes of one path.
pub const PATH_BYTES_MAX: usize = 1024;
/// Paths one [EditPaths] changes, so a folder of half as many is moved by one: with names of 40 bytes and values of a few
/// tens, the entry and what undoes it stay within 4 MiB.
pub const EDIT_PATHS_MAX: usize = 16_384;
/// Bytes of one typed value. A longer one is a blob.
pub const PATH_VALUE_BYTES_MAX: usize = 256 << 10;
/// Bytes of all typed values one [EditPaths] puts, replaces and removes together: its entry holds each, to do it and to
/// undo it.
pub const PATH_EDIT_BYTES_MAX: usize = 3 << 20;
/// Runs one value names, and blobs it names beside its own.
pub const PATH_NAMED_MAX: usize = 256;
/// Bytes of a media type.
pub const MEDIA_TYPE_BYTES_MAX: usize = 255;

/// What the first part of a path says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathRoot {
    /// `files/`: files kept as they are.
    Files,
    /// `data/`: tables and grids.
    Data,
    /// `scripts/`: scripts.
    Scripts,
    /// `settings/`: settings of the project.
    Settings,
}

impl PathRoot {
    /// Every root.
    pub const ALL: [Self; 4] = [Self::Files, Self::Data, Self::Scripts, Self::Settings];

    /// The first part of its paths, without the `/`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Data => "data",
            Self::Scripts => "scripts",
            Self::Settings => "settings",
        }
    }

    /// The root of `path`, which breaks no rule of a path.
    pub fn of(path: &str) -> Result<Self, PathFault> {
        if path.len() > PATH_BYTES_MAX {
            return Err(PathFault::TooLong);
        }
        let (first, rest) = path.split_once('/').ok_or(PathFault::NoRoot)?;
        let root = Self::ALL.into_iter().find(|r| r.name() == first).ok_or(PathFault::NoRoot)?;
        let is_part = |part: &str| !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control);
        if rest.split('/').all(is_part) {
            Ok(root)
        } else {
            Err(PathFault::BadPart)
        }
    }
}

/// The name of a path where names have one size, a [SlotKey](crate::SlotKey) for one: the BLAKE3 hash of its bytes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct PathKey(pub [u8; 32]);

impl PathKey {
    /// The key of `path`.
    pub fn of(path: &str) -> Self {
        Self(ww_tape::piece::payload_hash(path.as_bytes()))
    }
}

/// What a path names.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PathValue<'i> {
    pub content: PathContent<'i>,
    /// The runs it needs, each once. The first holds its data, a table's rows: it keeps them while the path or an older
    /// version of it is there. The others define what it names, such as the clock of a column: they may lose data. None
    /// of them is deleted while the path is there.
    pub runs: RefVec<'i, RunId>,
    /// The blobs it needs beside its own, each once.
    pub blobs: RefVec<'i, BlobRef>,
}

/// The value itself.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum PathContent<'i> {
    /// Bytes in the project file.
    Blob(PathBlob<'i>),
    /// A value of a type, at most [PATH_VALUE_BYTES_MAX] bytes.
    Typed(TypedItem<'i>),
}

/// Bytes a path names, as whoever put them says what they are.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct PathBlob<'i> {
    pub blob: BlobRef,
    /// Such as `text/csv`, at most [MEDIA_TYPE_BYTES_MAX] bytes; none where it is not known.
    pub media_type: Option<&'i str>,
}

/// Paths one entry changes, all or none, each once, at most [EDIT_PATHS_MAX].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct EditPaths<'i> {
    pub edits: RefVec<'i, PathEdit<'i>>,
}

/// One change of an [EditPaths].
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum PathEdit<'i> {
    /// A value put at a path, new or over the one there.
    Put(PutPath<'i>),
    /// Nothing at a path from now on.
    Remove(RemovePath<'i>),
}

/// A value put at `path`.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct PutPath<'i> {
    pub path: &'i str,
    pub value: PathValue<'i>,
    /// The path this value was at before: a rename or a move, whose [EditPaths] removes it there. The older versions
    /// are those of that path.
    pub moved_from: Option<&'i str>,
}

/// The value at `path` removed.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct RemovePath<'i> {
    pub path: &'i str,
}

/// Why an [EditPaths] is refused: its first edit at fault, from 0, and the fault.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct PathRefusal {
    pub edit: u32,
    pub why: PathFault,
}

/// What is wrong with a path or its value.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u8)]
pub enum PathFault {
    /// It does not start with a root ([PathRoot]) and a `/`.
    NoRoot,
    /// A part is empty, `.` or `..`, or holds a control character.
    BadPart,
    /// It is longer than [PATH_BYTES_MAX].
    TooLong,
    /// The call names the path twice.
    Twice,
    /// Nothing is there to remove.
    NotThere,
    /// Its typed value is longer than [PATH_VALUE_BYTES_MAX], or the values up to this edit, with those they replace,
    /// than [PATH_EDIT_BYTES_MAX].
    ValueBytes,
    /// Its media type is longer than [MEDIA_TYPE_BYTES_MAX].
    MediaType,
    /// It names more than [PATH_NAMED_MAX] runs or blobs.
    Named,
    /// It says it was moved, and the call does not remove the path it was at.
    NotMoved,
    /// An edit of a kind a newer revision writes.
    UnknownEdit,
}

/// One version of a path: a value put or a removal, by an entry in force.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathVersion<'m> {
    /// The entry, who made it and when.
    pub by: EntryMark,
    /// The value from then on; none for a removal.
    pub value: Option<&'m PathValueOwned>,
    /// The path the value was at before ([PutPath::moved_from]).
    pub moved_from: Option<&'m str>,
}

/// The names of all paths a model knows, and the versions slots gave it.
#[cfg(feature = "std")]
#[derive(Debug, Clone, Default)]
pub(crate) struct KnownPaths {
    /// Every path with a version in force or an entry applied, removed ones included.
    pub names: BTreeMap<PathKey, String>,
    /// The versions made before the slots the model started from.
    pub carried: BTreeMap<PathVersionKey, CarriedVersion>,
    /// The place of each version among the edits of its entry, for the entries the model applied.
    edits: BTreeMap<PathVersionKey, usize>,
}

/// What a [PathVersionSlot](crate::PathVersionSlot) says beside its path and its entry, which the model has already.
#[cfg(feature = "std")]
#[derive(Debug, Clone)]
pub(crate) struct CarriedVersion {
    pub value: Option<PathValueOwned>,
    pub moved_from: Option<String>,
}

#[cfg(feature = "std")]
impl KnownPaths {
    /// The entry at `at` made `call`: where each path it changes lies among its edits.
    pub fn note_edits(&mut self, at: EntryRef, call: &CallOwned) {
        self.edits.extend(versions_by(at, call).enumerate().map(|(n, k)| (k, n)));
    }
}

#[cfg(feature = "std")]
impl PathValueOwned {
    /// The blobs it needs, its own first.
    pub fn needed_blobs(&self) -> impl Iterator<Item = BlobRef> + '_ {
        let own = match &self.content {
            PathContentOwned::Blob(b) => Some(b.blob),
            _ => None,
        };
        own.into_iter().chain(self.blobs.iter().copied())
    }

    fn typed_bytes(&self) -> usize {
        match &self.content {
            PathContentOwned::Typed(t) => t.value.len(),
            _ => 0,
        }
    }

    fn fault(&self) -> Option<PathFault> {
        let media = match &self.content {
            PathContentOwned::Blob(b) => b.media_type.as_ref().map_or(0, String::len),
            _ => 0,
        };
        if self.typed_bytes() > PATH_VALUE_BYTES_MAX {
            return Some(PathFault::ValueBytes);
        }
        if media > MEDIA_TYPE_BYTES_MAX {
            return Some(PathFault::MediaType);
        }
        (self.runs.len() > PATH_NAMED_MAX || self.blobs.len() > PATH_NAMED_MAX).then_some(PathFault::Named)
    }
}

#[cfg(feature = "std")]
impl PathEditOwned {
    /// The path it changes; none for an edit of a newer revision.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Put(p) => Some(&p.path),
            Self::Remove(r) => Some(&r.path),
            Self::Unknown(_) => None,
        }
    }

    /// The value it puts; none for a removal.
    pub fn value(&self) -> Option<&PathValueOwned> {
        match self {
            Self::Put(p) => Some(&p.value),
            _ => None,
        }
    }
}

#[cfg(feature = "std")]
impl CallOwned {
    /// The edits of paths this call makes; none for another call.
    pub fn path_edits(&self) -> &[PathEditOwned] {
        match self {
            Self::EditPaths(e) => &e.edits,
            _ => &[],
        }
    }

    /// The values this call puts at paths.
    pub(crate) fn path_values(&self) -> impl Iterator<Item = &PathValueOwned> {
        self.path_edits().iter().filter_map(PathEditOwned::value)
    }
}

#[cfg(feature = "std")]
impl ProjectModel {
    /// The versions of `path` in force, the oldest first: every value put there and every removal. The newest says what
    /// is there now. A path that was moved here starts at the move ([PathVersion::moved_from]).
    pub fn path_versions(&self, path: &str) -> impl Iterator<Item = PathVersion<'_>> + '_ {
        self.versions_of(PathKey::of(path))
    }

    /// The versions in force of the path `key` names, the oldest first.
    fn versions_of(&self, key: PathKey) -> impl Iterator<Item = PathVersion<'_>> + '_ {
        let entries = self.touched.get(&Subject::Path(key)).map_or(&[][..], Vec::as_slice);
        entries.iter().filter_map(move |at| self.path_version(PathVersionKey { path: key, by: *at }))
    }

    /// The version entry `k.by` made of its path; none once the entry is taken back.
    pub(crate) fn path_version(&self, k: PathVersionKey) -> Option<PathVersion<'_>> {
        let by = self.mark(k.by).filter(|m| m.in_force)?;
        if let Some(v) = self.paths.carried.get(&k) {
            return Some(PathVersion { by, value: v.value.as_ref(), moved_from: v.moved_from.as_deref() });
        }
        let edit = self.call_of(k.by)?.path_edits().get(*self.paths.edits.get(&k)?)?;
        let moved_from = match edit {
            PathEditOwned::Put(p) => p.moved_from.as_deref(),
            _ => None,
        };
        Some(PathVersion { by, value: edit.value(), moved_from })
    }

    /// The paths whose value names run `run` now.
    pub fn paths_of_run(&self, run: RunId) -> impl Iterator<Item = &str> {
        self.state.paths.iter().filter(move |(_, v)| v.runs.contains(&run)).map(|(path, _)| path.as_str())
    }

    /// The runs a path needs: those a value there now names, and those of every older version in force, of removed paths
    /// too. Without them an older version put back would name a run whose data is gone.
    pub fn runs_of_paths(&self) -> BTreeSet<RunId> {
        self.runs_with_paths().into_keys().collect()
    }

    /// The runs of [Self::runs_of_paths], each with a path that needs it as [Self::path_needing_run] says.
    pub fn runs_with_paths(&self) -> BTreeMap<RunId, &str> {
        self.runs_of_values(|value| &value.runs)
    }

    /// Those of [Self::runs_with_paths] that hold the data of a value, the first it names.
    pub fn runs_with_data(&self) -> BTreeMap<RunId, &str> {
        self.runs_of_values(|value| value.runs.get(..1).unwrap_or_default())
    }

    /// The runs `of` each value in force, each with a path of such a value.
    fn runs_of_values(&self, of: impl Fn(&PathValueOwned) -> &[RunId]) -> BTreeMap<RunId, &str> {
        let older = self.paths.names.iter().flat_map(|(key, path)| {
            let values = self.versions_of(*key).filter_map(|v| v.value);
            values.map(move |value| (path, value))
        });
        let mut runs = BTreeMap::new();
        for (path, value) in self.state.paths.iter().chain(older) {
            for run in of(value) {
                runs.entry(*run).or_insert(path.as_str());
            }
        }
        runs
    }

    /// A path that needs run `run` ([Self::runs_of_paths]): one whose value names it now, else one with an older version
    /// in force that does.
    pub fn path_needing_run(&self, run: RunId) -> Option<&str> {
        let names = |key: &PathKey| self.versions_of(*key).filter_map(|v| v.value).any(|v| v.runs.contains(&run));
        let older = || self.paths.names.iter().find(|(key, _)| names(key)).map(|(_, path)| path.as_str());
        self.paths_of_run(run).next().or_else(older)
    }

    /// Paths changed by one entry, all or none; one [EditPaths] that puts back what was there undoes it.
    pub(crate) fn edit_paths(&mut self, edit: &EditPathsOwned) -> Applied {
        if edit.edits.len() > EDIT_PATHS_MAX {
            return Err(Refusal::TooMany);
        }
        self.check_edits(&edit.edits)?;
        let mut undo = Vec::with_capacity(edit.edits.len());
        for e in &edit.edits {
            let (path, old) = match e {
                PathEditOwned::Put(p) => (&p.path, self.state.paths.insert(p.path.clone(), p.value.clone())),
                PathEditOwned::Remove(r) => (&r.path, self.state.paths.remove(&r.path)),
                PathEditOwned::Unknown(_) => unreachable!("an unknown edit was refused"),
            };
            self.paths.names.entry(PathKey::of(path)).or_insert_with(|| path.clone());
            undo.push(match old {
                Some(value) => PathEditOwned::Put(PutPathOwned { path: path.clone(), value, moved_from: None }),
                None => PathEditOwned::Remove(RemovePathOwned { path: path.clone() }),
            });
        }
        undo.reverse();
        Ok(vec![CallOwned::EditPaths(EditPathsOwned { edits: undo })])
    }

    fn check_edits(&self, edits: &[PathEditOwned]) -> Result<(), Refusal> {
        let removed: BTreeSet<&str> = edits.iter().filter(|e| e.value().is_none()).filter_map(PathEditOwned::path).collect();
        let mut seen = BTreeSet::new();
        let mut bytes = 0usize;
        for (k, e) in edits.iter().enumerate() {
            let fault = |why| Refusal::User(UserRefusal::Path(PathRefusal { edit: u32::try_from(k).unwrap_or(u32::MAX), why }));
            let path = e.path().ok_or_else(|| fault(PathFault::UnknownEdit))?;
            PathRoot::of(path).map_err(fault)?;
            if !seen.insert(path) {
                return Err(fault(PathFault::Twice));
            }
            let old = self.state.paths.get(path);
            match e {
                PathEditOwned::Put(p) => {
                    if let Some(why) = p.value.fault() {
                        return Err(fault(why));
                    }
                    if p.moved_from.as_deref().is_some_and(|from| !removed.contains(from)) {
                        return Err(fault(PathFault::NotMoved));
                    }
                    self.has_no_hidden_run(&p.value)?;
                }
                _ if old.is_none() => return Err(fault(PathFault::NotThere)),
                _ => {}
            }
            let both = e.value().into_iter().chain(old);
            bytes = both.map(PathValueOwned::typed_bytes).fold(bytes, usize::saturating_add);
            if bytes > PATH_EDIT_BYTES_MAX {
                return Err(fault(PathFault::ValueBytes));
            }
        }
        Ok(())
    }

    fn has_no_hidden_run(&self, value: &PathValueOwned) -> Result<(), Refusal> {
        let hidden = |run: &&RunId| self.state.runs.get(run).is_some_and(|r| r.hidden);
        match value.runs.iter().find(hidden) {
            Some(&run) => Err(Refusal::Hidden { run }),
            None => Ok(()),
        }
    }

    /// Refused when a value `call` puts names a run or bytes the project doesn't hold, unless a value it replaces or
    /// removes names them already: a table whose run is lost still takes a new name. An undo, a redo or a revert that
    /// brings a value back is asked for its runs alone: bytes it needs stay where the entry it takes back is kept.
    pub(crate) fn check_path_names(&self, call: &CallOwned) -> Result<(), Refusal> {
        let Some(of) = call.of() else {
            return self.has_path_names(call, true);
        };
        self.taking_back(of).iter().try_for_each(|c| self.has_path_names(c, false))
    }

    /// [Self::check_path_names] of a call that puts its values itself; `blobs`: of the bytes they need too.
    fn has_path_names(&self, call: &CallOwned, blobs: bool) -> Result<(), Refusal> {
        let edits = call.path_edits();
        let before = || edits.iter().filter_map(|e| self.state.paths.get(e.path()?));
        // made once, and only for a call that names what the project doesn't hold
        let runs_before: LazyCell<BTreeSet<RunId>, _> = LazyCell::new(|| before().flat_map(|v| v.runs.iter().copied()).collect());
        let blobs_before: LazyCell<BTreeSet<BlobRef>, _> = LazyCell::new(|| before().flat_map(PathValueOwned::needed_blobs).collect());
        for value in call.path_values() {
            // a path keeps what its runs hold: one that lost data is named by none that did not name it before
            if let Some(refused) = value.runs.first().filter(|r| !runs_before.contains(*r)).and_then(|r| self.emptied(*r)) {
                return Err(refused);
            }
            let lost = |run: &&RunId| !self.state.runs.contains_key(run) && !runs_before.contains(run);
            if let Some(run) = value.runs.iter().find(lost) {
                return Err(Refusal::Missing(Missing::Run(*run)));
            }
            let held = |b: &BlobRef| self.state.blobs.get(&b.hash).is_some_and(|s| s.blob == *b) || blobs_before.contains(b);
            if let Some(blob) = value.needed_blobs().find(|b| blobs && !held(b)) {
                return Err(Refusal::Missing(Missing::Blob(blob)));
            }
        }
        Ok(())
    }

    /// The refusal of run `run` where a prune or a memory bound removed data of it.
    fn emptied(&self, run: RunId) -> Option<Refusal> {
        let r = self.state.runs.get(&run)?;
        let pruned = r.pruned.keys().next().map(|&track| Refusal::Pruned { run, track });
        pruned.or_else(|| r.evicted.values().any(|e| !e.is_empty()).then_some(Refusal::Removed { run }))
    }

    /// The blobs the paths need: of the values there now, and of the older versions the slots carry.
    pub(crate) fn blobs_of_paths(&self) -> impl Iterator<Item = BlobRef> + '_ {
        let carried = self.paths.carried.values().filter_map(|v| v.value.as_ref());
        self.state.paths.values().chain(carried).flat_map(PathValueOwned::needed_blobs)
    }

    /// The slot of one version.
    pub(crate) fn path_version_slot(&self, k: PathVersionKey) -> Option<PathVersionSlotOwned> {
        let v = self.path_version(k)?;
        Some(PathVersionSlotOwned {
            path: self.paths.names.get(&k.path)?.clone(),
            by: v.by,
            value: v.value.cloned(),
            moved_from: v.moved_from.map(str::to_owned),
        })
    }

    /// Take a version's slot; none when it is not `k`'s, is not in force, or breaks a rule of paths.
    pub(crate) fn take_path_version(&mut self, k: PathVersionKey, slot: PathVersionSlotOwned) -> Option<()> {
        let PathVersionSlotOwned { path, by, value, moved_from } = slot;
        let own = matches!(k.by, EntryRef::Project(p) if p.project == self.project);
        if !own || PathKey::of(&path) != k.path || PathRoot::of(&path).is_err() {
            return None;
        }
        if moved_from.as_ref().is_some_and(|from| PathRoot::of(from).is_err()) {
            return None;
        }
        if by.at != k.by || !by.in_force || value.as_ref().is_some_and(|v| v.fault().is_some()) {
            return None;
        }
        self.carried.insert(k.by, by);
        self.touched.entry(Subject::Path(k.path)).or_default().push(k.by);
        self.paths.names.insert(k.path, path);
        self.paths.carried.insert(k, CarriedVersion { value, moved_from });
        Some(())
    }

    /// Once every slot is taken: the entries of each path in file order (the key order of the slots is another), and at
    /// each path the value of its newest version.
    pub(crate) fn settle_paths(&mut self) {
        let Self { touched, paths, carried, state, .. } = self;
        for (subject, entries) in touched {
            let Subject::Path(key) = subject else { continue };
            entries.sort_by_key(|at| carried.get(at).map(|m| m.place));
            let newest = entries.last().and_then(|by| paths.carried.get(&PathVersionKey { path: *key, by: *by }));
            if let Some((path, value)) = paths.names.get(key).zip(newest.and_then(|v| v.value.clone())) {
                state.paths.insert(path.clone(), value);
            }
        }
    }
}

/// The slots of the versions the entry at `root` made of the paths of `call`.
#[cfg(feature = "std")]
pub(crate) fn versions_by(root: EntryRef, call: &CallOwned) -> impl Iterator<Item = PathVersionKey> + '_ {
    let paths = call.path_edits().iter().filter_map(PathEditOwned::path);
    paths.map(move |path| PathVersionKey { path: PathKey::of(path), by: root })
}
