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
    CallOwned, ClockRef, EntryRef, Missing, ProjectModel, Refusal, UserItemOwned, UserRefusal, WIRE_OF_HELD_IN_MEMORY, WIRE_OF_KEEP_AROUND,
    WIRE_OF_KEEP_FOLDERS, WIRE_OF_KEEP_OVERVIEWS, WIRE_OF_KEEP_RULES, WIRE_OF_LARGE_BLOBS, WIRE_OF_NEEDS, WIRE_OF_OWNED_CLOCKS,
    WIRE_OF_PATHS, WIRE_OF_WITHHELD_PUTS, WIRE_WITHOUT_BLOBS, WireVersion, entry::ItemEditOwned, model::Applied, paths::PathValueOwned,
    project::Limit,
};

/// Bytes of the longest blob a build before [WIRE_OF_LARGE_BLOBS](crate::WIRE_OF_LARGE_BLOBS) takes. No limit of the
/// format: a file with a longer one states that wire, so such a build refuses it. A host may set a limit of its own.
pub const LARGE_BLOB_BYTES: u64 = 64 << 20;
/// Tracks a project's blobs are written to, one blob at a time each ([StoredBlob::lane]). A store keeps one for what it
/// stores again itself, so that many less one are put side by side.
pub const BLOB_LANES_MAX: u16 = 16;
/// Blobs one project holds.
pub const BLOBS_MAX: usize = 65_536;
/// Blobs one user item names ([UserItem::attachments](crate::UserItem::attachments)).
pub const ATTACHMENTS_MAX: usize = 64;

/// Bytes in the project file: which, and where they lie on one of the project's attachments tracks, ww_tape bytes tracks.
///
/// The hash decides whose bytes they are: a lane, a value or parts that name another's, or none, make this one blob
/// damaged and show no other's bytes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct StoredBlob {
    pub blob: BlobRef,
    /// The value that holds them, by its id: its first part's item number.
    pub value: u64,
    /// The parts it takes, its seal included, numbered on from the first.
    pub parts: u64,
    /// Which of the attachments tracks the value lies on, below [BLOB_LANES_MAX]. A track takes one value at a time, so
    /// one put while another is still written goes to the next.
    #[default = 0]
    #[since = "w4.19"]
    pub lane: u16,
}

impl StoredBlob {
    /// The item numbers of its parts.
    pub fn items(&self) -> core::ops::Range<u64> {
        self.value..self.value.saturating_add(self.parts)
    }

    /// Whether a reader before [WIRE_OF_LARGE_BLOBS](crate::WIRE_OF_LARGE_BLOBS) would lose it, or take the value of
    /// another lane for it: it is longer than [LARGE_BLOB_BYTES], or on a lane above 0.
    pub fn needs_large_blobs(&self) -> bool {
        self.blob.len > LARGE_BLOB_BYTES || self.lane > 0
    }
}

/// Bytes no longer in the project file, by their hashes.
#[derive_shrink_wrap(owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct DropBlobs<'i> {
    pub hashes: RefVec<'i, ContentHash>,
}

#[cfg(feature = "std")]
impl ProjectModel {
    /// Refused when `blob` can't be put: one more than [BLOBS_MAX]. Its length is the host's to limit.
    pub fn check_blob(&self, blob: &BlobRef) -> Result<(), Refusal> {
        if self.state.blobs.len() >= BLOBS_MAX && !self.state.blobs.contains_key(&blob.hash) {
            return Err(Refusal::User(UserRefusal::OverLimit(Limit::Blobs)));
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
    /// call or its inverse, as an undo or a redo of it brings its items back. An entry the model let go of
    /// ([Self::compacted]) is not undone. Bytes put and not named yet are not among them: whoever put them knows.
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

    /// Whether `call` puts an item or a path's value that names bytes neither this project nor one beneath holds, where what it
    /// changes does not name them already: a picture lost before is lost either way. False while a project beneath is not found.
    pub(crate) fn puts_without_bytes(&self, call: &CallOwned) -> bool {
        let of_items = items_of(call).into_iter().any(|item| {
            let before = self.state.items.get(&item.id).map(|i| i.attachments.as_slice()).unwrap_or_default();
            item.attachments.iter().any(|b| !before.contains(b) && self.lacks_blob(b))
        });
        let named = |b: &BlobRef| {
            let mut before = call.path_edits().iter().filter_map(|e| self.state.paths.get(e.path()?));
            before.any(|v| v.needed_blobs().any(|n| n == *b))
        };
        of_items || call.path_values().flat_map(PathValueOwned::needed_blobs).any(|b| self.lacks_blob(&b) && !named(&b))
    }

    /// Whether neither this project nor one beneath holds `blob`, each of them found.
    fn lacks_blob(&self, blob: &BlobRef) -> bool {
        let held = self.state.blobs.get(&blob.hash).is_some_and(|s| s.blob == *blob);
        !held && self.unresolved().is_empty() && self.bands().into_iter().all(|(_, beneath)| beneath.lacks_blob(blob))
    }

    /// The blobs `call` or what undoes it names that the project doesn't hold, each once: those of the items it puts and
    /// of the versions it takes away, a deleted item's children among them. An undo, a redo or a revert puts what
    /// undoes the last turn of the edit it leads to. In a project resting on another they may be that one's.
    pub fn unheld_blobs(&self, call: &CallOwned) -> std::collections::BTreeSet<BlobRef> {
        let calls = call.of().map_or(core::slice::from_ref(call), |of| self.taking_back(of));
        let mut named = std::collections::BTreeSet::new();
        for c in calls {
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
    /// [WIRE_OF_NEEDS] with a need, [WIRE_OF_HELD_IN_MEMORY] with data held in memory only or lost there,
    /// [WIRE_OF_KEEP_OVERVIEWS] with an overview of what a rule let go of, [WIRE_OF_KEEP_AROUND] with a rule that keeps around
    /// items, [WIRE_OF_KEEP_FOLDERS] with the marks of judges,
    /// [WIRE_OF_KEEP_RULES] with a keep rule or what one left, [WIRE_OF_WITHHELD_PUTS] with a withheld put or a
    /// [ShowPuts](crate::ShowPuts), [WIRE_OF_PATHS] once it has a path or
    /// keeps a clock of places, [WIRE_OF_LARGE_BLOBS] with a blob that [needs it](StoredBlob::needs_large_blobs), [WIRE_OF_OWNED_CLOCKS] with another blob or a clock named by its run,
    /// else [WIRE_WITHOUT_BLOBS].
    pub fn wire(&self) -> WireVersion {
        if !self.state.needs.is_empty() {
            return WIRE_OF_NEEDS;
        }
        if self.has_data_in_memory() || self.held_calls().any(CallOwned::is_of_memory) {
            return WIRE_OF_HELD_IN_MEMORY;
        }
        if self.has_overviews() || self.held_calls().any(CallOwned::has_overview) {
            return WIRE_OF_KEEP_OVERVIEWS;
        }
        if self.has_rules_around() || self.held_calls().any(CallOwned::keeps_around) {
            return WIRE_OF_KEEP_AROUND;
        }
        if self.has_judges() || self.held_calls().any(CallOwned::is_of_judges) {
            return WIRE_OF_KEEP_FOLDERS;
        }
        if self.has_keep_rules() || self.held_calls().any(CallOwned::is_of_keep_rules) {
            return WIRE_OF_KEEP_RULES;
        }
        let blobs = !self.state.blobs.is_empty()
            || self.state.items.values().any(|i| !i.attachments.is_empty())
            || self.held_calls().any(|c| c.wire() > WIRE_WITHOUT_BLOBS);
        let of_run = |clock: &ClockRef| clock.run.is_some();
        let clocks = self.state.items.values().any(names_clock_of_run)
            || self.state.manual_pairs().any(|(from, to)| of_run(&from) || of_run(&to))
            || self.state.runs.values().any(|r| !r.clocks.is_empty())
            || !self.state.kept.is_empty();
        let withheld = !self.state.withheld.is_empty() || !self.prepared.is_empty();
        if withheld || self.held_calls().any(CallOwned::is_of_withheld) {
            return WIRE_OF_WITHHELD_PUTS;
        }
        let places = self.state.kept.values().any(|k| k.clocks.iter().any(|c| c.places));
        if places || !self.paths.names.is_empty() {
            return WIRE_OF_PATHS;
        }
        let large_in_call = |c: &CallOwned| matches!(c, CallOwned::PutBlob(b) if b.needs_large_blobs());
        if self.state.blobs.values().any(StoredBlob::needs_large_blobs) || self.held_calls().any(large_in_call) {
            return WIRE_OF_LARGE_BLOBS;
        }
        if blobs || clocks {
            WIRE_OF_OWNED_CLOCKS
        } else {
            WIRE_WITHOUT_BLOBS
        }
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
    /// or the run whose clock the call names, and so take another clock; one of [WIRE_OF_OWNED_CLOCKS] would lose paths, and
    /// blobs that [need more](StoredBlob::needs_large_blobs); one of [WIRE_OF_PATHS] would show withheld puts; one of
    /// [WIRE_OF_WITHHELD_PUTS] would take what a rule dropped for lost; one of [WIRE_OF_KEEP_RULES] would lose judges' marks; one of
    /// [WIRE_OF_KEEP_FOLDERS] would keep nothing around items; one of [WIRE_OF_KEEP_AROUND] would lose the overview of what is gone; one of
    /// [WIRE_OF_KEEP_OVERVIEWS] would take what was in memory only for lost; one of [WIRE_OF_HELD_IN_MEMORY] would pass over a
    /// need.
    pub fn wire(&self) -> WireVersion {
        if self.is_need() {
            return WIRE_OF_NEEDS;
        }
        if self.is_of_memory() {
            return WIRE_OF_HELD_IN_MEMORY;
        }
        if self.has_overview() {
            return WIRE_OF_KEEP_OVERVIEWS;
        }
        if self.keeps_around() {
            return WIRE_OF_KEEP_AROUND;
        }
        if self.is_of_judges() {
            return WIRE_OF_KEEP_FOLDERS;
        }
        if self.is_of_keep_rules() {
            return WIRE_OF_KEEP_RULES;
        }
        if self.is_of_withheld() {
            return WIRE_OF_WITHHELD_PUTS;
        }
        let places = matches!(self, Self::Compact(c) if c.clocks.iter().any(|c| c.places));
        if places || matches!(self, Self::EditPaths(_)) {
            return WIRE_OF_PATHS;
        }
        if matches!(self, Self::PutBlob(b) if b.needs_large_blobs()) {
            return WIRE_OF_LARGE_BLOBS;
        }
        let clocks = matches!(self, Self::Compact(c) if !c.clocks.is_empty()) || !self.clocks_of_runs().is_empty();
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
    if let CallOwned::DeleteItem(d) = call {
        return vec![d.id];
    }
    let deletes = call.item_edits().iter().filter_map(|e| match e {
        ItemEditOwned::Delete(d) => Some(d.id),
        _ => None,
    });
    deletes.collect()
}

/// Whether an anchor of `item`, or a source of the clip it holds, names a clock by the run that defines it.
#[cfg(feature = "std")]
fn names_clock_of_run(item: &UserItemOwned) -> bool {
    let clip = || item.clip().and_then(Result::ok).is_some_and(|c| c.sources.iter().any(|s| s.run.is_some()));
    item.anchors.iter().any(|a| a.run.is_some()) || clip()
}

/// The user items `call` puts.
#[cfg(feature = "std")]
pub(crate) fn items_of(call: &CallOwned) -> Vec<&UserItemOwned> {
    match call {
        CallOwned::PutItem(item) => vec![item],
        CallOwned::PutItems(p) => p.items.iter().map(|n| &n.item).collect(),
        _ => {
            let puts = call.item_edits().iter().filter_map(|e| match e {
                ItemEditOwned::Put(item) => Some(item),
                _ => None,
            });
            puts.collect()
        }
    }
}
