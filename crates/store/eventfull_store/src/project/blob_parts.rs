//! Bytes put and read in parts (CORE-237): what a path or an item names, without the caller holding them whole.
//!
//! [Store::blob_writer] takes parts of any size and gives the [BlobRef] at the end; dropped before, it stores nothing.
//! [Store::blob_reader] gives the parts back in order, each checked before it is shown. Neither holds more than a few
//! parts, whatever the length.
//!
//! The parts of a put lie in the project's pieces before the entry that names them is written: the hash they are found by
//! is known after the last. A crash or a cancel between leaves parts that no entry names: never listed, never read, and
//! no damage. A put sends at most [BLOB_TURN_BYTES] before it waits for them to be placed, so a track that records
//! meanwhile waits for no more than that.
//!
//! As many puts go on at a time as a project has lanes but one ([BLOB_LANES_MAX](eventfull_core::BLOB_LANES_MAX)), which
//! is the project's own.

use std::collections::VecDeque;
use std::sync::Arc;

use eventfull_core::{BlobRef, ContentHash, HeadRef, StoredBlob};
use exact_units::Bytes;
use ww_tape::bytes_track::{Absence, BytesError, PartAt, PartDamage, PartError, ValueError, ValueId};
use ww_tape::index::IndexEntry;
use ww_tape::payloads::Payloads;
use ww_tape::{BlockKind, ByteSource, ItemNum, TapeReader, TrackId};
use ww_tape_mux::MuxError;

use super::attachments::{BlobPut, blob_track};
use crate::attachments::AttachmentError;
use crate::hidden::Hidden;
use crate::read::read_err;
use crate::sources::{PieceError, PieceSources, ProjectPiece, ProjectPieces};
use crate::store::Inner;
use crate::{Refused, Store, StoreError};

/// Bytes of a part [BlobReader::next_part] gives, the last one aside, and of one stored.
pub const BLOB_PART_BYTES: Bytes<u32> = Bytes::new(1 << 20);

/// Bytes of a put sent to the project's writing thread before the put waits until they are placed.
pub(crate) const BLOB_TURN_BYTES: Bytes<u32> = Bytes::new(4 << 20);

/// Why a value's bytes don't read, as [StoreError::Read] holds it.
pub(crate) type ValueFault = ValueError<PieceError, AttachmentError>;

/// Bytes being put in parts, see [Store::blob_writer]. It outlives the borrow of the store, so parts may come call by call;
/// once the project is closed each fails.
pub struct BlobWriter {
    inner: Hidden<Arc<Inner>>,
    /// The bytes while they are fewer than one part: put whole at the end, so equal ones are not written again
    first: Vec<u8>,
    /// Once there are more
    put: Option<BlobPut>,
    written: u64,
    /// A write failed: a part is missing, so the put never ends
    given_up: bool,
}

/// Whether a put that [BlobWriter::write] refused with `e` goes on without the part.
fn leaves_part_out(e: &StoreError) -> bool {
    matches!(
        e,
        StoreError::Refused(Refused::AttachmentAboveMax { .. } | Refused::AttachmentsFull { .. } | Refused::BlobLanesHeld { .. })
    )
}

/// What each call on a put given up fails with.
fn given_up() -> StoreError {
    StoreError::Mux(MuxError::Bytes(BytesError::NoValue))
}

impl core::fmt::Debug for BlobWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BlobWriter").field("written", &self.written).finish_non_exhaustive()
    }
}

impl BlobWriter {
    /// Add `part` after those written. Refused above the project's limits ([Refused::AttachmentAboveMax],
    /// [Refused::AttachmentsFull] once they alone are above the limit of all together), with `part` left out; when every
    /// lane is taken by another put ([Refused::BlobLanesHeld]), with `part` left out too.
    ///
    /// Any other error gives the put up: nothing of it is stored, and each call after it fails.
    pub fn write(&mut self, part: &[u8]) -> Result<(), StoreError> {
        if self.given_up {
            return Err(given_up());
        }
        let taken = self.take(part);
        if taken.as_ref().is_err_and(|e| !leaves_part_out(e)) {
            self.given_up = true;
            // its lane goes to the next put
            (self.first, self.put) = (Vec::new(), None);
        }
        taken
    }

    fn take(&mut self, part: &[u8]) -> Result<(), StoreError> {
        let project = self.inner.project.inner();
        let bytes = self.written.saturating_add(part.len() as u64);
        project.takes_blob(bytes)?;
        let first_max = BLOB_PART_BYTES.get() as usize;
        if self.put.is_none() && self.first.len().saturating_add(part.len()) <= first_max {
            self.first.extend_from_slice(part);
            self.written = bytes;
            return Ok(());
        }
        let put = match &mut self.put {
            Some(put) => put,
            none => {
                let put = none.insert(project.begin_blob()?);
                put.write(&std::mem::take(&mut self.first))?;
                put
            }
        };
        put.write(part)?;
        self.written = bytes;
        Ok(())
    }

    /// Bytes written so far.
    pub fn written(&self) -> Bytes<u64> {
        Bytes::new(self.written)
    }

    /// Store the bytes, durable when it returns, as [Store::put_attachment] does: once, whatever names them. Where the
    /// project holds them already and they still read, no second copy is named; the parts just written are then freed
    /// by a later [compact](Store::compact).
    ///
    /// Refused with [Refused::BlobLetGo] when a compact of the project, or a trim of the pieces its first parts lie in,
    /// came between.
    pub fn finish(self) -> Result<BlobRef, StoreError> {
        if self.given_up {
            return Err(given_up());
        }
        let Some(put) = self.put else {
            let blob = self.inner.project.inner().put_attachment(&self.first)?;
            self.inner.raise();
            return Ok(blob);
        };
        let blob = put.finish()?;
        self.inner.raise();
        Ok(blob)
    }
}

/// Bytes being read in parts, see [Store::blob_reader].
pub struct BlobReader {
    value: ValueReader,
    /// Copies other projects hold, read on from where this one fails
    others: VecDeque<ValueReader>,
    /// The part of the value read last, and how much of it was given
    part: Vec<u8>,
    at: usize,
    /// Bytes given in the parts before it
    given: u64,
    /// While a copy is read from its start in place of one that failed: what was given of that one
    before: Option<Before>,
}

/// What was given of a copy that failed, for the next copy to be held against.
struct Before {
    len: u64,
    hash: ContentHash,
    /// Of the next copy's bytes up to `len`
    now: blake3::Hasher,
}

impl core::fmt::Debug for BlobReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BlobReader")
            .field("stored", &self.value.stored)
            .field("given", &self.given)
            .finish_non_exhaustive()
    }
}

impl BlobReader {
    pub(super) fn new(value: ValueReader) -> Self {
        Self {
            value,
            others: VecDeque::new(),
            part: Vec::new(),
            at: 0,
            given: 0,
            before: None,
        }
    }

    /// With the copies `others` read, to go on with where this one fails.
    pub(crate) fn or(mut self, others: impl IntoIterator<Item = Self>) -> Self {
        for other in others {
            self.others.push_back(other.value);
            self.others.extend(other.others);
        }
        self
    }

    /// The next part, never empty; none after the last. What is given has passed the check of its own part, and the last
    /// part that of the length and the hash of all: an error in its place means the bytes are not `blob`.
    ///
    /// An error names the piece and the part that don't read ([ww_tape::bytes_track::ValueError] in
    /// [StoreError::Read]). A trim of the pieces they lie in while they are read is an error too: read them again.
    ///
    /// Bytes of another PC that are away ([StoreError::is_away]) are no damage, and no reason to turn to another copy: the
    /// next call asks for the same part again.
    pub fn next_part(&mut self) -> Result<Option<&[u8]>, StoreError> {
        if self.at >= self.part.len() && !self.fill()? {
            return Ok(None);
        }
        let rest = self.part.get(self.at..).unwrap_or_default();
        let part = rest.get(..BLOB_PART_BYTES.get() as usize).unwrap_or(rest);
        self.at += part.len();
        Ok(Some(part))
    }

    /// Read the next part of the value into [Self::part], from this copy or the next that reads; false after the last.
    fn fill(&mut self) -> Result<bool, StoreError> {
        self.given = self.given.max(self.value.read_to());
        // asked before the next part is read: one that fails may be in the hash already
        let given_hash = self.value.hash();
        let mut failed = None;
        loop {
            match self.fill_from_value() {
                Ok(Some(true)) => return Ok(true),
                Ok(Some(false)) => return Ok(false),
                // bytes given before
                Ok(None) => {}
                Err(e) => {
                    (self.part, self.at) = (Vec::new(), 0);
                    if e.is_away() {
                        return Err(e);
                    }
                    let e = failed.unwrap_or(e);
                    let Some(next) = self.others.pop_front() else {
                        return Err(e);
                    };
                    failed = Some(e);
                    if self.given > 0 && self.before.is_none() {
                        self.before = Some(Before { len: self.given, hash: given_hash, now: blake3::Hasher::new() });
                    } else if let Some(before) = &mut self.before {
                        before.now = blake3::Hasher::new();
                    }
                    self.value = next;
                }
            }
        }
    }

    /// The next part of [Self::value]: whether there is one; None for one given before as a whole.
    fn fill_from_value(&mut self) -> Result<Option<bool>, StoreError> {
        let from = self.value.read_to();
        self.at = 0;
        if !self.value.next_part(&mut self.part)? {
            return Ok(Some(false));
        }
        let Some(before) = &mut self.before else {
            return Ok(Some(true));
        };
        let left = usize::try_from(before.len.saturating_sub(from)).unwrap_or(usize::MAX);
        let (given, rest) = self.part.split_at_checked(left).unwrap_or((&self.part, &[]));
        before.now.update(given);
        self.at = given.len();
        if rest.is_empty() && self.value.read_to() < before.len {
            return Ok(None);
        }
        // what was given came from another copy: these bytes go on from it only when it was the same
        if hash_of(&before.now) != before.hash {
            return Err(self.value.changed());
        }
        let more = !rest.is_empty();
        self.before = None;
        Ok(more.then_some(true))
    }
}

fn hash_of(hasher: &blake3::Hasher) -> ContentHash {
    ContentHash(*hasher.finalize().as_bytes())
}

/// A source held open while its value is read.
struct Held(Arc<ProjectPiece>);

impl ByteSource for Held {
    type Error = PieceError;

    fn size(&self) -> Result<u64, PieceError> {
        self.0.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), PieceError> {
        self.0.read_at(offset, buf)
    }

    fn start(&self) -> Result<u64, PieceError> {
        self.0.start()
    }

    fn trusted(&self) -> bool {
        self.0.trusted()
    }
}

/// One stored value read part by part from a project's pieces.
///
/// Its parts are found by their numbers in the pieces' indexes, one piece at a time. What an entry or an index states is
/// taken only as far as the bytes bear it out: nothing is allocated by a stated length or number of parts, and no more is
/// read than the length stated.
pub(crate) struct ValueReader {
    pieces: ProjectPieces,
    stored: StoredBlob,
    track: TrackId,
    /// The source read now, and the next one to open
    tape: Option<TapeReader<Held>>,
    source: usize,
    /// The piece of [Self::tape] whose parts [Self::parts] are, and the next one to list
    listed: usize,
    piece: usize,
    parts: VecDeque<IndexEntry>,
    /// The number of the next part
    next: u64,
    buf: Vec<u8>,
    len: u64,
    hasher: blake3::Hasher,
    /// The bytes are read and are those stated
    whole: bool,
    /// The first piece that didn't list its parts: why a part is not found
    unlisted: Option<StoreError>,
}

impl ValueReader {
    /// The value `stored` names in `pieces`; nothing is read yet.
    pub(crate) fn new(pieces: ProjectPieces, stored: StoredBlob) -> Self {
        Self::on(blob_track(&stored), pieces, stored)
    }

    /// Value `at` of the heads track in `pieces`, which has one part and its seal.
    pub(crate) fn of_head(pieces: ProjectPieces, at: HeadRef) -> Self {
        let blob = BlobRef { hash: ContentHash(at.hash), len: at.len };
        Self::on(crate::head::heads_id(), pieces, StoredBlob { blob, value: at.value, parts: 2, lane: 0 })
    }

    fn on(track: TrackId, pieces: ProjectPieces, stored: StoredBlob) -> Self {
        Self {
            source: pieces.first(),
            pieces,
            track,
            tape: None,
            listed: 0,
            piece: 0,
            parts: VecDeque::new(),
            next: stored.value,
            stored,
            buf: Vec::new(),
            len: 0,
            hasher: blake3::Hasher::new(),
            whole: false,
            unlisted: None,
        }
    }

    /// Find part `part`, 0 the first, and go on from it, so its piece is held open from here on.
    fn begin_at(&mut self, part: u64) -> Result<(), StoreError> {
        self.next = self.stored.value.saturating_add(part);
        self.len = part.saturating_mul(u64::from(BLOB_PART_BYTES.get()));
        if self.len < self.stored.blob.len {
            let first = self.next_entry()?;
            self.parts.push_front(first);
        }
        Ok(())
    }

    /// The one part begun at, whose length its place gives; the hash of all is not checked.
    fn one_part(mut self) -> Result<Vec<u8>, StoreError> {
        let left = self.stored.blob.len.saturating_sub(self.len);
        let mut out = Vec::new();
        if left > 0 {
            let entry = self.next_entry()?;
            self.read(&entry, &mut out)?;
        }
        if out.len() as u64 != left.min(u64::from(BLOB_PART_BYTES.get())) {
            return Err(self.changed());
        }
        Ok(out)
    }

    /// Bytes read so far.
    fn read_to(&self) -> u64 {
        self.len
    }

    /// The hash of the bytes read so far.
    fn hash(&self) -> ContentHash {
        hash_of(&self.hasher)
    }

    fn changed(&self) -> StoreError {
        StoreError::Read(Box::new(AttachmentError::Changed { blob: self.stored.blob }))
    }

    /// Read the next part into `out`, in place of what it holds; false, with `out` empty, after the last. The part that
    /// completes the length is given only when the hash of all is the one stated.
    pub(crate) fn next_part(&mut self, out: &mut Vec<u8>) -> Result<bool, StoreError> {
        out.clear();
        if self.whole {
            return Ok(false);
        }
        let len = self.stored.blob.len;
        if self.len < len {
            let seal = self.stored.items().end.saturating_sub(1);
            if self.next >= seal {
                return Err(self.changed());
            }
            let entry = self.next_entry()?;
            let read = self.read(&entry, out).and_then(|()| {
                let to = self.len.saturating_add(out.len() as u64);
                if to > len { Err(self.changed()) } else { Ok(to) }
            });
            match read {
                Ok(to) => self.len = to,
                Err(e) => {
                    out.clear();
                    if e.is_away() {
                        // asked for again at the next call
                        self.parts.push_front(entry);
                    }
                    return Err(e);
                }
            }
            self.hasher.update(out);
            self.next = self.next.saturating_add(1);
            if self.len < len {
                return Ok(true);
            }
        }
        if self.hash() != self.stored.blob.hash {
            out.clear();
            return Err(self.changed());
        }
        self.whole = true;
        Ok(len > 0)
    }

    /// Read every part left into `sink`.
    pub(crate) fn read_all(&mut self, mut sink: impl FnMut(&[u8])) -> Result<(), StoreError> {
        let mut part = Vec::new();
        while self.next_part(&mut part)? {
            sink(&part);
        }
        Ok(())
    }

    /// Where part [Self::next] lies.
    fn next_entry(&mut self) -> Result<IndexEntry, StoreError> {
        loop {
            while let Some(entry) = self.parts.pop_front() {
                let item = entry.first_item.get();
                if item == self.next {
                    return Ok(entry);
                }
                if item > self.next {
                    return Err(self.absent(Absence::Gap { missing: self.next..item }));
                }
            }
            if !self.list_next()? {
                let why = if self.next == self.stored.value {
                    Absence::NotFound
                } else {
                    Absence::Torn { parts: self.next.saturating_sub(self.stored.value) }
                };
                return Err(self.absent(why));
            }
        }
    }

    /// Why a part is not found: a piece that didn't list its parts, else `why`. Where that piece's bytes are away the pieces
    /// are listed from the first again at the next call.
    fn absent(&mut self, why: Absence) -> StoreError {
        let value = ValueId(ItemNum::new(self.stored.value));
        let absent = || StoreError::Read(Box::new(ValueFault::Absent { value, why }));
        let e = self.unlisted.take().unwrap_or_else(absent);
        if e.is_away() {
            (self.tape, self.piece, self.source) = (None, 0, self.pieces.first());
            self.parts.clear();
        }
        e
    }

    /// List the value's parts in the next piece; false after the last. A piece that doesn't read is passed over: it is an
    /// error only when a part is not found in the others.
    fn list_next(&mut self) -> Result<bool, StoreError> {
        loop {
            if let Some(tape) = self.tape.as_ref().filter(|t| self.piece < t.pieces().len()) {
                let entries = tape.track_entries(self.piece, self.track).map_err(read_err);
                self.listed = self.piece;
                self.piece += 1;
                match entries {
                    Ok(entries) => {
                        let items = self.stored.items();
                        let ours = |e: &IndexEntry| e.kind == BlockKind::Events && items.contains(&e.first_item.get());
                        self.parts = entries.into_iter().filter(ours).collect();
                        return Ok(true);
                    }
                    Err(e) => {
                        self.unlisted.get_or_insert(e);
                        continue;
                    }
                }
            }
            if self.source >= self.pieces.count() {
                return Ok(false);
            }
            (self.tape, self.piece) = (None, 0);
            let opened = self.pieces.open(self.source).and_then(|p| TapeReader::open(Held(p)).map_err(read_err));
            self.source += 1;
            match opened {
                Ok(tape) => self.tape = Some(tape),
                Err(e) => {
                    self.unlisted.get_or_insert(e);
                }
            }
        }
    }

    /// Read the part at `entry` into `out`, its CRCs checked as the source's reader checks payloads. One whose bytes are away
    /// is not damaged.
    fn read(&mut self, entry: &IndexEntry, out: &mut Vec<u8>) -> Result<(), StoreError> {
        let at = PartAt {
            reader: self.source.saturating_sub(1),
            piece: self.listed,
            offset: entry.offset,
            part: entry.first_item,
            value_offset: Some(self.len),
        };
        let damaged = |cause| StoreError::Read(Box::new(ValueFault::Damaged { at, cause }));
        let not_part = |e| damaged(PartDamage::Part(e));
        let Some(tape) = &self.tape else {
            return Err(damaged(PartDamage::Changed));
        };
        let block = tape
            .read_block(self.listed, entry, &mut self.buf)
            .map_err(|e| StoreError::of_away(&e).unwrap_or_else(|| damaged(PartDamage::Read(e))))?;
        let chunk = block.chunk().ok_or_else(|| not_part(PartError::NotOneItem))?;
        let head = chunk.head();
        if head.track_id != self.track || head.first_item != entry.first_item {
            return Err(damaged(PartDamage::Changed));
        }
        if head.count != 1 {
            return Err(not_part(PartError::NotOneItem));
        }
        let payloads = Payloads::read(&chunk)
            .map_err(|e| not_part(PartError::Payloads(e)))?
            .ok_or_else(|| not_part(PartError::Columns))?;
        let bytes = payloads.get(0).filter(|b| !b.is_empty()).ok_or_else(|| not_part(PartError::Empty))?;
        out.extend_from_slice(bytes);
        Ok(())
    }
}

impl super::ProjectInner {
    /// A reader of `blob`, its first part found; None when this project doesn't hold it.
    pub(crate) fn blob_reader(&self, blob: &BlobRef) -> Result<Option<BlobReader>, StoreError> {
        Ok(self.value_at(blob, 0)?.map(BlobReader::new))
    }

    /// `blob` with its part `part` found; None when this project doesn't hold it.
    fn value_at(&self, blob: &BlobRef, part: u64) -> Result<Option<ValueReader>, StoreError> {
        // held until the first piece is open: a compact waits, and the file it replaces reads on
        let _writer = self.mux.reading("no panic holds the project's writer");
        let mut stored = self.stored_blob(blob);
        while let Some(s) = stored {
            let begun = self.pieces().and_then(|pieces| {
                let mut value = ValueReader::new(pieces, s);
                value.begin_at(part)?;
                Ok(value)
            });
            match begun {
                Ok(value) => return Ok(Some(value)),
                Err(e) => {
                    // a trim stored it again before it removed the pieces it lay in
                    stored = self.stored_blob(blob);
                    if stored == Some(s) {
                        return Err(e);
                    }
                }
            }
        }
        Ok(None)
    }
}

impl Store {
    /// Put bytes in parts: any number of them, of any length, nothing held but the parts on their way. Dropped before
    /// [BlobWriter::finish], it stores nothing that is listed.
    ///
    /// Refused as [Store::put_attachment], at the first part.
    pub fn blob_writer(&self) -> BlobWriter {
        BlobWriter {
            inner: Arc::clone(&self.inner).into(),
            first: Vec::new(),
            put: None,
            written: 0,
            given_up: false,
        }
    }

    /// The bytes of `blob` from byte `at` to the end of the stored part it lies in, at most [BLOB_PART_BYTES], without a read
    /// of those before; none from its end on.
    ///
    /// The part's own check is made. That of the hash of all takes a read of all: [Store::blob_reader]. A copy that fails gives
    /// way to that of a project this one references, as there.
    pub fn blob_at(&self, blob: &BlobRef, at: Bytes<u64>) -> Result<Vec<u8>, StoreError> {
        let part_bytes = u64::from(BLOB_PART_BYTES.get());
        let mut failed = None;
        let mut look = |store: &Self| {
            let found = store.inner.project.inner().value_at(blob, at.get() / part_bytes);
            match found.and_then(|value| value.map(ValueReader::one_part).transpose()) {
                Ok(part) => part,
                Err(e) => {
                    failed.get_or_insert(e);
                    None
                }
            }
        };
        let part = look(self).or_else(|| {
            let references = self.references();
            references.iter().filter_map(|r| self.referenced(r.project)).find_map(|store| look(&store))
        });
        match part {
            // below one part, which fits a usize
            Some(mut part) => Ok(part.split_off(part.len().min((at.get() % part_bytes) as usize))),
            None => Err(failed.unwrap_or(StoreError::Refused(Refused::NoAttachment { blob: *blob }))),
        }
    }

    /// Read `blob` in parts: the project's own copy, and from where it fails that of a project it references.
    /// [Refused::NoAttachment] when none holds it. The error of a copy whose first part is not found is given here, that
    /// of a later part when it is reached.
    pub fn blob_reader(&self, blob: &BlobRef) -> Result<BlobReader, StoreError> {
        let mut failed = None;
        let mut readers = Vec::new();
        let mut take = |reader: Result<Option<BlobReader>, StoreError>| match reader {
            Ok(reader) => readers.extend(reader),
            // another project may hold them whole
            Err(e) => _ = failed.get_or_insert(e),
        };
        take(self.inner.project.inner().blob_reader(blob));
        for store in self.references().iter().filter_map(|r| self.referenced(r.project)) {
            take(store.inner.project.inner().blob_reader(blob));
        }
        let mut readers = readers.into_iter();
        match readers.next() {
            Some(first) => Ok(first.or(readers)),
            None => Err(failed.unwrap_or(StoreError::Refused(Refused::NoAttachment { blob: *blob }))),
        }
    }
}
