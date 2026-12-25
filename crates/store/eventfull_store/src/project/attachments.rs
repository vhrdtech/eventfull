//! The bytes of a project's attachments in its pieces: put, read back, let go ([crate::attachments]).
//!
//! Each is a value of the project's attachments track ([ATTACHMENTS_TRACK], a bytes track of the project's own),
//! synced before the [PutBlob](eventfull_core::Call::PutBlob) entry that says where it lies. A crash between the two
//! leaves a value no entry names: never read, and left out by the next compact. The track is defined by the first put,
//! and the project track then states a newer wire version, so a file that never held an attachment stays as an
//! older build wrote it.

use std::collections::BTreeSet;

use eventfull_core::{
    Actor, BlobRef, CallOwned, ContentHash, DropBlobsOwned, EntryRef, EntryTrack, ItemEditOwned, StoredBlob, WIRE_OF_OWNED_CLOCKS,
    WireVersion,
};
use shrink_wrap::prelude::*;
use ww_tape::bytes_track::{BytesOptions, ValueError, ValueId};
use ww_tape::{BlockKind, ClockNum, ItemNum, Items, TapeReader, TrackDefOwned, TrackKind, TrackRepeat, TrackSpec};
use ww_tape_mux::TapeMux;

use super::{Home, ProjectInner, WhenFull, Written, entry_pieces, project_track};
use crate::attachments::{AttachmentError, AttachmentLimits};
use crate::describe::store_key;
use crate::error::{Refused, StoreError};
use crate::live::FolderPieces;
use crate::read::read_err;
use crate::sink::RunTapes;
use crate::sources::{FolderChain, PieceSources, ProjectPieces, default_open_files};
use crate::sync::{Guarded, Shared};

/// Name of the project's attachments track.
pub const ATTACHMENTS_TRACK: &str = "attachments";

/// The attachments track of a project file, on the entry clock `clock`.
fn attachments_track(clock: ClockNum) -> TrackSpec<'static> {
    TrackSpec {
        key: store_key(ATTACHMENTS_TRACK),
        clock,
        dimensions: RefVec::Slice { slice: &[] },
        items: Items::RawBytes,
        label: ATTACHMENTS_TRACK,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Bytes,
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// The identity of the attachments track, as its values are read by it.
fn attachments_id() -> ww_tape::TrackId {
    ww_tape::track_id(store_key(ATTACHMENTS_TRACK), [])
}

/// Whether `t` defines the project's attachments track.
pub(super) fn is_attachments(t: &TrackDefOwned) -> bool {
    t.key == store_key(ATTACHMENTS_TRACK) && t.owner == [0; 32]
}

/// The bytes of `stored`, read from the project's pieces `project`: no more than it states, their length and hash
/// checked against it.
fn read_stored(project: &ProjectPieces, stored: &StoredBlob) -> Result<Vec<u8>, StoreError> {
    let pieces = (project.first()..project.count()).map(|i| project.open(i)).collect::<Result<Vec<_>, _>>()?;
    let readers = pieces.iter().map(|p| TapeReader::open(&**p).map_err(read_err)).collect::<Result<Vec<_>, _>>()?;
    let refs: Vec<_> = readers.iter().collect();
    let changed = || AttachmentError::Changed { blob: stored.blob };
    let mut bytes = Vec::new();
    let value = ValueId(ItemNum::new(stored.value));
    let seal = ww_tape::bytes_track::read_value(&refs, attachments_id(), value, |b: &[u8]| {
        if (bytes.len() as u64).saturating_add(b.len() as u64) > stored.blob.len {
            return Err(changed());
        }
        bytes.extend_from_slice(b);
        Ok(())
    })
    .map_err(|e| match e {
        ValueError::Sink(changed) => StoreError::Read(Box::new(changed)),
        e => StoreError::Read(Box::new(e)),
    })?;
    if seal.len != stored.blob.len || ContentHash(seal.hash) != stored.blob.hash {
        return Err(StoreError::Read(Box::new(changed())));
    }
    Ok(bytes)
}

/// The item numbers the attachments track has in the project's pieces `project`, from their indexes.
fn items_in(project: &ProjectPieces) -> Result<BTreeSet<u64>, StoreError> {
    let mut items = BTreeSet::new();
    for i in project.first()..project.count() {
        let piece = project.open(i)?;
        let reader = TapeReader::open(&*piece).map_err(read_err)?;
        for p in 0..reader.pieces().len() {
            let entries = reader.entries(p).map_err(read_err)?;
            let parts = entries.iter().filter(|e| e.kind == BlockKind::Events && e.track_id == attachments_id());
            items.extend(parts.map(|e| e.first_item.get()));
        }
    }
    Ok(items)
}

/// Whether `call`, made as the entry at `at`, puts an item under an id that entry gives.
fn ids_of_entry(call: &CallOwned, at: EntryRef) -> bool {
    let CallOwned::EditItems(e) = call else { return false };
    let own = |(k, e): (usize, &ItemEditOwned)| matches!(e, ItemEditOwned::Put(i) if at.item_id(k) == Some(i.id));
    e.edits.iter().enumerate().any(own)
}

/// The attachments `w` holds that nothing needs: see [ProjectInner::attachments_unneeded].
fn unneeded(w: &Written) -> Vec<BlobRef> {
    let needed = w.model.needed_blobs();
    let blobs = w.model.state.blobs.values().map(|s| s.blob);
    blobs.filter(|b| !needed.contains(&b.hash) && !w.fresh.contains(&b.hash)).collect()
}

impl ProjectInner {
    /// The bytes one attachment may take in this project.
    pub(crate) fn attachment_bytes_max(&self) -> exact_units::Bytes<u64> {
        self.options.attachments.each
    }

    /// Store `bytes` as an attachment, once: see [Store::put_attachment](crate::Store::put_attachment).
    pub(crate) fn put_attachment(&self, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let AttachmentLimits { each, total } = self.options.attachments;
        let len = bytes.len() as u64;
        let refused = |r| Err(StoreError::Refused(r));
        if len > each.get() {
            return refused(Refused::AttachmentAboveMax { bytes: len, max: each.get() });
        }
        if self.drops_attachments() {
            return refused(Refused::InMemory { what: "an attachment in a project that drops its oldest" });
        }
        self.check_room()?;
        let blob = BlobRef { hash: ContentHash(*blake3::hash(bytes).as_bytes()), len };
        let mux = self.mux()?;
        // before the lock: every stored value is synced before its entry's lock is let go
        mux.flush().map_err(StoreError::Mux)?;
        let mut w = self.lock();
        if w.unwritten {
            return refused(Refused::EntryUnwritten);
        }
        if let Some(stored) = w.model.state.blobs.get(&blob.hash) {
            // a copy that no longer reads is stored again
            if self.pieces().and_then(|p| read_stored(&p, stored)).is_ok() {
                w.fresh.insert(blob.hash);
                return Ok(blob);
            }
        } else {
            let held = w.model.attachment_bytes();
            if held.saturating_add(len) > total.get() {
                return refused(Refused::AttachmentsFull { bytes: len, held, max: total.get() });
            }
        }
        w.model.check_blob(&blob).map_err(StoreError::Project)?;
        self.store_blob(&mux, &mut w, blob, bytes)?;
        w.fresh.insert(blob.hash);
        Ok(blob)
    }

    /// The attachments `call` or its undo names that only a project beneath this one holds, with their bytes: that
    /// project doesn't know this one needs them, and lets them go at a compact of its own. One that no longer reads is
    /// left out, so a lost picture stops no edit.
    ///
    /// Refused with nothing written, but for this open's first entry, where they go above the limit of all together or
    /// `call` itself is refused. The limit of one is not asked: the project beneath holds them already.
    pub(super) fn attachments_to_copy(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        actor: Actor,
        call: &CallOwned,
    ) -> Result<Vec<(BlobRef, Vec<u8>)>, StoreError> {
        let Some(beneath) = self.resolver.as_deref().filter(|_| !self.drops_attachments()) else {
            return Ok(Vec::new());
        };
        let max = self.options.attachments.total.get();
        let mut held = w.model.attachment_bytes();
        let mut copies = Vec::new();
        for blob in w.model.unheld_blobs(call) {
            let Some(bytes) = beneath.attachment(&blob) else { continue };
            if held.saturating_add(blob.len) > max {
                return Err(StoreError::Refused(Refused::AttachmentsFull { bytes: blob.len, held, max }));
            }
            held = held.saturating_add(blob.len);
            copies.push((blob, bytes));
        }
        if !copies.is_empty() {
            self.check_room()?;
            if w.unwritten {
                return Err(StoreError::Refused(Refused::EntryUnwritten));
            }
            if !w.opened {
                self.write_opened(mux, w)?;
            }
            // asked of a copy of the model: a refused call stores no bytes
            let mut asked = w.model.clone();
            let wall = self.options.wall_now();
            asked.apply(wall, actor, call).map_err(StoreError::Project)?;
            for (blob, _) in &copies {
                let put = CallOwned::PutBlob(StoredBlob { blob: *blob, value: 0, parts: 0 });
                asked.apply(wall, self.options.actor, &put).map_err(StoreError::Project)?;
            }
        }
        Ok(copies)
    }

    /// Write `call` with the attachments copied for it: their bytes first, synced, then their entries and its own.
    ///
    /// Their entries go before the call's, but after it where it puts an item under an id of its own entry, which must
    /// keep its number. A crash between the two then leaves the item as one of a project beneath has it: its bytes
    /// are read from there, and copied by the next call that changes it.
    pub(super) fn call_with_copies(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        (actor, call): (Actor, super::Keeping),
        copies: &[(BlobRef, Vec<u8>)],
    ) -> Result<EntryRef, StoreError> {
        let mut stored = Vec::with_capacity(copies.len());
        for (blob, bytes) in copies {
            stored.push(CallOwned::PutBlob(self.store_value(mux, w, *blob, bytes)?));
        }
        let at = w.model.next_ref(EntryTrack::Project);
        let (before, after) = if ids_of_entry(&call.call, at) {
            (Vec::new(), stored)
        } else {
            (stored, Vec::new())
        };
        for put in before {
            self.call_unchecked(mux, w, self.options.actor, put)?;
        }
        let made = self.call_unchecked(mux, w, actor, call)?;
        for put in after {
            self.call_unchecked(mux, w, self.options.actor, put)?;
        }
        mux.sync().map_err(StoreError::Mux)?;
        Ok(made)
    }

    /// Write `bytes`, which are `blob`, as the next value of the attachments track, synced, then the entry that says
    /// so, synced.
    fn store_blob(&self, mux: &TapeMux<RunTapes>, w: &mut Written, blob: BlobRef, bytes: &[u8]) -> Result<(), StoreError> {
        let put = self.store_value(mux, w, blob, bytes)?;
        self.call_unchecked(mux, w, self.options.actor, CallOwned::PutBlob(put))?;
        mux.sync().map_err(StoreError::Mux)
    }

    /// Write `bytes`, which are `blob`, as the next value of the attachments track, synced: where they lie, for the
    /// entry that says so.
    fn store_value(&self, mux: &TapeMux<RunTapes>, w: &mut Written, blob: BlobRef, bytes: &[u8]) -> Result<StoredBlob, StoreError> {
        let tracks = self.tracks.ok_or(StoreError::Refused(Refused::ReadOnly))?;
        self.state_wire(mux, w, WIRE_OF_OWNED_CLOCKS)?;
        let track = mux.define_track(attachments_track(tracks.clock)).map_err(StoreError::Mux)?;
        let mut values = mux.bytes(track, BytesOptions::default()).map_err(StoreError::Mux)?;
        let id = values.begin(self.options.wall_now().0).map_err(StoreError::Mux)?;
        values.write(bytes).map_err(StoreError::Mux)?;
        let seal = values.finish().map_err(StoreError::Mux)?;
        drop(values);
        mux.sync().map_err(StoreError::Mux)?;
        assert_eq!(
            (seal.id, seal.len, ContentHash(seal.hash)),
            (id, blob.len, blob.hash),
            "the value holds the bytes hashed"
        );
        Ok(StoredBlob { blob, value: id.0.get(), parts: seal.parts })
    }

    /// Whether a memory bound would drop attachments with the project's oldest pieces: not once it lies on disk.
    fn drops_attachments(&self) -> bool {
        let dropping = self.memory_bound().is_some_and(|b| b.when_full == WhenFull::DropOldest);
        dropping && self.ring().is_none_or(|r| r.tapes.file().is_none())
    }

    /// State `wire` or a newer one on the project track, before the first thing an older reader would lose bytes by: such
    /// a reader refuses the file from then on.
    pub(super) fn state_wire(&self, mux: &TapeMux<RunTapes>, w: &mut Written, wire: WireVersion) -> Result<(), StoreError> {
        if w.wire >= wire {
            return Ok(());
        }
        let tracks = self.tracks.ok_or(StoreError::Refused(Refused::ReadOnly))?;
        let project = mux.define_track(project_track(tracks.clock, wire)).map_err(StoreError::Mux)?;
        assert_eq!(project, tracks.project, "a track defined again keeps its number");
        mux.put_definitions(&[project]).map_err(StoreError::Mux)?;
        w.wire = wire;
        Ok(())
    }

    /// The bytes of `blob`; None when this project doesn't hold them.
    pub(crate) fn attachment(&self, blob: &BlobRef) -> Result<Option<Vec<u8>>, StoreError> {
        let place = || self.with_model(|m| m.state.blobs.get(&blob.hash).filter(|s| s.blob == *blob).copied());
        // held while reading: a compact waits, and a file it replaced is not read
        let _writer = self.mux.reading("no panic holds the project's writer");
        let mut stored = place();
        while let Some(s) = stored {
            match self.pieces().and_then(|p| read_stored(&p, &s)) {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(e) => {
                    // a trim stored it again before it removed the pieces it lay in
                    stored = place();
                    if stored == Some(s) {
                        return Err(e);
                    }
                }
            }
        }
        Ok(None)
    }

    /// The project's pieces as they are now.
    fn pieces(&self) -> Result<ProjectPieces, StoreError> {
        match &self.home {
            Home::File(path) => entry_pieces(path),
            Home::Pieces(folder) => entry_pieces(folder.dir()),
            Home::Memory { ring, .. } => {
                let tapes = ring.held("no panic holds the memory project's pieces").tapes.clone();
                super::bytes::entry_chain(&tapes).map(ProjectPieces::Memory)
            }
        }
    }

    /// The attachments the project holds that nothing needs: no item names them, no entry an undo can reach brings one
    /// back that does, and they were not put in this open for an item still to come.
    pub(super) fn attachments_unneeded(&self) -> Vec<BlobRef> {
        unneeded(&self.lock())
    }

    /// Before the pieces before `seq` of the project's folder are removed: the attachments with a part in them stored
    /// again, those nothing needs dropped by an entry. Durable when it returns. Refused when a needed one doesn't read.
    pub(super) fn attachments_before_trim(&self, mux: &TapeMux<RunTapes>, folder: &FolderPieces, seq: u64) -> Result<(), StoreError> {
        mux.flush().map_err(StoreError::Mux)?;
        let mut w = self.lock();
        if w.model.state.blobs.is_empty() {
            return Ok(());
        }
        // asked under the lock the drop is written under: a call between the two could name one of them again
        let unneeded: BTreeSet<ContentHash> = unneeded(&w).iter().map(|b| b.hash).collect();
        let kept = FolderChain::within(folder.dir().to_path_buf(), default_open_files(), None, seq..=u64::MAX)?;
        let kept = items_in(&ProjectPieces::Folder(kept))?;
        let leaves = |s: &&StoredBlob| !s.items().all(|n| kept.contains(&n));
        let leaving: Vec<StoredBlob> = w.model.state.blobs.values().filter(leaves).copied().collect();
        let (gone, moved): (Vec<_>, Vec<_>) = leaving.into_iter().partition(|s| unneeded.contains(&s.blob.hash));
        if !moved.is_empty() {
            let pieces = self.pieces()?;
            for stored in moved {
                let bytes = read_stored(&pieces, &stored)?;
                self.store_blob(mux, &mut w, stored.blob, &bytes)?;
            }
        }
        if !gone.is_empty() {
            let hashes = gone.iter().map(|s| s.blob.hash).collect();
            self.call_unchecked(mux, &mut w, self.options.actor, CallOwned::DropBlobs(DropBlobsOwned { hashes }))?;
        }
        mux.sync().map_err(StoreError::Mux)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProjectFile, ProjectOptions};

    /// An entry that names another value's place: the value reads whole, and is refused for its hash or its length.
    #[test]
    fn a_value_of_other_bytes_than_its_entry_states_is_refused() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
        let inner = project.inner();
        let (a, b) = (inner.put_attachment(b"one").expect("put"), inner.put_attachment(b"two").expect("put"));
        let place = |blob: BlobRef| inner.with_model(|m| m.state.blobs.get(&blob.hash).copied().expect("held"));
        let pieces = inner.pieces().expect("the pieces");
        assert_eq!(read_stored(&pieces, &place(a)).expect("reads"), b"one");
        let swapped = StoredBlob { blob: b, ..place(a) };
        let long = StoredBlob { blob: BlobRef { len: 2, ..a }, ..place(a) };
        let short = StoredBlob { blob: BlobRef { len: u64::MAX, ..a }, ..place(a) };
        for wrong in [swapped, long, short] {
            let e = read_stored(&pieces, &wrong).expect_err("refused").to_string();
            assert!(e.contains("not the bytes it was put as"), "{wrong:?}: {e}");
        }
    }
}
