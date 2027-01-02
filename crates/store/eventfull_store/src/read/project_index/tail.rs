//! A project file's index read from its newest piece, the record blocks of the pieces before it left unread (CORE-248).
//!
//! A cut carries the project's state as slots into the next piece, and a close that cuts puts every definition in force
//! there too ([gather](crate::project::gather)). An open then needs no entry of the pieces before, and no live log of a run
//! that the newest piece tells to have its items in chunks ([told_logs](crate::project::told_logs)); any other run that
//! logged is opened by the [whole](ProjectIndex::whole) index. What the index of an older piece still gives is where its chunks lie, and its
//! definitions by hash, taken from the newest piece.
//!
//! A gather that put every definition there says so in the piece itself ([DefinitionsGathered]): the entries of the older
//! pieces' definitions are left unread too, and each of these pieces is taken to hold the definitions of the newest. Without
//! that word, as in a project an older build gathered, they are read.
//!
//! [DefinitionsGathered]: eventfull_core::DefinitionsGathered
//!
//! It stands only where the newest piece starts from whole slots in which every run is closed
//! ([tail_start](crate::project::tail_start)); elsewhere the whole file is read. A reader of what lies before, the
//! history or every entry, asks for the [whole](ProjectIndex::whole) index.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use shrink_wrap::DeserializeShrinkWrapOwned as _;
use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{BlockKind, DescribeOwned, ItemHash, OwnerId, PieceId, PieceInfo, Slot, TapeReader};
use ww_tape_fs::FsError;

use super::{Filed, Numbers, ProjectIndex, WalkStart, Whose, classify, file_defined, in_order, index_ahead, start_of};
use crate::describe::{Defined, Logged, Passed, gathered_in};
use crate::error::StoreError;
use crate::livelog::Stepped;
use crate::project::Start;
use crate::read::known::KnownDefinitions;
use crate::read::{KeptPiece, PassedOver, PieceFound, chunk_list, kept_pieces, opened_blocks, piece_found, piece_owner, read_err};
use crate::sources::{PieceFile, PieceSources};

/// One open file as the source of a reader.
struct OneFile(Arc<PieceFile>);

impl PieceSources for OneFile {
    type Error = FsError;
    type Source = PieceFile;

    fn count(&self) -> usize {
        1
    }

    fn open(&self, _: usize) -> Result<Arc<PieceFile>, StoreError> {
        Ok(Arc::clone(&self.0))
    }

    fn file(&self, _: usize) -> Option<Arc<PieceFile>> {
        Some(Arc::clone(&self.0))
    }

    fn path(&self, _: usize) -> Option<&Path> {
        None
    }
}

/// Whether `e` lists a block of records that only a read of the whole file needs: of entries, a live log or definitions.
fn is_set_aside(e: &IndexEntry) -> bool {
    e.kind == BlockKind::Records && (e.track_id != STATE_TRACK_ID || e.state().is_some_and(|s| s.slot.is_definition()))
}

/// Whether `e` lists a block no writer of this build puts in a closed piece: only a read of the whole file says what it is.
fn is_unknown(e: &IndexEntry) -> bool {
    e.kind == BlockKind::CodedRecords || (e.track_id == STATE_TRACK_ID && e.state().is_none())
}

/// The definitions of a newest piece that holds those of all before it, and the tracks of theirs.
struct AllHeld {
    definitions: Arc<Vec<Arc<[u8]>>>,
    hashes: Arc<Vec<ItemHash>>,
    passed: Arc<Vec<Option<Passed>>>,
    wires: crate::describe::Wires,
    bundles: Arc<super::Bundles>,
    /// Those defined in the newest piece alone, after the gather, are left out: no log of an older piece is theirs
    defined: Vec<Defined>,
}

impl AllHeld {
    /// By the newest piece `newest` of id `id`, classified, which defines the tracks `defined`; None where it doesn't say so, or
    /// a definition of it doesn't read: the older pieces hold it.
    fn by(newest: &PieceFound, id: PieceId, defined: &[Defined]) -> Option<Self> {
        if newest.partial || !newest.lost.is_empty() {
            return None;
        }
        let others = newest.definitions.iter().zip(newest.hashes.iter()).zip(newest.passed.iter());
        let mut others = others.filter(|(_, passed)| passed.is_none()).map(|(d, _)| d);
        let (_, word) = others.find(|(item, _)| gathered_in(item) == Some(id))?;
        let states = || newest.entries.iter().filter_map(|e| Some((e.offset, e.state()?)));
        let (said_at, _) = states().find(|(_, s)| s.hash == *word)?;
        let (mut before, mut after) = (BTreeSet::new(), BTreeSet::new());
        for (at, s) in states() {
            if let Slot::Track { number } = s.slot {
                _ = if at < said_at { &mut before } else { &mut after }.insert(number.get());
            }
        }
        let is_older = |d: &&Defined| before.contains(&d.number) || !after.contains(&d.number);
        Some(Self {
            definitions: Arc::clone(&newest.definitions),
            hashes: Arc::clone(&newest.hashes),
            passed: Arc::clone(&newest.passed),
            wires: newest.wires,
            bundles: Arc::clone(&newest.bundles),
            defined: defined.iter().filter(is_older).copied().collect(),
        })
    }

    /// Give them to `found`, a piece before the newest whose own were left unread.
    fn give(&self, found: &mut PieceFound) {
        found.definitions = Arc::clone(&self.definitions);
        found.hashes = Arc::clone(&self.hashes);
        found.passed = Arc::clone(&self.passed);
        found.wires = self.wires;
        found.bundles = Arc::clone(&self.bundles);
    }
}

/// Whether definition `item` is one a writer puts itself in each piece: its producer or its layout.
fn is_of_writer(item: &[u8]) -> bool {
    matches!(DescribeOwned::from_ww_bytes_owned(item), Ok(DescribeOwned::Producer(_) | DescribeOwned::Layout(_)))
}

/// Closed piece `piece` of `t`, one before the newest: its chunks' pages and its definitions as `by` says, its blocks of
/// records set aside unread. None where its index doesn't read, or lists what only a read of the whole file tells.
fn older_piece(t: &TapeReader<&PieceFile>, piece: usize, by: chunk_list::DefinedBy<'_>) -> Result<Option<PieceFound>, StoreError> {
    let found = match chunk_list::older_entries(t, piece, by) {
        Ok(found) => found,
        Err(chunk_list::Found::Read(ww_tape::ReadError::Source(e)) | chunk_list::Found::Definitions(ww_tape::ReadError::Source(e))) => {
            return Err(super::source_err(e));
        }
        Err(_) => return Ok(None),
    };
    let mut found = PieceFound::of(found);
    if found.partial || !found.lost.is_empty() || found.entries.iter().any(is_unknown) {
        return Ok(None);
    }
    found.entries.retain(|e| !is_set_aside(e));
    found.check = Arc::default();
    Ok(Some(found))
}

/// Whose logs in the pieces before the newest of `pieces` may hold items that no chunk does: every run's with a log and an
/// events track there, unless the newest piece tells of each such track first that its log is off. None where whose a
/// logged track is can't be told.
fn untold(pieces: &[Option<Filed>]) -> Option<BTreeSet<[u8; 32]>> {
    let (newest, older) = pieces.split_last()?;
    let told = told_first(newest.as_ref());
    let (mut logs, mut untold) = (BTreeSet::new(), BTreeSet::new());
    for (whose, number, logged) in older.iter().flatten().flat_map(|f| f.logs.iter()) {
        match (whose, logged) {
            (Whose::Every, _) => return None,
            (Whose::Of(owner), Logged::Marks) => _ = logs.insert(*owner),
            (Whose::Of(owner), Logged::Items) if told.get(number) != Some(&true) => _ = untold.insert(*owner),
            (Whose::Nobody, _) | (Whose::Of(_), Logged::Items) => {}
        }
    }
    Some(untold.intersection(&logs).copied().collect())
}

/// Whether the first mark of each logged track in `piece` switches its log off
/// ([first_told](crate::project::told_logs::first_told)).
fn told_first(piece: Option<&Filed>) -> BTreeMap<u32, bool> {
    let marks = piece.into_iter().flat_map(|f| f.found.logged.values()).flat_map(|steps| steps.iter());
    crate::project::told_logs::first_told(marks.filter_map(|s| match &s.what {
        Stepped::Mark(item) => Some(&**item),
        Stepped::Items { .. } => None,
    }))
}

impl ProjectIndex {
    /// Whether the first mark of each logged track in the piece of seq `seq` switches its log off; none for no such piece.
    pub(crate) fn told_first_in(&self, seq: u64) -> BTreeMap<u32, bool> {
        let is_it = |info: &KeptPiece| info.head_read().and_then(|h| h.head.as_ref()).is_some_and(|(h, _)| h.ident.seq == seq);
        let piece = self.infos.iter().position(is_it).and_then(|n| self.pieces.get(n));
        told_first(piece.and_then(Option::as_ref))
    }

    /// The index of `file` from its newest piece; None where it doesn't stand, and the whole file is to be read.
    pub(super) fn read_tail(file: &Arc<PieceFile>) -> Result<Option<Self>, StoreError> {
        let Some(mut index) = Self::newest_first(file)? else {
            return Ok(None);
        };
        index.is_tail = true;
        let index = Arc::new(index);
        let start = crate::project::tail_start(OneFile(Arc::clone(file)), &index)?;
        Ok(Arc::into_inner(index).filter(|_| start.is_some()).map(|index| Self { start, ..index }))
    }

    /// Whether `held`, every definition a gather puts in a new piece, stands for all that the pieces of this whole index define:
    /// an opening from that piece then needs none of theirs. A definition may be replaced by another of the same track, clock,
    /// map or run, the writer's own say nothing of the data, and every other is to be held as it is.
    pub(crate) fn is_all_in<'a>(&self, held: impl Iterator<Item = &'a [u8]>) -> bool {
        let (mut hashes, mut passed) = (BTreeSet::new(), BTreeSet::new());
        for item in held {
            hashes.insert(ItemHash::of(item));
            passed.extend(DescribeOwned::from_ww_bytes_owned(item).ok().and_then(|d| Passed::of_decoded(&d)));
        }
        let stands_for = |((item, hash), passes): ((&Arc<[u8]>, &ItemHash), &Option<Passed>)| {
            hashes.contains(hash)
                || match passes {
                    Some(Passed::Run { describe: false, .. }) => false,
                    Some(p) => passed.contains(p),
                    None => gathered_in(item).is_some() || is_of_writer(item),
                }
        };
        let is_whole = |f: &PieceFound| !f.partial && f.lost.is_empty() && !f.entries.iter().any(is_unknown);
        let all = |f: &PieceFound| f.definitions.iter().zip(f.hashes.iter()).zip(f.passed.iter()).all(stands_for);
        !self.is_tail
            && self.damage.is_empty()
            && self.pieces.iter().all(|f| f.as_ref().is_some_and(|f| is_whole(&f.found) && all(&f.found)))
    }

    /// [Self::read_tail], not asked yet whether it stands.
    fn newest_first(src: &Arc<PieceFile>) -> Result<Option<Self>, StoreError> {
        let mut t = TapeReader::open(&**src).map_err(read_err)?;
        let Some(last) = t.pieces().len().checked_sub(1).filter(|last| *last > 0) else {
            return Ok(None);
        };
        let is_closed = |p: &PieceInfo| p.found == ww_tape::reader::Found::Tail && p.close.is_some();
        if !t.pieces().iter().take(last).all(is_closed) {
            return Ok(None);
        }
        let (mut known, mut damage, mut stretches) = (KnownDefinitions::by_last(), Vec::new(), Vec::new());
        let mut passed = PassedOver { damage: &mut damage, stretches: &mut stretches };
        // the follower's start takes the last copies, so they are the ones read
        let ahead = |info: &PieceInfo, entries: &[IndexEntry]| src.read_ahead(opened_blocks(info, entries, crate::read::CopiesRead::Last));
        index_ahead::read(src, &t);
        // the newest first: it holds the definitions the others name
        let Some(mut newest) = piece_found(&mut t, (last, 0), true, &ahead, (&mut known, &mut passed))? else {
            return Ok(None);
        };
        if !damage.is_empty() || !stretches.is_empty() {
            return Ok(None);
        }
        let newest_defined = classify(&mut newest);
        let id = t.head(last).map_err(read_err)?.head.as_ref().map(|(h, _)| h.ident.id);
        let held = id.and_then(|id| AllHeld::by(&newest, id, &newest_defined));
        if held.is_none() {
            index_ahead::older_definitions(src, &t);
        }
        let mut found = Vec::with_capacity(last + 1);
        for piece in 0..last {
            let by = match &held {
                Some(held) => chunk_list::DefinedBy::Later(&held.defined),
                None => chunk_list::DefinedBy::Piece(&mut known),
            };
            let Some(mut f) = older_piece(&t, piece, by)? else {
                return Ok(None);
            };
            let defined = match &held {
                Some(held) => {
                    held.give(&mut f);
                    Cow::Borrowed(&*held.defined)
                }
                None => Cow::Owned(classify(&mut f)),
            };
            // an index a scan stood in for: the whole index tells of it
            if !t.lost_stretches(piece).map_err(read_err)?.is_empty() {
                return Ok(None);
            }
            found.push((f, defined));
        }
        found.push((newest, Cow::Owned(newest_defined)));
        let infos = kept_pieces(&t)?;
        if !in_order(&infos) {
            return Ok(None);
        }
        let mut numbers = Numbers::default();
        let mut pieces = Vec::with_capacity(found.len());
        for (info, (f, defined)) in infos.iter().zip(found) {
            pieces.push(Some(file_defined(&**src, info, (f, &defined), &mut numbers)?));
        }
        let Some(untold) = untold(&pieces) else {
            return Ok(None);
        };
        for (info, f) in infos.iter().zip(pieces.iter_mut().flatten()) {
            f.file_shared(piece_owner(info), &numbers);
        }
        Ok(Some(Self {
            infos,
            len: t.len(),
            damage,
            stretches,
            pieces,
            in_order: true,
            from: WalkStart::Read(start_of(&t).map_err(read_err)?.map(Box::new)),
            pages: Arc::default(),
            is_tail: false,
            is_word_taken: held.is_some(),
            start: None,
            untold,
            whole: std::sync::OnceLock::new(),
            going: None,
        }))
    }

    /// Whether the record blocks of the pieces before the newest are left out ([self]).
    pub(crate) fn is_tail(&self) -> bool {
        self.is_tail
    }

    /// Whether the newest piece says that it holds every definition of the pieces before, whose own were left unread; false for
    /// another index than [a tail](Self::is_tail).
    pub(crate) fn is_word_taken(&self) -> bool {
        self.is_tail && self.is_word_taken
    }

    /// Whether it lists every block of the live log that a reader of `owner`'s tracks needs: where not, the reader takes
    /// the [whole](Self::whole) index.
    pub(crate) fn tells_log_of(&self, owner: OwnerId) -> bool {
        !self.untold.contains(&owner.0)
    }

    /// The index a reader of `owner`'s tracks takes of `file`, the file it is of.
    pub(crate) fn for_owner(self: &Arc<Self>, file: &Arc<PieceFile>, owner: OwnerId) -> Result<Arc<Self>, StoreError> {
        if self.tells_log_of(owner) {
            return Ok(Arc::clone(self));
        }
        self.whole(file)
    }

    /// The index with every block of the file `file` it is of: itself unless it [is a tail](Self::is_tail), else read when
    /// first asked for.
    pub(crate) fn whole(self: &Arc<Self>, file: &Arc<PieceFile>) -> Result<Arc<Self>, StoreError> {
        if !self.is_tail {
            return Ok(Arc::clone(self));
        }
        if let Some(whole) = self.whole.get() {
            return Ok(Arc::clone(whole));
        }
        let mut read = crate::files::away::whole(|| Self::read_whole(file))?;
        // a follow asks the index it is of, never this one
        read.from = WalkStart::LetGo;
        let whole = Arc::clone(self.whole.get_or_init(|| Arc::new(read)));
        super::count_again(self);
        Ok(whole)
    }

    /// Every definition in force at the end of the file's pieces, each once: those of the older pieces that the newest does
    /// not hold, then the newest's.
    pub(crate) fn held_definitions(&self) -> Vec<Arc<[u8]>> {
        let newest = self.pieces.last().and_then(Option::as_ref);
        let newest = newest
            .into_iter()
            .flat_map(|f| f.by_slot().into_iter().filter_map(|n| f.found.definitions.get(n).cloned()));
        self.older_definitions().into_iter().chain(newest).collect()
    }

    /// The definitions in force at the ends of the pieces before the newest that the newest doesn't hold, in their order.
    pub(crate) fn older_definitions(&self) -> Vec<Arc<[u8]>> {
        let Some((newest, older)) = self.pieces.split_last() else {
            return Vec::new();
        };
        let mut seen: BTreeSet<ItemHash> = newest.iter().flat_map(|f| f.found.hashes.iter().copied()).collect();
        let named = older.iter().flatten().flat_map(|f| f.found.hashes.iter().zip(f.found.definitions.iter()));
        named.filter(|(hash, _)| seen.insert(**hash)).map(|(_, item)| Arc::clone(item)).collect()
    }

    /// Whether the newest piece holds all but a few of the definitions the others name: an opening then looks few blocks up.
    pub(crate) fn names_most(&self) -> bool {
        self.older_definitions().len() <= crate::read::known::LOOKED_UP_MAX
    }

    /// Bytes of the definitions in force at the ends of the pieces, each once: about what a gather puts again.
    pub(crate) fn definition_bytes(&self) -> u64 {
        let named = self.pieces.iter().flatten().flat_map(|f| f.found.hashes.iter().zip(f.found.definitions.iter()));
        named.collect::<std::collections::BTreeMap<_, _>>().into_values().map(|d| d.len() as u64).sum()
    }

    /// The place of the first entry of the newest piece; None unless the index [is a tail](Self::is_tail).
    pub(crate) fn first_place(&self) -> Option<u64> {
        self.start.as_ref().map(|s| s.model.next_place())
    }

    /// Where an opening starts by such an index: the state before the newest piece's first entry; None for another index.
    pub(crate) fn tail_start(&self) -> Option<&Start> {
        self.start.as_ref()
    }

    /// Bytes of the file.
    pub(crate) fn len(&self) -> u64 {
        self.len
    }
}
