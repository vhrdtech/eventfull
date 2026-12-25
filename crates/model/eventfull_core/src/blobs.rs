//! Bytes kept by their hash beside the items that name them (MRK-14): a comment's picture.
//!
//! A project holds bytes once a [PutBlob](Call::PutBlob) says where they lie, until a [DropBlobs](Call::DropBlobs)
//! says they are gone. An item names the bytes it needs in [UserItem::attachments](crate::UserItem::attachments).
//! Neither call is undone: bytes go only once nothing needs them ([ProjectModel::needed_blobs]).

use shrink_wrap::prelude::*;

#[cfg(doc)]
use crate::Call;
use crate::ids::{BlobRef, ContentHash};
#[cfg(feature = "std")]
use crate::{
    CallOwned, ClockRef, EntryRef, Missing, OnOwned, ProjectModel, Refusal, RunId, UserItemOwned, UserRefusal, VERSION,
    WIRE_OF_OWNED_CLOCKS, WIRE_WITHOUT_BLOBS, WireVersion, entry::ItemEditOwned, model::Applied, paths::PathValueOwned, project::Limit,
};
#[cfg(feature = "std")]
use std::collections::BTreeSet;

/// Bytes of one blob: what a reader holds in memory at most. A host sets a lower limit of its own.
pub const BLOB_BYTES_MAX: u64 = 64 << 20;
/// Blobs one project holds.
pub const BLOBS_MAX: usize = 65_536;
/// Blobs one user item names ([UserItem::attachments](crate::UserItem::attachments)).
pub const ATTACHMENTS_MAX: usize = 64;

/// Bytes in the project file: which, and where they lie on the project's attachments track, a ww_tape bytes track.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct StoredBlob {
    pub blob: BlobRef,
    /// The value that holds them, by its id: its first part's item number.
    pub value: u64,
    /// The parts it takes, its seal included, numbered on from the first.
    pub parts: u64,
}

impl StoredBlob {
    /// The item numbers of its parts.
    pub fn items(&self) -> core::ops::Range<u64> {
        self.value..self.value.saturating_add(self.parts)
    }
}

/// Bytes no longer in the project file, by their hashes.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct DropBlobs<'i> {
    pub hashes: RefVec<'i, ContentHash>,
}

#[cfg(feature = "std")]
impl ProjectModel {
    /// Refused when `blob` can't be put: above [BLOB_BYTES_MAX], or one more than [BLOBS_MAX].
    pub fn check_blob(&self, blob: &BlobRef) -> Result<(), Refusal> {
        let over = |limit| Err(Refusal::User(UserRefusal::OverLimit(limit)));
        if blob.len > BLOB_BYTES_MAX {
            return over(Limit::BlobBytes);
        }
        if self.state.blobs.len() >= BLOBS_MAX && !self.state.blobs.contains_key(&blob.hash) {
            return over(Limit::Blobs);
        }
        Ok(())
    }

    /// The bytes of the blobs the project holds, together.
    pub fn attachment_bytes(&self) -> u64 {
        self.state.blobs.values().fold(0, |sum, s| sum.saturating_add(s.blob.len))
    }

    /// Bytes stored, new or again at another place. Refused as [Self::check_blob] says.
    pub(crate) fn put_blob(&mut self, put: &StoredBlob) -> Applied {
        self.check_blob(&put.blob)?;
        self.state.blobs.insert(put.blob.hash, *put);
        Ok(Vec::new())
    }

    /// Bytes gone.
    pub(crate) fn drop_blobs(&mut self, drop: &DropBlobsOwned) {
        for hash in &drop.hashes {
            self.state.blobs.remove(hash);
        }
    }

    /// The hashes of the bytes that must stay: those an item names now, and those of every entry this model holds, its
    /// call or its inverse, as an undo or a redo of it brings its items back. An entry before a cut is held no more, nor
    /// undone. Bytes put and not named yet are not among them: whoever put them knows.
    pub fn needed_blobs(&self) -> std::collections::BTreeSet<ContentHash> {
        let mut needed: std::collections::BTreeSet<ContentHash> =
            self.state.items.values().flat_map(|i| i.attachments.iter().map(|b| b.hash)).collect();
        needed.extend(self.blobs_of_paths().map(|b| b.hash));
        needed.extend(self.held_calls().flat_map(CallOwned::attachments).map(|b| b.hash));
        needed
    }

    /// Refused when an item or a path's value `call` puts names bytes the project doesn't hold ([Missing::Blob]), unless
    /// what it changes names them already: a comment whose picture is lost still takes a new text. A path's runs
    /// likewise ([Missing::Run]).
    ///
    /// Asked of a new call only. An entry read back is applied without it, so a lost blob costs no item.
    pub fn check_attachments(&self, call: &CallOwned) -> Result<(), Refusal> {
        self.check_path_names(call)?;
        for item in items_of(call) {
            let before = self.state.items.get(&item.id).map(|i| i.attachments.as_slice()).unwrap_or_default();
            let held = |b: &BlobRef| self.state.blobs.get(&b.hash).is_some_and(|s| s.blob == *b) || before.contains(b);
            if let Some(blob) = item.attachments.iter().find(|b| !held(b)) {
                return Err(Refusal::Missing(Missing::Blob(*blob)));
            }
        }
        Ok(())
    }

    /// The blobs `call` or what undoes it names that the project doesn't hold, each once: those of the items it puts and
    /// of the versions it takes away, a deleted item's children among them. An undo, a redo or a revert puts what
    /// undoes the entry it names. In a project resting on another they may be that one's.
    pub fn unheld_blobs(&self, call: &CallOwned) -> std::collections::BTreeSet<BlobRef> {
        let inverse = call.of().and_then(|of| self.call_and_inverse(of)).map(|(_, inverse)| inverse);
        let mut named = std::collections::BTreeSet::new();
        for c in inverse.unwrap_or(core::slice::from_ref(call)) {
            named.extend(c.attachments());
            let deleted = items_deleted(c);
            // a delete takes the children along, an edit leaves them as they are
            let children = deleted.iter().filter_map(|id| self.children.get(id)).flatten().copied();
            let ids = items_of(c).into_iter().map(|i| i.id).chain(deleted.iter().copied()).chain(children);
            let now = ids.filter_map(|id| self.state.items.get(&id));
            named.extend(now.flat_map(|i| i.attachments.iter().copied()));
            let replaced = c.path_edits().iter().filter_map(|e| self.state.paths.get(e.path()?));
            named.extend(replaced.flat_map(PathValueOwned::needed_blobs));
        }
        named.retain(|b| !self.state.blobs.contains_key(&b.hash));
        named
    }

    /// The wire version a file of this model states on its project track: the oldest whose reader loses nothing of it.
    /// [VERSION] once it has a path, [WIRE_OF_OWNED_CLOCKS] with a blob or a clock named by its run, else
    /// [WIRE_WITHOUT_BLOBS].
    pub fn wire(&self) -> WireVersion {
        let blobs = !self.state.blobs.is_empty()
            || self.state.items.values().any(|i| !i.attachments.is_empty())
            || self.held_calls().any(|c| c.wire() > WIRE_WITHOUT_BLOBS);
        let of_run = |clock: &ClockRef| clock.run.is_some();
        let clocks = self.state.items.values().any(names_clock_of_run)
            || self.state.manual_pairs().any(|(from, to)| of_run(&from) || of_run(&to))
            || self.state.runs.values().any(|r| !r.clocks.is_empty())
            || !self.state.gone.is_empty();
        if !self.paths.names.is_empty() {
            return VERSION;
        }
        if blobs || clocks {
            WIRE_OF_OWNED_CLOCKS
        } else {
            WIRE_WITHOUT_BLOBS
        }
    }

    /// The runs whose clocks a user item or a manual map segment names.
    pub fn runs_naming_clocks(&self) -> BTreeSet<RunId> {
        let mut runs: BTreeSet<RunId> = self.state.manual_pairs().flat_map(|(from, to)| [from.run, to.run]).flatten().collect();
        for item in self.state.items.values() {
            for a in &item.anchors {
                let of_items = match &a.on {
                    OnOwned::Items { first, .. } => Some(first.run),
                    _ => None,
                };
                runs.extend(a.run.or(of_items));
            }
            if let Some(Ok(clip)) = item.clip() {
                runs.extend(clip.sources.iter().filter_map(|s| s.run));
            }
        }
        runs
    }

    /// The paths whose value names the blob `hash` now.
    pub fn blob_paths(&self, hash: ContentHash) -> impl Iterator<Item = &str> {
        let names = move |v: &PathValueOwned| v.needed_blobs().any(|b| b.hash == hash);
        self.state.paths.iter().filter(move |(_, v)| names(v)).map(|(path, _)| path.as_str())
    }

    /// The items that name the blob `hash` now, by id.
    pub fn blob_users(&self, hash: ContentHash) -> impl Iterator<Item = EntryRef> + '_ {
        let names = move |i: &&UserItemOwned| i.attachments.iter().any(|b| b.hash == hash);
        self.state.items.values().filter(names).map(|i| i.id)
    }
}

#[cfg(feature = "std")]
impl CallOwned {
    /// The blobs the user items and the values of paths this call puts name.
    pub fn attachments(&self) -> impl Iterator<Item = BlobRef> + '_ {
        let of_items = items_of(self).into_iter().flat_map(|i| i.attachments.iter().copied());
        of_items.chain(self.path_values().flat_map(PathValueOwned::needed_blobs))
    }

    /// Whether a reader of [WIRE_WITHOUT_BLOBS] can't take this call whole: it stores or drops blobs, or an item it puts
    /// names one.
    pub fn is_of_blobs(&self) -> bool {
        matches!(self, Self::PutBlob(_) | Self::DropBlobs(_)) || self.attachments().next().is_some()
    }

    /// The oldest wire version a file that takes this call may state. A reader of [WIRE_WITHOUT_BLOBS] would lose blobs,
    /// or the run whose clock an item names, and so take another clock; one of [WIRE_OF_OWNED_CLOCKS] would lose paths.
    pub fn wire(&self) -> WireVersion {
        let clocks = match self {
            Self::PutMapSegment(p) => p.from_run.is_some() || p.to_run.is_some(),
            Self::DropMapSegment(d) => d.from_run.is_some() || d.to_run.is_some(),
            Self::Compact(c) => !c.clocks.is_empty(),
            Self::Prune(p) => !p.clocks.is_empty(),
            Self::EditPaths(_) => return VERSION,
            _ => items_of(self).into_iter().any(names_clock_of_run),
        };
        if clocks || self.is_of_blobs() {
            WIRE_OF_OWNED_CLOCKS
        } else {
            WIRE_WITHOUT_BLOBS
        }
    }
}

/// The ids of the user items `call` deletes; their children are the model's to know.
#[cfg(feature = "std")]
fn items_deleted(call: &CallOwned) -> Vec<EntryRef> {
    match call {
        CallOwned::DeleteItem(d) => vec![d.id],
        CallOwned::EditItems(e) => {
            let deletes = e.edits.iter().filter_map(|e| match e {
                ItemEditOwned::Delete(d) => Some(d.id),
                _ => None,
            });
            deletes.collect()
        }
        _ => Vec::new(),
    }
}

/// Whether an anchor of `item`, or a source of the clip it holds, names a clock by the run that defines it.
#[cfg(feature = "std")]
fn names_clock_of_run(item: &UserItemOwned) -> bool {
    let clip = || item.clip().and_then(Result::ok).is_some_and(|c| c.sources.iter().any(|s| s.run.is_some()));
    item.anchors.iter().any(|a| a.run.is_some()) || clip()
}

/// The user items `call` puts.
#[cfg(feature = "std")]
fn items_of(call: &CallOwned) -> Vec<&UserItemOwned> {
    match call {
        CallOwned::PutItem(item) => vec![item],
        CallOwned::PutItems(p) => p.items.iter().map(|n| &n.item).collect(),
        CallOwned::EditItems(e) => {
            let puts = e.edits.iter().filter_map(|e| match e {
                ItemEditOwned::Put(item) => Some(item),
                _ => None,
            });
            puts.collect()
        }
        _ => Vec::new(),
    }
}
