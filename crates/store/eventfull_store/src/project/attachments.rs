//! The bytes of a project's attachments in its pieces: put, read back, let go ([crate::attachments]).
//!
//! Each is a value of one of the project's attachments tracks ([ATTACHMENTS_TRACK], bytes tracks of the project's own),
//! synced before the [PutBlob](eventfull_core::Call::PutBlob) entry that says where it lies. A crash between the two
//! leaves parts no entry names: never read, and left out by the next compact that writes. A track takes one value at a
//! time, so there are [BLOB_LANES_MAX] of them, its lanes: a value goes to the first that no other is being written to.
//! The last is the project's own, so that puts under way never stop an edit that copies an attachment, nor a trim.
//! A lane is defined by its first put, and the project track then states a newer wire version, so a file that never held
//! an attachment stays as an older build wrote it.
//!
//! A value is written in turns of [BLOB_TURN_BYTES], each placed before the next is sent, and read a part at a time
//! ([super::blob_parts]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{
    Actor, BLOB_LANES_MAX, BlobRef, CallOwned, ContentHash, DropBlobsOwned, EntryRef, EntryTrack, ItemEditOwned, StoredBlob,
    WIRE_OF_OWNED_CLOCKS, WireVersion,
};
use shrink_wrap::prelude::*;
use ww_tape::bytes_track::{BytesError, BytesOptions, ValueId};
use ww_tape::{
    BlockKind, ClockNum, Dimension, ItemNum, Items, TapeReader, TrackDefOwned, TrackId, TrackKind, TrackNum, TrackRepeat, TrackSpec,
};
use ww_tape_mux::{BytesHandle, CallError, MuxError, TapeMux};

use super::blob_parts::{BLOB_PART_BYTES, BLOB_TURN_BYTES, BlobReader, ValueReader};
use super::{Home, ProjectInner, WhenFull, Written, pieces_through, project_track};
use crate::attachments::AttachmentLimits;
use crate::describe::store_key;
use crate::error::{Refused, StoreError};
use crate::hidden::Hidden;
use crate::live::FolderPieces;
use crate::marks::Marks;
use crate::read::read_err;
use crate::sink::{RunTapes, SinkError};
use crate::sources::{FolderChain, PieceSources, ProjectPieces};
use crate::sync::Mutex;

/// Name of the project's attachments tracks.
pub const ATTACHMENTS_TRACK: &str = "attachments";

/// Name of the dimension that tells the lanes above 0 apart, its value the lane's number. Lane 0 has none: it is the one
/// track of the builds before lanes.
const LANE_DIMENSION: &str = "lane";

/// Puts of a host that go on at a time: a lane each, all but the project's own.
pub(crate) const BLOB_PUTS_MAX: u16 = BLOB_LANES_MAX - 1;

/// Part numbers the longest value takes, its seal included: what a lane has left when one begins.
const BLOB_PARTS_MAX: u64 = u64::MAX / BLOB_PART_BYTES.get() as u64 + 2;

/// Parts that lost bytes of a file may have held, at most: each took more than one byte, and no file is 2^48 bytes long.
const PARTS_LOST_MAX: u64 = 1 << 48;

/// The dimensions of lane `lane`, whose number in decimal is `number`.
fn lane_dimensions(lane: u16, number: &str) -> Vec<Dimension<'_>> {
    let named = (lane > 0).then_some(Dimension { name: LANE_DIMENSION, value: number });
    named.into_iter().collect()
}

/// An attachments track of a project file with `dimensions`, on the entry clock `clock`.
fn attachments_track<'d>(clock: ClockNum, dimensions: &'d [Dimension<'d>]) -> TrackSpec<'d> {
    TrackSpec {
        key: store_key(ATTACHMENTS_TRACK),
        clock,
        dimensions: RefVec::Slice { slice: dimensions },
        items: Items::RawBytes,
        label: ATTACHMENTS_TRACK,
        repeat: TrackRepeat::Stream,
        kind: TrackKind::Bytes,
        relations: RefVec::Slice { slice: &[] },
        owner: [0; 32],
        defined_twice: false,
    }
}

/// The identity of the attachments track of lane `lane`, as its values are read by it.
fn lane_track(lane: u16) -> TrackId {
    ww_tape::track_id(store_key(ATTACHMENTS_TRACK), lane_dimensions(lane, &lane.to_string()))
}

/// The track whose items [StoredBlob::items] are the parts of `stored`: that of its lane. A lane no project has names a
/// track none holds.
pub fn blob_track(stored: &StoredBlob) -> TrackId {
    lane_track(stored.lane)
}

/// The handle that writes the values of lane `lane`, whose track is defined on the entry clock `clock`.
fn lane_values(mux: &TapeMux<RunTapes>, clock: ClockNum, lane: u16) -> Result<BytesHandle<RunTapes>, MuxError<SinkError>> {
    let options = BytesOptions {
        part_len: BLOB_PART_BYTES.get() as usize,
        ..BytesOptions::default()
    };
    let number = lane.to_string();
    let dimensions = lane_dimensions(lane, &number);
    let track = mux.define_track(attachments_track(clock, &dimensions))?;
    project_values(mux, track, options)
}

/// The handle that writes the values of `track`, one of the project's own bytes tracks. Where bytes lost in the file may have held
/// parts of it, the next part's number passes over as many as they could hold ([PARTS_LOST_MAX]): nothing says how many there
/// were, and an entry may name any of them.
pub(crate) fn project_values(
    mux: &TapeMux<RunTapes>,
    track: TrackNum,
    options: BytesOptions,
) -> Result<BytesHandle<RunTapes>, MuxError<SinkError>> {
    let values = mux.bytes(track, options)?;
    if mux.next_item_proven(track)? {
        return Ok(values);
    }
    let next = ItemNum::new(values.next_part().get().saturating_add(PARTS_LOST_MAX));
    // a handle has its numbers from its start on
    drop(values);
    mux.accept_next_item(track, next)?;
    mux.bytes(track, options)
}

/// Whether `t` defines one of the project's attachments tracks.
pub(super) fn is_attachments(t: &TrackDefOwned) -> bool {
    t.key == store_key(ATTACHMENTS_TRACK) && t.owner == [0; 32]
}

/// The parts of blobs in a project's pieces, by lane and number: the bytes the block of each takes.
#[derive(Debug)]
pub(crate) struct Parts {
    at: BTreeMap<(u16, u64), u64>,
    /// The track of each lane
    lanes: Vec<(u16, TrackId)>,
}

impl Default for Parts {
    fn default() -> Self {
        let lanes = (0..BLOB_LANES_MAX).map(|lane| (lane, lane_track(lane))).collect();
        Self { at: BTreeMap::new(), lanes }
    }
}

impl Parts {
    /// The tracks that hold parts.
    pub(crate) fn tracks(&self) -> BTreeSet<TrackId> {
        self.lanes.iter().map(|(_, track)| *track).collect()
    }

    /// Note the chunk of track `track` that starts at `item` and whose block takes `bytes`, if it is a part.
    pub(crate) fn add(&mut self, track: TrackId, item: u64, bytes: u64) {
        if let Some((lane, _)) = self.lanes.iter().find(|(_, of)| *of == track) {
            self.at.insert((*lane, item), bytes);
        }
    }

    /// Those in the pieces `project`, from their indexes: nothing of the data is read.
    pub(crate) fn of(project: &ProjectPieces) -> Result<Self, StoreError> {
        let mut parts = Self::default();
        for i in project.first()..project.count() {
            let piece = project.open(i)?;
            let reader = TapeReader::open(&*piece).map_err(read_err)?;
            for p in 0..reader.pieces().len() {
                for (lane, track) in &parts.lanes {
                    let entries = reader.track_entries(p, *track).map_err(read_err)?;
                    let of_lane = entries.iter().filter(|e| e.kind == BlockKind::Events);
                    parts.at.extend(of_lane.map(|e| ((*lane, e.first_item.get()), u64::from(e.len))));
                }
            }
        }
        Ok(parts)
    }

    fn holds(&self, lane: u16, item: u64) -> bool {
        self.at.contains_key(&(lane, item))
    }

    /// Whether every part of `stored` is there. Ends at the first that is not, whatever number of parts it states.
    fn hold_whole(&self, stored: &StoredBlob) -> bool {
        stored.items().all(|item| self.holds(stored.lane, item))
    }

    /// The bytes of the parts that none of `named` is made of: of puts a crash or a cancel ended, of bytes put again, and
    /// of a put still under way.
    pub(crate) fn unnamed_bytes<'s>(&self, named: impl IntoIterator<Item = &'s StoredBlob>) -> u64 {
        let named = NamedParts::of(named);
        let tracks: BTreeMap<u16, u64> = self.lanes.iter().map(|(lane, track)| (*lane, track.get())).collect();
        let is_named = |(lane, item): (u16, u64)| tracks.get(&lane).is_some_and(|track| named.holds(*track, item));
        self.at
            .iter()
            .filter(|(at, _)| !is_named(**at))
            .fold(0, |sum, (_, bytes)| sum.saturating_add(*bytes))
    }
}

/// The item numbers of the parts that entries name, by track. Entries of a file made by anyone may name one part more
/// than once, so stretches that overlap or touch are one: no entry takes away what another names.
#[derive(Debug, Default)]
pub(super) struct NamedParts {
    /// By track and first part, one past the last
    ends: BTreeMap<(u64, u64), u64>,
}

impl NamedParts {
    /// Those of the values `named`.
    pub(super) fn of<'s>(named: impl IntoIterator<Item = &'s StoredBlob>) -> Self {
        let mut stated: BTreeMap<(u64, u64), u64> = BTreeMap::new();
        for stored in named {
            let items = stored.items();
            let end = stated.entry((blob_track(stored).get(), items.start)).or_insert(items.end);
            *end = items.end.max(*end);
        }
        let mut ends = BTreeMap::new();
        let mut last: Option<((u64, u64), u64)> = None;
        for ((track, first), end) in stated {
            match &mut last {
                Some(((of, _), to)) if *of == track && first <= *to => *to = end.max(*to),
                _ => ends.extend(last.replace(((track, first), end))),
            }
        }
        ends.extend(last);
        Self { ends }
    }

    /// Whether item `item` of track `track` is a part of one of them.
    pub(super) fn holds(&self, track: u64, item: u64) -> bool {
        let before = self.ends.range(..=(track, item)).next_back();
        before.is_some_and(|((of, _), end)| *of == track && item < *end)
    }
}

/// The puts in parts under way. Each has a number of its own: a compact gives the part numbers of a put it let go of to
/// the next one, while the first still waits to be ended.
#[derive(Debug)]
pub(super) struct OpenPuts(Mutex<UnderWay>);

#[derive(Debug, Default)]
struct UnderWay {
    /// The number of the next put
    next: u64,
    puts: BTreeMap<u64, PutAt>,
}

/// Where a put under way began.
#[derive(Debug)]
struct PutAt {
    lane: u16,
    first: u64,
    /// A trim removed that part since
    trimmed: bool,
}

impl OpenPuts {
    /// Those of a project with `marks`: none yet.
    pub(super) fn new(marks: Marks) -> Self {
        Self(Mutex::new(marks.lock("project.puts"), UnderWay::default()))
    }

    fn held(&self) -> std::sync::MutexGuard<'_, UnderWay> {
        self.0.held("no panic holds the puts under way")
    }

    /// Note a put whose first part is `first` of lane `lane`; its number.
    fn begin(&self, lane: u16, first: u64) -> u64 {
        let mut held = self.held();
        let put = held.next;
        held.next += 1;
        held.puts.insert(put, PutAt { lane, first, trimmed: false });
        put
    }

    fn end(&self, put: u64) {
        self.held().puts.remove(&put);
    }

    fn is_trimmed(&self, put: u64) -> bool {
        self.held().puts.get(&put).is_none_or(|p| p.trimmed)
    }

    fn is_empty(&self) -> bool {
        self.held().puts.is_empty()
    }

    /// The parts `leaving` are about to be removed.
    fn trim(&self, leaving: &Parts) {
        for put in self.held().puts.values_mut() {
            put.trimmed |= leaving.holds(put.lane, put.first);
        }
    }
}

/// A value being written on a lane, which no other value goes to until this is dropped.
struct OpenValue {
    values: BytesHandle<RunTapes>,
    id: ValueId,
    lane: u16,
    /// Bytes sent since the writing thread last said that all are placed
    sent: u64,
}

impl OpenValue {
    /// Add `bytes`, [BLOB_TURN_BYTES] at a time, each turn placed before the next. A failure gives the value up: every
    /// call after it fails.
    fn write(&mut self, project: &ProjectInner, bytes: &[u8]) -> Result<(), StoreError> {
        let turn = BLOB_TURN_BYTES.get() as usize;
        let written = bytes.chunks(turn).try_for_each(|turn| self.write_turn(project, turn));
        if written.is_err() {
            self.values.abandon();
        }
        written
    }

    fn write_turn(&mut self, project: &ProjectInner, bytes: &[u8]) -> Result<(), StoreError> {
        project.check_room()?;
        self.values.write(bytes).map_err(StoreError::Mux)?;
        self.sent = self.sent.saturating_add(bytes.len() as u64);
        if self.sent >= u64::from(BLOB_TURN_BYTES.get()) {
            self.values.flush().map_err(StoreError::Mux)?;
            self.sent = 0;
            project.trim_memory()?;
        }
        Ok(())
    }

    /// End the value: what it holds and where it lies. Its parts are durable after the writer's next sync.
    fn seal(&mut self) -> Result<StoredBlob, StoreError> {
        let seal = self.values.finish().map_err(StoreError::Mux)?;
        assert_eq!(seal.id, self.id, "a handle seals the value it began");
        Ok(StoredBlob {
            blob: BlobRef { hash: ContentHash(seal.hash), len: seal.len },
            value: seal.id.0.get(),
            parts: seal.parts,
            lane: self.lane,
        })
    }
}

/// Bytes being put in parts ([crate::BlobWriter]). Dropped, its parts stay in the file and nothing names them.
pub(super) struct BlobPut {
    project: Hidden<Arc<ProjectInner>>,
    value: OpenValue,
    /// Its number among those under way
    number: u64,
}

impl Drop for BlobPut {
    fn drop(&mut self) {
        self.project.puts.end(self.number);
    }
}

impl BlobPut {
    /// Add `bytes`; a failure gives the put up.
    pub(super) fn write(&mut self, bytes: &[u8]) -> Result<(), StoreError> {
        self.value.write(&self.project, bytes).map_err(|e| self.project.let_go(e))
    }

    /// Seal the value, make it durable, then name it by an entry, durable too; or name nothing where the project holds the
    /// same bytes and they still read.
    pub(super) fn finish(mut self) -> Result<BlobRef, StoreError> {
        let project = Arc::clone(&self.project);
        let stored = self.value.seal().map_err(|e| project.let_go(e))?;
        let blob = stored.blob;
        let mut lost = None;
        loop {
            if project.keep_stored(&blob, &mut lost)? {
                return Ok(blob);
            }
            let mux = project.mux()?;
            // a compact before this closed the writer the parts went to, and its copy left them out; with `mux` held none
            // comes now
            self.value.values.sync().map_err(|e| match e {
                MuxError::Closed => StoreError::Refused(Refused::BlobLetGo),
                e => StoreError::Mux(e),
            })?;
            let mut w = project.lock();
            if w.model.state.blobs.get(&blob.hash) != lost.as_ref() {
                // another put stored the same bytes meanwhile
                continue;
            }
            project.fits(&w, &blob, lost.is_some())?;
            // asked under the lock a trim names what it moves under: one after this finds the entry
            if project.puts.is_trimmed(self.number) {
                return Err(StoreError::Refused(Refused::BlobLetGo));
            }
            project.call_unchecked(&mux, &mut w, project.options.actor, CallOwned::PutBlob(stored))?;
            mux.sync().map_err(StoreError::Mux)?;
            w.fresh.insert(blob.hash);
            return Ok(blob);
        }
    }
}

/// Whether `call`, made as the entry at `at`, puts an item under an id that entry gives.
fn ids_of_entry(call: &CallOwned, at: EntryRef) -> bool {
    let own = |(k, e): (usize, &ItemEditOwned)| matches!(e, ItemEditOwned::Put(i) if at.item_id(k) == Some(i.id));
    call.item_edits().iter().enumerate().any(own)
}

/// The attachments `w` holds that nothing needs: see [ProjectInner::attachments_unneeded].
fn unneeded(w: &Written) -> Vec<BlobRef> {
    let needed = w.model.needed_blobs();
    let blobs = w.model.state.blobs.values().map(|s| s.blob);
    blobs.filter(|b| !needed.contains(&b.hash) && !w.fresh.contains(&b.hash)).collect()
}

impl ProjectInner {
    /// Refused when `bytes` bytes, put so far, are more than one attachment or all may take, or when the project takes
    /// none.
    pub(super) fn takes_blob(&self, bytes: u64) -> Result<(), StoreError> {
        let AttachmentLimits { each, total } = self.options.attachments;
        if bytes > each.get() {
            return Err(StoreError::Refused(Refused::AttachmentAboveMax { bytes, max: each.get() }));
        }
        if bytes > total.get() {
            let held = self.with_model(eventfull_core::ProjectModel::attachment_bytes);
            return Err(StoreError::Refused(Refused::AttachmentsFull { bytes, held, max: total.get() }));
        }
        if self.tracks.is_none() {
            return Err(StoreError::Refused(Refused::ReadOnly));
        }
        if self.drops_oldest() {
            let what = "an attachment in a project that drops its oldest";
            return Err(StoreError::Refused(Refused::InMemory { what }));
        }
        self.check_room()
    }

    /// Refused when the project `w` can't take an entry that says it stores `blob`; `again` when it says so already.
    fn fits(&self, w: &Written, blob: &BlobRef, again: bool) -> Result<(), StoreError> {
        if w.unwritten {
            return Err(StoreError::Refused(Refused::EntryUnwritten));
        }
        let (held, max) = (w.model.attachment_bytes(), self.options.attachments.total.get());
        if !again && held.saturating_add(blob.len) > max {
            return Err(StoreError::Refused(Refused::AttachmentsFull { bytes: blob.len, held, max }));
        }
        w.model.check_blob(blob).map_err(StoreError::Project)
    }

    /// `e`, or that a compact let go of the parts of a put: it closed the writer they were sent to and gave the project
    /// another. Asks for the project's writer, so the caller holds none.
    fn let_go(&self, e: StoreError) -> StoreError {
        if matches!(e, StoreError::Mux(MuxError::Closed)) && self.mux().is_ok() {
            return StoreError::Refused(Refused::BlobLetGo);
        }
        e
    }

    /// Begin a put in parts on a lane of the host's no other value is being written to ([Refused::BlobLanesHeld] when there
    /// is none).
    pub(super) fn begin_blob(self: &Arc<Self>) -> Result<BlobPut, StoreError> {
        let mux = self.mux()?;
        let mut w = self.lock();
        if w.unwritten {
            return Err(StoreError::Refused(Refused::EntryUnwritten));
        }
        let value = self.open_value(&mux, &mut w, BLOB_PUTS_MAX)?;
        // noted under the lock: a trim from here on sees it
        let number = self.puts.begin(value.lane, value.id.0.get());
        Ok(BlobPut { project: Arc::clone(self).into(), value, number })
    }

    /// Store `bytes` as an attachment, once: see [Store::put_attachment](crate::Store::put_attachment).
    pub(crate) fn put_attachment(self: &Arc<Self>, bytes: &[u8]) -> Result<BlobRef, StoreError> {
        let blob = BlobRef {
            hash: ContentHash(*blake3::hash(bytes).as_bytes()),
            len: bytes.len() as u64,
        };
        // a reader and a closed project say so before anything else
        drop(self.mux()?);
        self.takes_blob(blob.len)?;
        let mut lost = None;
        if self.keep_stored(&blob, &mut lost)? {
            return Ok(blob);
        }
        // asked again once the bytes lie in the file: a refusal known now writes nothing
        self.fits(&self.lock(), &blob, lost.is_some())?;
        let mut put = self.begin_blob()?;
        put.write(bytes)?;
        let stored = put.finish()?;
        assert_eq!(stored, blob, "the value holds the bytes hashed");
        Ok(stored)
    }

    /// Whether the project holds `blob` and it still reads: then it stays in this open until something names it. `lost`
    /// is the copy found not to read, which is not read again.
    ///
    /// The bytes are read without a lock held.
    fn keep_stored(&self, blob: &BlobRef, lost: &mut Option<StoredBlob>) -> Result<bool, StoreError> {
        loop {
            let Some(stored) = self.with_model(|m| m.state.blobs.get(&blob.hash).copied()) else {
                // a copy that was lost is no longer named either
                *lost = None;
                return Ok(false);
            };
            if Some(stored) == *lost {
                return Ok(false);
            }
            let reads = stored.blob == *blob && self.pieces().and_then(|p| ValueReader::new(p, stored).read_all(|_| {})).is_ok();
            let mut w = self.lock();
            if w.unwritten {
                return Err(StoreError::Refused(Refused::EntryUnwritten));
            }
            if w.model.state.blobs.get(&blob.hash) != Some(&stored) {
                // a trim moved it, or a compact let it go
                continue;
            }
            if reads {
                w.fresh.insert(blob.hash);
                return Ok(true);
            }
            *lost = Some(stored);
        }
    }

    /// The attachments `call` or its undo names that only a project beneath this one holds, stored here for the entries
    /// that say so: that project doesn't know this one needs them, and lets them go at a compact of its own. One that no
    /// longer reads is left out, so a lost picture stops no edit.
    ///
    /// Refused with nothing written, but for this open's first entry, where they go above the limit of all together or
    /// `call` itself is refused. The limit of one is not asked: the project beneath holds them already.
    pub(super) fn attachments_to_copy(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        actor: Actor,
        call: &CallOwned,
    ) -> Result<Vec<StoredBlob>, StoreError> {
        let Some(beneath) = self.resolver.as_deref().filter(|_| !self.drops_oldest()) else {
            return Ok(Vec::new());
        };
        let max = self.options.attachments.total.get();
        let mut held = w.model.attachment_bytes();
        let mut needed = Vec::new();
        for blob in w.model.unheld_blobs(call) {
            if beneath.blob_reader(&blob).is_none() {
                continue;
            }
            if held.saturating_add(blob.len) > max {
                return Err(StoreError::Refused(Refused::AttachmentsFull { bytes: blob.len, held, max }));
            }
            held = held.saturating_add(blob.len);
            needed.push(blob);
        }
        if needed.is_empty() {
            return Ok(Vec::new());
        }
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
        for blob in &needed {
            let put = CallOwned::PutBlob(StoredBlob { blob: *blob, value: 0, parts: 0, lane: 0 });
            asked.apply(wall, self.options.actor, &put).map_err(StoreError::Project)?;
        }
        let mut copies = Vec::with_capacity(needed.len());
        for blob in needed {
            let Some(mut from) = beneath.blob_reader(&blob) else { continue };
            // one found damaged on the way leaves parts nothing names
            copies.extend(self.store_from(mux, w, &mut from)?.ok());
        }
        mux.sync().map_err(StoreError::Mux)?;
        Ok(copies)
    }

    /// Write `call` with the entries of the attachments copied for it, whose bytes are synced already.
    ///
    /// Their entries go before the call's, but after it where it puts an item under an id of its own entry, which must
    /// keep its number. A crash between the two then leaves the item as one of a project beneath has it: its bytes
    /// are read from there, and copied by the next call that changes it.
    pub(super) fn call_with_copies(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        (actor, call): (Actor, super::Keeping),
        copies: &[StoredBlob],
    ) -> Result<EntryRef, StoreError> {
        let stored: Vec<_> = copies.iter().copied().map(CallOwned::PutBlob).collect();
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

    /// Write what `from` reads as a value of a lane, for the entry that names it once the value is synced. The inner error
    /// is `from`'s: its bytes don't read, and the parts written are given up.
    fn store_from(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        from: &mut BlobReader,
    ) -> Result<Result<StoredBlob, StoreError>, StoreError> {
        // called with the project's writer locked, so one lane is enough
        let mut value = self.open_value(mux, w, BLOB_LANES_MAX)?;
        loop {
            match from.next_part() {
                Ok(Some(part)) => value.write(self, part)?,
                Ok(None) => return value.seal().map(Ok),
                Err(e) => return Ok(Err(e)),
            }
        }
    }

    /// Begin a value on the first of the lanes below `lanes` that takes one, its track defined and the wire version stated
    /// that knows it. A lane whose part numbers a file has used up, or whose track it defines as something else, is passed
    /// over. [Refused::BlobLanesHeld] when others write to those left.
    fn open_value(&self, mux: &TapeMux<RunTapes>, w: &mut Written, lanes: u16) -> Result<OpenValue, StoreError> {
        let tracks = self.tracks.ok_or(StoreError::Refused(Refused::ReadOnly))?;
        self.state_wire(mux, w, WIRE_OF_OWNED_CLOCKS)?;
        let (mut held, mut unfit) = (false, None);
        for lane in 0..lanes {
            match lane_values(mux, tracks.clock, lane) {
                Ok(mut values) if values.next_part().get() <= u64::MAX - BLOB_PARTS_MAX => {
                    let id = values.begin(self.options.wall_now().0).map_err(StoreError::Mux)?;
                    return Ok(OpenValue { values, id, lane, sent: 0 });
                }
                Ok(_) => unfit = Some(MuxError::Bytes(BytesError::PartsSpent)),
                Err(MuxError::Call(CallError::BytesHeld { .. })) => held = true,
                Err(e @ (MuxError::Describe(_) | MuxError::Bytes(_))) => unfit = Some(e),
                Err(e) => return Err(StoreError::Mux(e)),
            }
        }
        Err(match unfit.filter(|_| !held) {
            Some(e) => StoreError::Mux(e),
            None => StoreError::Refused(Refused::BlobLanesHeld { max: lanes }),
        })
    }

    /// Whether a memory bound would drop attachments with the project's oldest pieces: not once it lies on disk.
    pub(crate) fn drops_oldest(&self) -> bool {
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

    /// Where the bytes of `blob` lie; None when this project doesn't hold them.
    pub(crate) fn stored_blob(&self, blob: &BlobRef) -> Option<StoredBlob> {
        self.with_model(|m| m.state.blobs.get(&blob.hash).filter(|s| s.blob == *blob).copied())
    }

    /// The project's pieces as they are now.
    pub(crate) fn pieces(&self) -> Result<ProjectPieces, StoreError> {
        match &self.home {
            Home::File(path) => pieces_through(path, self.open_files()),
            Home::Pieces(folder) => pieces_through(folder.dir(), self.open_files()),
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

    /// The bytes of parts that no entry names, which a compact that writes frees: none while a put is under way, whose parts
    /// it would let go of too.
    pub(super) fn unnamed_blob_bytes(&self) -> Result<u64, StoreError> {
        let parts = Parts::of(&self.pieces()?)?;
        let w = self.lock();
        let under_way = !self.puts.is_empty();
        Ok(if under_way {
            0
        } else {
            parts.unnamed_bytes(w.model.state.blobs.values())
        })
    }

    /// Before the pieces before `seq` of the project's folder are removed: the attachments with a part in them stored
    /// again, those nothing needs dropped by an entry. Durable when it returns. Refused when a needed one doesn't read.
    /// A put under way whose first part goes with them is refused at its end.
    pub(super) fn attachments_before_trim(&self, mux: &TapeMux<RunTapes>, folder: &FolderPieces, seq: u64) -> Result<(), StoreError> {
        mux.flush().map_err(StoreError::Mux)?;
        let mut w = self.lock();
        let parts_in = |seqs| {
            let chain = FolderChain::within(folder.dir().to_path_buf(), self.open_files(), None, seqs)?;
            Parts::of(&ProjectPieces::Folder(chain))
        };
        if let Some(last) = seq.checked_sub(1).filter(|_| !self.puts.is_empty()) {
            self.puts.trim(&parts_in(0..=last)?);
        }
        if w.model.state.blobs.is_empty() {
            return Ok(());
        }
        // asked under the lock the drop is written under: a call between the two could name one of them again
        let unneeded: BTreeSet<ContentHash> = unneeded(&w).iter().map(|b| b.hash).collect();
        let kept = parts_in(seq..=u64::MAX)?;
        let leaving: Vec<StoredBlob> = w.model.state.blobs.values().filter(|s| !kept.hold_whole(s)).copied().collect();
        let (gone, moved): (Vec<_>, Vec<_>) = leaving.into_iter().partition(|s| unneeded.contains(&s.blob.hash));
        let pieces = self.pieces()?;
        for stored in moved {
            let mut from = BlobReader::new(ValueReader::new(pieces.clone(), stored));
            let again = self.store_from(mux, &mut w, &mut from)??;
            mux.sync().map_err(StoreError::Mux)?;
            self.call_unchecked(mux, &mut w, self.options.actor, CallOwned::PutBlob(again))?;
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
        let read = |stored: StoredBlob| {
            let mut bytes = Vec::new();
            let pieces = inner.pieces().expect("the pieces");
            ValueReader::new(pieces, stored).read_all(|part| bytes.extend_from_slice(part)).map(|()| bytes)
        };
        assert_eq!(read(place(a)).expect("reads"), b"one");
        let swapped = StoredBlob { blob: b, ..place(a) };
        let long = StoredBlob { blob: BlobRef { len: 2, ..a }, ..place(a) };
        let short = StoredBlob { blob: BlobRef { len: u64::MAX, ..a }, ..place(a) };
        for wrong in [swapped, long, short] {
            let e = read(wrong).expect_err("refused").to_string();
            assert!(e.contains("not the bytes it was put as"), "{wrong:?}: {e}");
        }
    }

    /// Entries that state more bytes or parts than there are, or a lane no project has: what is there is given as far as it
    /// checks, then an error, and no memory is taken for what is stated.
    #[test]
    fn a_stated_length_the_bytes_do_not_have_is_refused() {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
        let inner = project.inner();
        let part = BLOB_PART_BYTES.get() as usize;
        let bytes = vec![7; 2 * part];
        let blob = inner.put_attachment(&bytes).expect("put");
        let place = inner.stored_blob(&blob).expect("held");
        let long = StoredBlob { blob: BlobRef { len: u64::MAX, ..blob }, ..place };
        let parts = StoredBlob { parts: u64::MAX, ..long };
        for (wrong, given) in [
            (long, 2),
            (parts, 2),
            (StoredBlob { lane: 1, ..place }, 0),
            (StoredBlob { lane: u16::MAX, ..place }, 0),
        ] {
            let mut reader = BlobReader::new(ValueReader::new(inner.pieces().expect("the pieces"), wrong));
            for _ in 0..given {
                assert_eq!(reader.next_part().expect("whole").map(<[u8]>::len), Some(part), "{wrong:?}");
            }
            // the value's seal, taken for a part where more parts are stated, ends no blob either
            let after = (0..2).map(|_| reader.next_part().map(|p| p.map(<[u8]>::len))).find(Result::is_err);
            assert!(matches!(after, Some(Err(StoreError::Read(_)))), "{wrong:?}: {after:?}");
        }
        assert_eq!(inner.put_attachment(&bytes).expect("reads"), blob);
        assert_eq!(inner.stored_blob(&blob), Some(place), "not stored again");
    }

    fn named(lane: u16, value: u64, parts: u64) -> StoredBlob {
        StoredBlob {
            blob: BlobRef { hash: ContentHash([0; 32]), len: 1 },
            value,
            parts,
            lane,
        }
    }

    #[test]
    fn parts_named_twice_stay_named() {
        let track = |lane| lane_track(lane).get();
        let entries = [
            named(0, 0, 100),
            named(0, 5, 1),
            named(0, 0, 1),
            named(1, 7, 2),
            named(0, 200, 0),
            named(0, u64::MAX, 9),
        ];
        let named = NamedParts::of(&entries);
        for item in [0, 5, 6, 50, 99] {
            assert!(named.holds(track(0), item), "part {item} of the longest");
        }
        for (lane, item) in [(0, 100), (0, 200), (1, 6), (1, 9), (2, 0)] {
            assert!(!named.holds(track(lane), item), "part {item} of lane {lane}");
        }
        assert!(named.holds(track(1), 7) && named.holds(track(1), 8));
    }

    /// Entries of a file made by anyone name parts of another attachment as their own: a compact keeps the parts of both.
    #[test]
    fn a_compact_keeps_the_parts_another_entry_names_too() {
        let root = tempfile::tempdir().expect("scratch");
        let store = crate::Store::open(&root.path().join("p.wwt"), crate::StoreOptions::deterministic()).expect("open");
        let part = BLOB_PART_BYTES.get() as usize;
        let bytes: Vec<u8> = (0..8 * part).map(|i| (i / part) as u8).collect();
        let blob = store.put_attachment(&bytes).expect("put");
        let inner = store.inner.project.inner();
        let place = inner.stored_blob(&blob).expect("held");
        {
            let mux = inner.mux().expect("open");
            let mut w = inner.lock();
            for (n, value) in [(1, place.value), (2, place.value + 3)] {
                let other = BlobRef { hash: ContentHash([n; 32]), len: 1 };
                let call = CallOwned::PutBlob(StoredBlob { blob: other, value, parts: 1, lane: place.lane });
                inner.call_unchecked(&mux, &mut w, inner.options.actor, call).expect("written");
                w.fresh.insert(other.hash);
            }
        }
        // parts nothing names, so the compact writes
        let mut cancelled = inner.begin_blob().expect("begun");
        cancelled.write(&vec![9; 2 * part]).expect("parts");
        drop(cancelled);
        inner.mux().expect("open").flush().expect("placed");
        assert!(inner.unnamed_blob_bytes().expect("counted") >= 2 * part as u64);
        store.compact().expect("compacted");
        assert_eq!(inner.unnamed_blob_bytes().expect("counted"), 0, "it wrote");
        assert!(store.attachment(&blob).expect("whole") == bytes);
    }

    /// A file whose last part on lane 0 has nearly the highest number: a put goes to the next lane.
    #[test]
    fn a_lane_without_part_numbers_left_is_passed_over() {
        let root = tempfile::tempdir().expect("scratch");
        let project = ProjectFile::create(&root.path().join("p.wwt"), ProjectOptions::deterministic()).expect("created");
        let inner = project.inner();
        {
            let mux = inner.mux().expect("open");
            let clock = inner.tracks.expect("written").clock;
            let track = mux.define_track(attachments_track(clock, &[])).expect("defined");
            let defs = mux.definitions().expect("held");
            let next = ww_tape::ItemNum::new(u64::MAX - 5);
            let mut last = ww_tape::bytes_track::BytesWriter::new(&defs, track, next, BytesOptions::default()).expect("a bytes track");
            let chunks = mux.chunks(track).expect("a sender");
            let send = |p: ww_tape::bytes_track::BytesPart<'_>| -> Result<(), MuxError<SinkError>> {
                let columns = p.columns().iter().map(|(spec, bytes)| (*spec, bytes.to_vec())).collect();
                chunks.send(p.head, columns).map(drop)
            };
            last.begin(inner.options.wall_now().0).expect("begun");
            last.write(b"theirs", send).expect("taken");
            last.finish(send).expect("sealed");
            chunks.flush().expect("placed");
        }
        let bytes = vec![5; 2 * BLOB_PART_BYTES.get() as usize];
        let blob = inner.put_attachment(&bytes).expect("on another lane");
        let place = inner.stored_blob(&blob).expect("held");
        assert_eq!(place.lane, 1);
        let mut read = Vec::new();
        let mut value = ValueReader::new(inner.pieces().expect("the pieces"), place);
        value.read_all(|part| read.extend_from_slice(part)).expect("reads");
        assert!(read == bytes);
    }
}
