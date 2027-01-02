//! Which cuts of a project file its copy keeps (CORE-208).
//!
//! A piece repeats every definition and slot in force where it starts. A project written in memory is cut every few
//! megabytes, and its file has all these pieces: a copy joins them, so it holds the definitions once (copies against
//! damage aside, `Copies` in [super::compact]). An old cut stays:
//! - where the copy's piece has the size at which the project's own options cut ([ProjectOptions::cut](super::ProjectOptions::cut)), what it
//!   carries taken into account,
//!   but for an age, which only a piece being written has;
//! - where the next old piece may not fit beside what the copy's piece lists ([IndexPolicy::state_entries_max]);
//! - where the two would list more blocks than wait for one checkpoint ([CHECKPOINT_ENTRIES_MAX]): the writer lists them all
//!   once more there, which can take more than the definitions a cut repeats;
//! - before the newest piece where an opening starts from it (CORE-248), a gathered one above all.
//!
//! The piece after such a cut carries what the old one held, no more: a project's writer lets go of the tracks of closed runs.
//!
//! Else the copy holds no checkpoint of its index: it shortens the scan after a crash, and a copy is closed before it takes the
//! file's place. Small pieces hold none either.
//!
//! A copy is cut nowhere else: only at an old cut are the project's slots known to be whole. Nothing else needs an old cut:
//! entries are told by their place and items by their number, both counted over the whole file; a label and a trim are of a
//! project in piece files, which is not copied so; a follower reads a file renamed over the old one from its start.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use ww_tape::index::CHECKPOINT_ENTRIES_MAX;
use ww_tape::{Block, CutPolicy, Definitions, IndexPolicy, Slot, TapeReader};

use super::ProjectOptions;
use super::compact::Source;
use super::gather::{in_blocks, units};
use crate::error::StoreError;
use crate::files::StoreFiles;
use crate::read::project_index::ProjectIndex;
use crate::read::read_err;
use crate::sources::{OpenFiles, PieceFile};

/// How the pieces of a copy are written.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PiecePolicy {
    pub index: IndexPolicy,
    /// When a piece is full, as the project's options say
    pub cut: CutPolicy,
}

impl PiecePolicy {
    pub(crate) fn of(options: &ProjectOptions) -> Self {
        Self { index: options.index, cut: options.file_cut() }
    }
}

/// What the copy's piece holds where an old cut comes.
pub(super) struct Piece {
    /// Bytes past its carry
    pub bytes: u64,
    /// Bytes of its carry, what the piece holds again of it included
    pub carry: u64,
    /// Bytes of [Self::bytes] that hold its carry again
    pub carried_again: u64,
    pub chunks: u64,
    /// The entries its index has, and those held back for it
    pub entries: Entries,
}

/// Index entries of a piece.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entries {
    /// Those of state records
    pub state: u64,
    /// All that no checkpoint lists yet; of an old piece all
    pub waiting: u64,
}

/// The cuts of a project file, as its copy asks for them.
#[derive(Debug)]
pub(super) struct OldCuts {
    file: Arc<PieceFile>,
    policy: PiecePolicy,
    /// Each old piece by its seq: its place among them, and what it lists
    pieces: BTreeMap<u64, (usize, Entries)>,
    /// Those that hold their layout more than once
    copied: BTreeSet<u64>,
    /// The newest piece, where an opening starts from it
    tail: Option<u64>,
    /// The piece not to copy, where the file ends with one
    after: Option<u64>,
    /// Where the last piece to copy ends
    bytes: u64,
}

/// Whether an opening of the project file at `from` of `files` starts from its newest piece.
pub(super) fn starts_at_newest(files: &Arc<dyn StoreFiles>, from: &Path) -> Result<bool, StoreError> {
    let file = OpenFiles::over(Arc::clone(files), NonZeroUsize::MIN).get(from)?;
    Ok(ProjectIndex::read_file(&file)?.is_tail())
}

impl OldCuts {
    /// Of the project file at `from` of `files`, but for the piece after those `source` tells when given. A piece whose index does not read is
    /// in none of the lists: its cut stays.
    pub(super) fn read(files: &Arc<dyn StoreFiles>, from: &Path, policy: PiecePolicy, source: Option<&Source>) -> Result<Self, StoreError> {
        let file = OpenFiles::over(Arc::clone(files), NonZeroUsize::MIN).get(from)?;
        let hold = file.hold();
        let t = TapeReader::open(&*file).map_err(read_err)?;
        let (mut pieces, mut copied) = (BTreeMap::new(), BTreeSet::new());
        let after = source.map(|s| s.after);
        let mut bytes = t.pieces().last().map_or(0, |p| p.end);
        for at in 0..t.pieces().len() {
            let head = t.head(at).ok().and_then(|h| h.head.as_ref());
            if let (Some((head, _)), Some(piece)) = (head, t.pieces().get(at))
                && is_past(after, head.ident.seq)
            {
                bytes = piece.start;
                break;
            }
            if let (Some((head, _)), Ok(listed)) = (head, t.entries(at)) {
                let state = listed.iter().filter(|e| e.state().is_some()).count() as u64;
                let layouts = listed.iter().filter_map(ww_tape::index::IndexEntry::state).filter(|s| s.slot == Slot::Layout);
                if layouts.count() > 1 {
                    copied.insert(head.ident.seq);
                }
                pieces.insert(head.ident.seq, (at, Entries { state, waiting: listed.len() as u64 }));
            }
        }
        let newest = pieces.last_key_value().map(|(seq, _)| *seq);
        let is_tail = match source {
            Some(source) => newest == Some(source.newest) && source.is_tail,
            None => newest.is_some() && ProjectIndex::read_file(&file)?.is_tail(),
        };
        drop(t);
        drop(hold);
        let tail = newest.filter(|_| is_tail);
        Ok(Self { file, policy, pieces, copied, tail, after, bytes })
    }

    /// Whether the piece `seq` is past the last one to copy.
    pub(super) fn is_past(&self, seq: Option<u64>) -> bool {
        seq.is_some_and(|seq| is_past(self.after, seq))
    }

    /// The bytes of the file up to the end of the last piece to copy.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The seq of the oldest piece.
    pub(super) fn first(&self) -> Option<u64> {
        self.pieces.first_key_value().map(|(seq, _)| *seq)
    }

    /// Whether the writer of the old piece `seq` made copies of its layout.
    pub(super) fn has_copies(&self, seq: Option<u64>) -> bool {
        seq.is_some_and(|seq| self.copied.contains(&seq))
    }

    /// Whether an opening starts from the old piece `seq`.
    pub(super) fn is_tail(&self, seq: u64) -> bool {
        self.tail == Some(seq)
    }

    /// Whether the copy, its piece holding `piece`, is cut where the old piece `seq` starts; None for one not known.
    pub(super) fn keeps(&self, seq: Option<u64>, piece: &Piece) -> bool {
        let Some((seq, next)) = seq.and_then(|seq| Some((seq, self.pieces.get(&seq)?.1))) else {
            return true;
        };
        let PiecePolicy { index, cut } = self.policy;
        let is_full = |max: u64, held: u64| max > 0 && held >= max;
        let new = piece.bytes.saturating_sub(piece.carried_again);
        self.is_tail(seq)
            || (is_full(cut.bytes.get(), piece.bytes) && new >= piece.carry.saturating_mul(cut.carry_multiple.into()))
            || is_full(cut.chunks.get(), piece.chunks)
            || piece.entries.state.saturating_add(next.state) > index.state_entries_max.get()
            || piece.entries.waiting.saturating_add(next.waiting) >= CHECKPOINT_ENTRIES_MAX as u64
    }
}

impl OldCuts {
    /// The definitions of `held`, all the copy holds where the old piece `seq` starts, that this piece holds too; None where
    /// they can't be told, and all are to be carried.
    pub(super) fn carried(&self, seq: Option<u64>, held: &Definitions) -> Result<Option<Definitions>, StoreError> {
        let Some((at, _)) = seq.and_then(|seq| self.pieces.get(&seq)) else {
            return Ok(None);
        };
        let t = TapeReader::open(&*self.file).map_err(read_err)?;
        let old = t.definitions_at(*at, u64::MAX).map_err(read_err)?;
        if !old.is_whole() {
            return Ok(None);
        }
        let both = old.items.keys().filter_map(|slot| Some((*slot, held.get(slot)?.to_vec()))).collect();
        let mut carried = Definitions::new();
        let mut blocks = in_blocks(units(both)).into_iter();
        let stand = blocks.all(|b| carried.take_items(b.iter().map(Vec::as_slice)).is_ok());
        Ok(stand.then_some(carried))
    }
}

/// Whether piece `seq` comes after those to copy: it is piece `after`, when given, or a later one.
fn is_past(after: Option<u64>, seq: u64) -> bool {
    after.is_some_and(|after| seq >= after)
}

/// The seq of the piece that starts with the head `block`; None where it does not read.
pub(super) fn seq_of(block: &Block<'_>) -> Option<u64> {
    ww_tape::piece::PieceHeadBlock::read(block).ok().map(|h| h.head().ident.seq)
}
