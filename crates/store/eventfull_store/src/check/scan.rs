//! Every entry of a project file found by reading its blocks one after the other, no index asked, with what the
//! writer's state slots counted after each: the entries a file holds, whatever a reader by its indexes finds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eventfull_core::{CallOwned, EntryOwned, EntryTrack, HeadSlot, ProjectId, SlotKey, SlotOwned};
use shrink_wrap::prelude::*;
use ww_tape::index::IndexBlock;
use ww_tape::{Block, BlockKind, DescribeOwned, FileBlocks, FileError, KeyedItem, RecordTrack, Recovery, SessionTag};

use crate::check::Step;
use crate::check::logged::LoggedItems;
use crate::check::shared::SharedDefinitions;
use crate::describe::{is_entry_key, store_key};
use crate::error::{Refused, StoreError, fs_err, io};
use crate::files::StoreFiles;
use crate::gaps::{Gaps, Structure};
use crate::project::attachments::Parts;
use crate::project::state::STATE_TRACK;
use crate::read::is_state_block;

/// Bytes between two words on how far a scan is.
const STEP_BYTES: u64 = 8 << 20;

/// An entry as found in the file.
#[derive(Debug, Clone)]
pub(crate) struct Found {
    /// The piece it lies in, from 0 in the pieces held
    pub piece: usize,
    pub entry: EntryOwned,
    /// How many entries of its track its writer counted once it was applied; None when no slot after it says
    pub counted: Option<u64>,
    /// The number of its block among the blocks read, from 0
    pub block: u64,
    /// The session of its block: one per open of the file to write
    pub session: SessionTag,
    /// The blocks between which a reader by the indexes passes over it: from the first index block after it that
    /// doesn't list it to the first that does, none while none does
    pub hidden: Option<(u64, Option<u64>)>,
}

impl Found {
    /// Whether a reader by the indexes passed over the entry in the file as it was before block `at`.
    pub fn hidden_at(&self, at: u64) -> bool {
        self.hidden.is_some_and(|(from, to)| from < at && to.is_none_or(|to| to >= at))
    }
}

/// A place with bytes that are no good block.
#[derive(Debug, Clone)]
pub(crate) struct Bad {
    pub what: String,
    /// Whether it is of an index or a close, no data lost with it
    pub is_spare: bool,
    /// Whether it is of an index that readers do without
    pub is_index: bool,
    /// How many entries were found before it
    pub after: usize,
}

/// The entries each track held by its slots.
pub(crate) type Counts = BTreeMap<EntryTrack, u64>;

/// What a scan of a project's bytes found.
#[derive(Debug, Default)]
pub(crate) struct Scan {
    pub project: Option<ProjectId>,
    /// In file order
    pub entries: Vec<Found>,
    /// Entry records this build doesn't read
    pub unread: u64,
    /// Places in the files with bytes that are no good block, a torn end left out
    pub damage: Vec<Bad>,
    pub pieces: usize,
    /// Whether the first piece held is the project's first
    pub from_first: bool,
    /// The state as its slots put it last, by key: empty in a file written before slots
    pub slots: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The slots before the first entry found, in a project whose first piece is gone
    pub before: Option<BTreeMap<Vec<u8>, Vec<u8>>>,
    /// At each piece's start but the first: how many entries were found before it, and what the slots counted
    pub starts: Vec<(usize, Counts)>,
    /// The opens that passed over places, by the number of their first entry among those found: what their slots counted then. An
    /// open does so where bytes before it didn't read that may have held entries ([Self::passes_over])
    pub passed_places: BTreeMap<usize, Counts>,
    /// The first block of each session
    pub sessions: BTreeMap<SessionTag, u64>,
    /// How many entries were found before the newest head slot
    pub head_after: usize,
    /// What the slots count now
    pub counts: Counts,
    /// The parts of blobs the files hold, named by an entry or not
    pub parts: Parts,
    /// What the definitions say of the clocks that runs of older builds share
    pub shared: SharedDefinitions,
    /// The live logs held against the chunks
    pub logged: LoggedItems,
}

/// The files of the project at `path`, oldest first.
fn pieces_of(files: &dyn StoreFiles, path: &Path) -> Result<Vec<PathBuf>, StoreError> {
    if !files.is_dir(path) {
        return Ok(vec![path.to_path_buf()]);
    }
    Ok(files.pieces(path).map_err(fs_err)?.into_iter().map(|f| f.path).collect())
}

/// What the entry tracks and the state track are numbered in the chain.
#[derive(Debug, Default)]
struct Tracks {
    entries: BTreeSet<u32>,
    state: Option<u32>,
}

/// Where a scan is.
#[derive(Debug, Default)]
struct Walk {
    tracks: Tracks,
    /// The newest entry of each track no slot counted yet
    waiting: BTreeMap<EntryTrack, usize>,
    /// Blocks read
    block: u64,
    /// Where the piece starts in its file
    piece_at: u64,
    /// The piece's entries no index listed yet, by the offset of their block in the piece
    unlisted: BTreeMap<u64, core::ops::Range<usize>>,
}

/// Scan the project at `path` of `files`, opened to read alone: no lock is taken.
pub(crate) fn scan(files: &dyn StoreFiles, path: &Path, structure: &Structure, told: &mut dyn FnMut(Step)) -> Result<Scan, StoreError> {
    let mut s = Scan::default();
    let mut w = Walk::default();
    let mut buf = Vec::new();
    let paths = pieces_of(files, path)?;
    let len = |p: &PathBuf| files.stat(p).map_or(0, |s| s.len);
    let of = paths.iter().map(len).sum();
    let (mut read, mut say_at) = (0, 0);
    for (i, path) in paths.iter().enumerate() {
        let file = files.reader(path).map_err(io("open a project file to check it", path))?;
        let mut blocks = FileBlocks::with_recovery(file, Recovery::Resync);
        // damage is a torn end until a good block comes after it
        let mut gaps = Gaps::default();
        while let Some(block) = blocks.next_block() {
            let block = match block {
                Ok(b) => b,
                Err(FileError::Io(e)) => return Err(io("read a project file to check it", path)(e)),
                Err(e) => {
                    s.logged.gap();
                    gaps.bad(e);
                    continue;
                }
            };
            let len = block.bytes().len() as u64;
            if let Some(gap) = gaps.good(&block) {
                let is_spare = structure.is_spare(i, &gap)?;
                s.damage.push(Bad {
                    what: gap.why.to_string(),
                    is_spare,
                    is_index: is_spare && structure.meets_index(i, &gap),
                    after: s.entries.len(),
                });
            }
            if block.kind == BlockKind::PieceHead {
                s.head(&block)?;
            }
            // a chunk whose head alone reads: its place is known, so no entry is missing there
            if !block.is_intact() {
                s.damage.push(Bad {
                    what: format!("a chunk of {len} bytes whose data fails its check"),
                    is_spare: false,
                    is_index: false,
                    after: s.entries.len(),
                });
            }
            if let Some(chunk) = block.chunk() {
                let head = chunk.head();
                s.parts.add(head.track_id, head.first_item.get(), len);
            }
            s.logged.chunk(&block, w.block);
            let (first, head) = (s.entries.len(), block.kind == BlockKind::PieceHead);
            s.sessions.entry(block.session).or_insert(w.block);
            match block.kind {
                BlockKind::Index => match IndexBlock::read(&block) {
                    Ok(ix) => s.index(&ix, &mut w),
                    Err(e) => s.damage.push(Bad {
                        what: e.to_string(),
                        is_spare: false,
                        is_index: false,
                        after: s.entries.len(),
                    }),
                },
                k if k.holds_records() => {
                    let plain = block.decode(&mut buf).map_err(StoreError::Block)?;
                    let is_log = block.kind == BlockKind::Records && !is_state_block(&block);
                    s.records(&plain, (block.session, is_log), &mut w)?;
                }
                _ => {}
            }
            let at = blocks.offset();
            if read + at >= say_at {
                told(Step::Read { read: read + at, of });
                say_at = read + at + STEP_BYTES;
            }
            if head {
                w.piece_at = at;
                w.unlisted.clear();
            }
            if first < s.entries.len() {
                w.unlisted.insert(at.saturating_sub(w.piece_at), first..s.entries.len());
            }
            w.block += 1;
        }
        read += len(path);
    }
    if s.project.is_none() {
        return Err(StoreError::Refused(Refused::NotAProject));
    }
    s.logged.ended();
    if let Some(end) = s.logged.suspects_end() {
        count_twice(files, &paths, &mut s.logged, end)?;
    }
    Ok(s)
}

/// Read the first `end` blocks of `paths` once more, for the items that `logged` holds twice.
fn count_twice(files: &dyn StoreFiles, paths: &[PathBuf], logged: &mut LoggedItems, end: u64) -> Result<(), StoreError> {
    let mut n = 0;
    for path in paths {
        let file = files.reader(path).map_err(io("open a project file to check it", path))?;
        let mut blocks = FileBlocks::with_recovery(file, Recovery::Resync);
        while n < end
            && let Some(block) = blocks.next_block()
        {
            match block {
                Ok(block) => logged.held_twice(&block, n),
                Err(FileError::Io(e)) => return Err(io("read a project file to check it", path)(e)),
                // told by the first pass, which numbers the good blocks alone
                Err(_bad) => continue,
            }
            n += 1;
        }
    }
    Ok(())
}

impl Scan {
    /// The places with damage that may have held entries: the entries around the others follow on each other.
    pub fn damaged_entries(&self) -> Vec<&Bad> {
        let place = |i: usize| self.entries.get(i).and_then(|e| e.entry.place);
        let whole = |b: &&Bad| {
            let next = match b.after.checked_sub(1) {
                Some(before) => place(before).map(|p| p + 1),
                None => self.from_first.then_some(0),
            };
            next.is_none() || place(b.after) != next
        };
        self.damage.iter().filter(|b| !b.is_spare).filter(whole).collect()
    }

    fn head(&mut self, block: &Block<'_>) -> Result<(), StoreError> {
        let head = ww_tape::piece::PieceHeadBlock::read(block)
            .map_err(|_damaged| StoreError::Refused(Refused::NotAProject))?
            .head();
        if self.pieces == 0 {
            self.project = ProjectId::from_tape(&head.ident.owner);
            self.from_first = head.prev.is_none();
        }
        if self.pieces > 0 {
            self.starts.push((self.entries.len(), self.counts.clone()));
        }
        self.pieces += 1;
        Ok(())
    }

    /// Note which entries `ix` lists, and which it leaves out though they lie before it.
    fn index(&mut self, ix: &IndexBlock<'_>, w: &mut Walk) {
        for e in ix.entries() {
            for i in w.unlisted.remove(&e.offset).unwrap_or_default() {
                if let Some((_, to)) = self.entries.get_mut(i).and_then(|e| e.hidden.as_mut()) {
                    *to = Some(w.block);
                }
            }
        }
        for i in w.unlisted.values().flat_map(Clone::clone) {
            if let Some(e) = self.entries.get_mut(i) {
                e.hidden.get_or_insert((w.block, None));
            }
        }
    }

    /// Take the records of `block`, of session `session`; those of data may be a live log's with `is_log`.
    fn records(&mut self, block: &Block<'_>, (session, is_log): (SessionTag, bool), w: &mut Walk) -> Result<(), StoreError> {
        for record in block.records() {
            let record = record.map_err(StoreError::Block)?;
            let RecordTrack::Data(track) = record.track else {
                let Ok(definition) = DescribeOwned::from_ww_bytes_owned(record.item) else {
                    continue;
                };
                if let DescribeOwned::Track(t) = &definition {
                    if is_entry_key(&t.key) {
                        w.tracks.entries.insert(t.number.get());
                    } else if t.key == store_key(STATE_TRACK) {
                        w.tracks.state = Some(t.number.get());
                    }
                }
                self.logged.define(&definition);
                self.shared.take(definition);
                continue;
            };
            if w.tracks.entries.contains(&track.get()) {
                let Ok(entry) = EntryOwned::from_ww_bytes_owned(record.item) else {
                    self.unread += 1;
                    continue;
                };
                if self.entries.is_empty() && !self.from_first {
                    self.before = Some(self.slots.clone());
                }
                w.waiting.insert(entry.call.track(), self.entries.len());
                let passes_over = self.passes_over(&entry);
                self.entries.push(Found {
                    piece: self.pieces.saturating_sub(1),
                    entry,
                    counted: None,
                    block: w.block,
                    session,
                    hidden: None,
                });
                if passes_over {
                    self.passed_places.insert(self.entries.len() - 1, Counts::new());
                }
            } else if w.tracks.state == Some(track.get()) {
                self.slot(record.item, record.at.map(|t| t.ticks), &mut w.waiting);
            } else if let Some(at) = record.at.filter(|_| is_log) {
                self.logged.record(track.get(), at.ticks, record.item);
            }
        }
        Ok(())
    }

    /// Whether `entry`, the next one found, is the first of an open that passed over places: one after a gap in the piece it
    /// was opened at.
    fn passes_over(&self, entry: &EntryOwned) -> bool {
        let before = self.entries.last().filter(|b| b.piece + 1 == self.pieces).and_then(|b| b.entry.place);
        let is_gap = entry.place.zip(before).is_some_and(|(at, before)| at > before.saturating_add(1));
        is_gap && matches!(entry.call, CallOwned::Opened(_))
    }

    /// Note what a slot counts, for the entry it was put after: the newest of its track, at the slot's place.
    fn slot(&mut self, item: &[u8], place: Option<i64>, waiting: &mut BTreeMap<EntryTrack, usize>) {
        let Ok(KeyedItem { key, value }) = KeyedItem::read(item) else {
            return;
        };
        let slot_key = SlotKey::from_ww_bytes(key).ok();
        let Some(value) = value else {
            self.slots.remove(key);
            if let Some(SlotKey::Next(run)) = slot_key {
                self.counts.remove(&EntryTrack::Facts(run));
            }
            return;
        };
        self.slots.insert(key.to_vec(), value.to_vec());
        let (track, next) = match (slot_key, SlotOwned::from_ww_bytes_owned(value)) {
            (Some(SlotKey::Head), Ok(SlotOwned::Head(HeadSlot { next, .. }))) => {
                self.head_after = self.entries.len();
                (EntryTrack::Project, next)
            }
            (Some(SlotKey::Next(run)), Ok(SlotOwned::Next(n))) => (EntryTrack::Facts(run), n.next),
            _ => return,
        };
        self.counts.insert(track, next);
        // the head slot is the last of those put after an entry
        if track == EntryTrack::Project
            && let Some(mut open) = self.passed_places.last_entry()
            && *open.key() + 1 == self.entries.len()
        {
            open.insert(self.counts.clone());
        }
        let Some(&i) = waiting.get(&track) else { return };
        let Some(found) = self.entries.get_mut(i) else { return };
        if found.counted.is_none() && found.entry.place.and_then(|p| i64::try_from(p).ok()) <= place {
            found.counted = Some(next);
            waiting.remove(&track);
        }
    }
}
