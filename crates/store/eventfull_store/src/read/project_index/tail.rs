//! A project file's index read from its newest piece, the record blocks of the pieces before it left unread (CORE-248).
//!
//! A cut carries the project's state as slots into the next piece, and a close that cuts puts every definition in force
//! there too ([gather](crate::project::gather)). An open then needs no entry of the pieces before, and no live log of a run
//! that the newest piece tells to have its items in chunks ([told_logs](crate::project::told_logs)); any other run that
//! logged is opened by the [whole](ProjectIndex::whole) index. What the index of an older piece still gives is where its chunks lie, and its
//! definitions by hash, taken from the newest piece.
//!
//! It stands only where the newest piece starts from whole slots in which every run is closed
//! ([tail_start](crate::project::tail_start)); elsewhere the whole file is read. A reader of what lies before, the
//! history or every entry, asks for the [whole](ProjectIndex::whole) index.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{BlockKind, ItemHash, OwnerId, PieceInfo, TapeReader};
use ww_tape_fs::FsError;

use super::{Filed, Numbers, ProjectIndex, WalkStart, Whose, file, in_order, index_ahead, start_of};
use crate::describe::Logged;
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

/// Closed piece `piece` of `t`, one before the newest: its chunks' pages and its definitions, its blocks of records set
/// aside unread. None where its index doesn't read, or lists what only a read of the whole file tells.
fn older_piece(t: &TapeReader<&PieceFile>, piece: usize, known: &mut KnownDefinitions) -> Result<Option<PieceFound>, StoreError> {
    let found = match chunk_list::older_entries(t, piece, known) {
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
    found.check = Arc::from([]);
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
        let Some(newest) = piece_found(&mut t, (last, 0), true, &ahead, (&mut known, &mut passed))? else {
            return Ok(None);
        };
        if !damage.is_empty() || !stretches.is_empty() {
            return Ok(None);
        }
        let mut found = Vec::with_capacity(last + 1);
        for piece in 0..last {
            let Some(f) = older_piece(&t, piece, &mut known)? else {
                return Ok(None);
            };
            // an index a scan stood in for: the whole index tells of it
            if !t.lost_stretches(piece).map_err(read_err)?.is_empty() {
                return Ok(None);
            }
            found.push(f);
        }
        found.push(newest);
        let infos = kept_pieces(&t)?;
        if !in_order(&infos) {
            return Ok(None);
        }
        let mut numbers = Numbers::default();
        let mut pieces = Vec::with_capacity(found.len());
        for (info, f) in infos.iter().zip(found) {
            pieces.push(Some(file(&**src, info, f, &mut numbers)?));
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
            start: None,
            untold,
            whole: std::sync::OnceLock::new(),
        }))
    }

    /// Whether the record blocks of the pieces before the newest are left out ([self]).
    pub(crate) fn is_tail(&self) -> bool {
        self.is_tail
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
        let newest = newest.into_iter().flat_map(|f| f.found.definitions.iter().cloned());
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
