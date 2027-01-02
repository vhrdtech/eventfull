//! A project file's index going on with the blocks written since it was read (CORE-289).
//!
//! A project file grows by a run at a time. Its index is then not read again: the blocks after those it holds are walked, and
//! their entries and definitions filed as a read of the whole file files them. What is read is what was written since,
//! however many runs the file holds.
//!
//! It stands only where nothing but more blocks came. A new piece, a close, a gap or damage, a definition that changes whose
//! a number is, and a block that isn't whole yet all leave the index to be read again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shrink_wrap::{DeserializeShrinkWrap as _, DeserializeShrinkWrapOwned as _};
use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::reader::Found;
use ww_tape::{Block, BlockKind, ByteSource, Describe, DescribeOwned, FLAG_WITH_NEXT, ItemHash, OwnerId, RecordTrack, Slot};
use ww_tape::{FileBlocks, FileError, WalkPoint};

use super::{
    ByOwner, Filed, LOGGED_BLOCK_BYTES, Numbers, Owners, ProjectIndex, WalkStart, Whose, logs_of, merged, whose_definition, whose_track,
};
use crate::describe::{Defined, Logged, Passed, Wires, tracks_defined, tracks_defined_by};
use crate::error::StoreError;
use crate::livelog::LogStep;
use crate::read::{PieceFound, SourceRead, piece_owner, source_err};

/// Most bytes written since that an index is read on by: of more, an index read anew passes over the chunks' bytes.
const READ_ON_BYTES_MAX: u64 = 64 << 20;

/// What an index read on needs beside its lists.
#[derive(Debug, Clone)]
pub(super) struct Going {
    /// Whose each track number the newest piece defines is
    tracks: Owners,
    /// What the live log's records of each of its tracks it holds some of are ([logs_of])
    logs: BTreeMap<u32, Option<Logged>>,
    numbers: Numbers,
    /// The clocks of the maps that every reader takes: one defined later may make the map an owner's
    mapped: BTreeSet<u32>,
    /// The definitions of the pieces before, which no open checks again; none where the newest was read first
    earlier: BTreeSet<ItemHash>,
    /// Where the walk goes on; None before the first
    point: Option<WalkPoint>,
}

/// A piece's definitions in the order of their slots, once some were added at the end of their list. A slot is read from its
/// definition when it is asked for: a file's definitions are many, and a place among them takes a few.
#[derive(Debug, Clone)]
pub(super) struct Slots {
    /// Their positions in slot order
    order: Vec<u32>,
}

/// The slot of the definition at `n`, one that reads.
fn slot_at(found: &PieceFound, n: u32) -> Option<Slot> {
    let d = Describe::from_ww_bytes(found.definitions.get(n as usize)?).ok()?;
    let hash = *found.hashes.get(n as usize)?;
    Some(Slot::of_definition(&d, || hash))
}

/// Where `slot` lies among the positions `list` of definitions, in slot order.
fn place(found: &PieceFound, list: &[u32], slot: &Slot) -> usize {
    list.partition_point(|n| slot_at(found, *n).is_some_and(|s| s < *slot))
}

/// Put position `n` of a definition in its place in `list`.
fn file_by_slot(found: &PieceFound, list: &mut Vec<u32>, n: u32) {
    if let Some(slot) = slot_at(found, n) {
        list.insert(place(found, list, &slot), n);
    }
}

impl Slots {
    /// Of the definitions of `found`, in slot order as a checkpoint and a scan list them; None where one has no slot.
    fn of(found: &PieceFound) -> Option<Self> {
        let order: Vec<u32> = (0..u32::try_from(found.definitions.len()).ok()?).collect();
        let slots = order.iter().map(|n| slot_at(found, *n)).collect::<Option<Vec<Slot>>>()?;
        slots.is_sorted_by(|a, b| a < b).then_some(Self { order })
    }

    /// The position of the definition of `slot`.
    fn find(&self, found: &PieceFound, slot: &Slot) -> Option<u32> {
        let n = *self.order.get(place(found, &self.order, slot))?;
        (slot_at(found, n).as_ref() == Some(slot)).then_some(n)
    }
}

/// Make room for `more` in `list`, and for a 64th of it beside: a list that doubles holds as much room as the lists it is of,
/// and these are kept as long as the process reads the file.
fn make_room<T>(list: &mut Vec<T>, more: usize) {
    if list.capacity() - list.len() < more {
        list.reserve_exact(more + list.len() / 64);
    }
}

/// A definition met by the walk.
struct Said {
    slot: Slot,
    hash: ItemHash,
    item: Arc<[u8]>,
    /// Its block's offset in the piece
    at: u64,
}

/// What a walk of the blocks written since found.
struct Walked {
    entries: Vec<IndexEntry>,
    definitions: Vec<Said>,
    /// The blocks of records, by offset in the piece
    records: BTreeMap<u64, Vec<u8>>,
    point: WalkPoint,
}

impl Filed {
    /// The positions of its definitions in slot order.
    pub(super) fn by_slot(&self) -> Vec<usize> {
        match &self.slots {
            Some(slots) => slots.order.iter().map(|n| *n as usize).collect(),
            None => (0..self.found.definitions.len()).collect(),
        }
    }

    /// `list`, a value of each of its definitions, in slot order.
    pub(super) fn in_slot_order<T: Clone>(&self, list: &Arc<Vec<T>>) -> Arc<Vec<T>> {
        match &self.slots {
            Some(slots) => super::listed(&slots.order, list),
            None => Arc::clone(list),
        }
    }

    /// The positions `a` and `b` of definitions, both in slot order, in slot order and each once.
    pub(super) fn merged(&self, a: &[u32], b: &[u32]) -> Vec<u32> {
        if self.slots.is_none() {
            return merged(a, b).collect();
        }
        let mut all: Vec<u32> = a.iter().chain(b).copied().collect();
        all.sort_by_cached_key(|n| slot_at(&self.found, *n));
        all.dedup();
        all
    }
}

impl ByOwner {
    /// File definition `n` in its place by slot.
    fn file(&mut self, found: &PieceFound, n: u32, whose: Whose) {
        match whose {
            Whose::Of(o) => file_by_slot(found, self.of.entry(o).or_default(), n),
            Whose::Every => file_by_slot(found, &mut self.every, n),
            Whose::Nobody => {}
        }
    }
}

impl Going {
    /// For `index`, whose newest piece is `newest`.
    fn of(index: &ProjectIndex, newest: &Filed) -> Self {
        let mut going = Self {
            tracks: Owners::default(),
            logs: BTreeMap::new(),
            numbers: Numbers::default(),
            mapped: BTreeSet::new(),
            earlier: BTreeSet::new(),
            point: None,
        };
        let mut known = BTreeSet::new();
        let pieces = index.infos.iter().zip(&index.pieces).filter_map(|(info, f)| Some((piece_owner(info), f.as_ref()?)));
        // the newest first: of the others only what it lacks is decoded
        for (owner, f) in pieces.rev() {
            let is_newest = std::ptr::eq(f, newest);
            let mut all = Vec::new();
            for ((item, hash), passed) in f.found.definitions.iter().zip(f.found.hashes.iter()).zip(f.found.passed.iter()) {
                if !is_newest && !index.is_tail {
                    going.earlier.insert(*hash);
                }
                if !known.insert(*hash) {
                    continue;
                }
                let defined = tracks_defined(item);
                _ = going.numbers.take(passed.as_ref(), &defined, owner);
                all.extend(defined);
            }
            if is_newest {
                for t in &all {
                    going.tracks.set(t.number, whose_track(t.owner, (t.number, t.entry), owner));
                }
                going.logs = logs_of(&all).into_iter().filter(|(_, logged)| logged.is_some()).collect();
            }
            for n in &f.definitions.every {
                going.maps(f.found.passed.get(*n as usize).and_then(Option::as_ref));
            }
        }
        going
    }

    /// Note the clocks of a map that every reader takes.
    fn maps(&mut self, passed: Option<&Passed>) {
        if let Some(Passed::Map { from, to }) = passed {
            self.mapped.extend([*from, *to]);
        }
    }

    /// Take a new definition of the newest piece, one `piece` owns; None when it changes whose a number is, or what its log is.
    fn take(&mut self, passed: Option<&Passed>, defined: &[Defined], piece: Option<OwnerId>) -> Option<()> {
        if let Some(Passed::Clock { number, .. }) = passed
            && self.mapped.contains(number)
        {
            return None;
        }
        self.numbers.take(passed, defined, piece)?;
        for t in defined {
            let known = self.logs.get(&t.number).copied().flatten();
            if self.tracks.get(t.number).is_some() && known != t.logged {
                return None;
            }
            self.tracks.set(t.number, whose_track(t.owner, (t.number, t.entry), piece));
            if t.logged.is_some() {
                self.logs.insert(t.number, t.logged);
            }
        }
        Some(())
    }
}

impl Numbers {
    /// Take the clock and the tracks a definition defines in a piece `piece` owns; None when one of them has another owner.
    fn take(&mut self, passed: Option<&Passed>, defined: &[Defined], piece: Option<OwnerId>) -> Option<()> {
        let mut is_same = true;
        if let Some(Passed::Clock { owner, number }) = passed {
            is_same &= self.clocks.note(*number, Whose::Of(*owner));
        }
        for t in defined {
            is_same &= self.tracks.note(t.number, whose_track(t.owner, (t.number, t.entry), piece));
        }
        is_same.then_some(())
    }
}

impl ProjectIndex {
    /// The index of `file`, a file of this PC that grew since this one was read, by the blocks written since alone. None where
    /// more than that changed, and the file is to be read anew.
    pub(super) fn read_on<S: ByteSource + ?Sized>(mut self, file: &S) -> Result<Option<Self>, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let len = file.size().map_err(source_err)?;
        let whole = self.whole.take();
        if len != self.len && self.go_on(file, len)?.is_none() {
            return Ok(None);
        }
        if let Some(whole) = whole
            && let Some(whole) = Arc::unwrap_or_clone(whole).read_on(file)?
        {
            _ = self.whole.set(Arc::new(whole));
        }
        Ok(Some(self))
    }

    /// Take the blocks up to byte `len` of `file`; None where they don't just go on, this index then of no use.
    fn go_on<S: ByteSource + ?Sized>(&mut self, file: &S, len: u64) -> Result<Option<()>, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        if !self.goes_on(len) {
            return Ok(None);
        }
        let Some(newest) = self.pieces.last().and_then(Option::as_ref) else {
            return Ok(None);
        };
        let mut going = self.going.take().unwrap_or_else(|| Going::of(self, newest));
        let Some(walked) = self.walk_on(file, len, going.point)? else {
            return Ok(None);
        };
        going.point = Some(walked.point);
        let (Some(info), Some(Some(newest))) = (Arc::make_mut(&mut self.infos).last_mut(), self.pieces.last_mut()) else {
            return Ok(None);
        };
        if newest.take_walked(walked, &mut going, piece_owner(info))?.is_none() {
            return Ok(None);
        }
        info.info.end = len;
        self.len = len;
        self.from = WalkStart::LetGo;
        self.going = Some(going);
        Ok(Some(()))
    }

    /// Whether the newest piece ends with the last byte read, whole and unclosed, and every block of it has its owner.
    fn goes_on(&self, len: u64) -> bool {
        let Some((info, Some(f))) = self.infos.last().zip(self.pieces.last()) else {
            return false;
        };
        let is_whole = info.end == self.len
            && info.found != Found::Tail
            && info.cut.is_none()
            && info.version.is_none()
            && info.close_error.is_none()
            && info.unknown_index.is_none()
            && info.gaps.is_empty()
            && info.replaced.is_empty()
            && info.dropped_runs.is_empty();
        let is_damaged = self.damage.iter().chain(self.stretches.iter().map(|s| &s.at)).any(|d| d.offset >= info.start);
        let is_told = f.every.is_empty()
            && !f.has_unstepped
            && !f.found.partial
            && f.found.lost.is_empty()
            && f.found.pages.pages.is_empty()
            && f.found.pages.puts.is_empty();
        let more = len.checked_sub(self.len);
        is_whole && !is_damaged && is_told && more.is_some_and(|more| more <= READ_ON_BYTES_MAX)
    }

    /// Walk the blocks from the last one read, or from `point`, to byte `len` of `file`; None where they aren't more blocks of
    /// the newest piece up to there.
    fn walk_on<S: ByteSource + ?Sized>(&self, file: &S, len: u64, point: Option<WalkPoint>) -> Result<Option<Walked>, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let Some((info, Some(f))) = self.infos.last().zip(self.pieces.last()) else {
            return Ok(None);
        };
        let Some(last) = f.found.entries.last() else { return Ok(None) };
        let source = |at: u64| SourceRead { src: file, at, len };
        // the first walk starts at a block it knows: the file is the one read, and the next block follows that one
        let mut blocks = if let Some(point) = point {
            FileBlocks::resume(source(point.offset()), point)
        } else {
            let at = info.start.saturating_add(last.offset);
            FileBlocks::new(source(at)).starting_at(at)
        };
        let (mut entries, mut definitions, mut records) = (Vec::new(), Vec::new(), BTreeMap::new());
        let mut at = point.map(|p| p.offset());
        let mut is_torn = false;
        while let Some(next) = blocks.next_block() {
            let block = match next {
                Ok(block) => block,
                Err(FileError::Io(e)) => return Err(StoreError::read(e)),
                Err(_) => return Ok(None),
            };
            let (kind, flags, block_len) = (block.kind, block.flags, block.bytes().len() as u64);
            let mut listed = None;
            if block.version != ww_tape::VERSION {
                return Ok(None);
            }
            match kind {
                BlockKind::Index => {}
                BlockKind::Events | BlockKind::Series | BlockKind::Levels | BlockKind::Summary | BlockKind::TileSummary => {
                    listed = Some((block_entries(&block), None));
                }
                BlockKind::Records | BlockKind::KeyedPuts => {
                    let Some(said) = definitions_of(&block) else { return Ok(None) };
                    listed = Some((block_entries(&block), Some((block.bytes().to_vec(), said))));
                }
                _ => return Ok(None),
            }
            let offset = blocks.offset();
            let Some(in_piece) = offset.checked_sub(info.start) else {
                return Ok(None);
            };
            let end = offset.saturating_add(block_len);
            match at {
                // the last block listed, met again
                None => {
                    let is_it = offset == info.start.saturating_add(last.offset) && block_len == u64::from(last.len) && kind == last.kind;
                    if !is_it {
                        return Ok(None);
                    }
                }
                // an index block after it, read before
                Some(_) if end <= self.len => {
                    if kind != BlockKind::Index {
                        return Ok(None);
                    }
                }
                Some(before) => {
                    if offset != before || offset < self.len {
                        return Ok(None);
                    }
                    // the writer's own block ends a run of blocks marked to go on
                    is_torn = flags & FLAG_WITH_NEXT != 0 && kind != BlockKind::Index;
                    if let Some((of_block, held)) = listed {
                        entries.extend(of_block.into_iter().map(|e| IndexEntry { offset: in_piece, ..e }));
                        if let Some((bytes, said)) = held {
                            definitions.extend(said.into_iter().map(|(slot, hash, item)| Said { slot, hash, item, at: in_piece }));
                            records.insert(in_piece, bytes);
                        }
                    }
                }
            }
            at = Some(end);
        }
        let Some(point) = blocks.point().filter(|p| !is_torn && at == Some(len) && p.offset() == len) else {
            return Ok(None);
        };
        Ok(Some(Walked { entries, definitions, records, point }))
    }
}

/// The entries of `block`, at offset 0.
fn block_entries(block: &Block<'_>) -> Vec<IndexEntry> {
    IndexEntry::all_of_block(0, block)
}

/// A definition in a block: its slot, its hash and its bytes.
type Definition = (Slot, ItemHash, Arc<[u8]>);

/// The definitions in `block`, a block of records; None for one that doesn't read, or a definition without a slot.
fn definitions_of(block: &Block<'_>) -> Option<Vec<Definition>> {
    let mut decoded = Vec::new();
    let block = block.decode(&mut decoded).ok()?;
    let mut out = Vec::new();
    for r in block.records() {
        let r = r.ok()?;
        if r.track == RecordTrack::Definitions {
            out.push((Slot::of(r.track, r.item, false)?, ItemHash::of(r.item), Arc::from(r.item)));
        }
    }
    Some(out)
}

impl Filed {
    /// Take what a walk found after this piece's blocks, one `piece` owns; None where more than blocks came.
    fn take_walked(&mut self, walked: Walked, going: &mut Going, piece: Option<OwnerId>) -> Result<Option<()>, StoreError> {
        let Walked { entries, definitions, records, .. } = walked;
        if entries.iter().any(|e| e.track_id == STATE_TRACK_ID && e.state().is_none()) {
            return Ok(None);
        }
        if self.take_definitions(definitions, going, piece).is_none() {
            return Ok(None);
        }
        let from = self.found.entries.len();
        self.bytes += entries.len() * size_of::<IndexEntry>();
        make_room(&mut self.found.entries, entries.len());
        self.found.entries.extend(entries);
        let first = self.found.entries.get(from).map_or(0, |e| e.offset);
        self.file_entries(from, (&going.tracks, &going.logs), |e, buf| {
            buf.clear();
            // one it doesn't hold doesn't read: every reader says so
            buf.extend_from_slice(records.get(&e.offset).map_or(&[][..], Vec::as_slice));
            Ok(())
        })?;
        let logged = self
            .found
            .logged
            .range(first..)
            .map(|(_, steps)| LOGGED_BLOCK_BYTES + steps.len() * size_of::<LogStep>());
        self.bytes += logged.sum::<usize>();
        Ok(Some(()))
    }

    /// Take the definitions `said`, in file order; None where one changes whose a number is, or another thing than its own.
    fn take_definitions(&mut self, said: Vec<Said>, going: &mut Going, piece: Option<OwnerId>) -> Option<()> {
        if said.is_empty() {
            return Some(());
        }
        // made again with those added
        self.for_every = std::sync::OnceLock::new();
        let mut slots = match self.slots.take() {
            Some(slots) => slots,
            None => Slots::of(&self.found)?,
        };
        let mut added = Vec::new();
        for s in said {
            let there = slots.find(&self.found, &s.slot);
            let PieceFound { definitions, hashes, passed, wires, bundles, check, .. } = &mut self.found;
            let (definitions, hashes) = (Arc::make_mut(definitions), Arc::make_mut(hashes));
            let (passed, check) = (Arc::make_mut(passed), Arc::make_mut(check));
            if there.and_then(|n| hashes.get(n as usize)) == Some(&s.hash) {
                continue;
            }
            if !going.earlier.contains(&s.hash) && check.last() != Some(&s.at) {
                check.push(s.at);
            }
            let d = DescribeOwned::from_ww_bytes_owned(&s.item).ok()?;
            let (passes, defined) = (Passed::of_decoded(&d), tracks_defined_by(&d));
            self.bytes += s.item.len();
            if let Some(n) = there {
                // said anew: a clock map measured again, a track described further
                let n = n as usize;
                let (item, hash) = (definitions.get_mut(n)?, hashes.get_mut(n)?);
                let was = DescribeOwned::from_ww_bytes_owned(item).ok()?;
                let is_same = passes.is_some() && passed.get(n) == Some(&passes) && tracks_defined_by(&was) == defined;
                if !is_same || Wires::of(&was) != Wires::of(&d) {
                    return None;
                }
                self.bytes = self.bytes.saturating_sub(item.len());
                (*item, *hash) = (s.item, s.hash);
                continue;
            }
            going.take(passes.as_ref(), &defined, piece)?;
            wires.take(&d);
            if let DescribeOwned::Bundle { hash: name, bytes } = d {
                Arc::make_mut(bundles).insert(s.hash, (name, Arc::from(bytes.as_slice())));
            }
            let n = u32::try_from(definitions.len()).ok()?;
            make_room(definitions, 1);
            make_room(hashes, 1);
            make_room(passed, 1);
            definitions.push(s.item);
            hashes.push(s.hash);
            passed.push(passes);
            slots.order.insert(place(&self.found, &slots.order, &s.slot), n);
            added.push(n);
        }
        // once every number is known: a map is its clocks' owner's
        for n in added {
            let passes = self.found.passed.get(n as usize).and_then(Option::as_ref);
            let whose = whose_definition(passes, &going.numbers, piece);
            self.definitions.file(&self.found, n, whose);
            if whose == Whose::Every {
                going.maps(passes);
                if self.is_of_clocks(n as usize) {
                    file_by_slot(&self.found, &mut self.clocks_for_every, n);
                }
            }
        }
        self.slots = Some(slots);
        Some(())
    }
}
