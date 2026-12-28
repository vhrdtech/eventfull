//! The definitions a reader has read of a chain, by hash (TL-98). A closed piece's index names each definition slot's
//! newest record by its hash: a piece whose index names only definitions an earlier piece gave reads none of their
//! blocks again. An open checks only the blocks of state records holding a definition no earlier piece named, and of the
//! copies a slot has of it one after the other the last alone, by their hashes. Damage in another copy shows when a read
//! reaches the block, or in [ChainReader::verify_pieces].
//!
//! [ChainReader::verify_pieces]: super::ChainReader::verify_pieces

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{BlockKind, ByteSource, ItemHash, PieceInfo, ReadError, Slot, TapeReader};

use crate::describe::{Defined, tracks_defined};

/// A definition as read once: its item and the tracks it defines.
#[derive(Debug, Clone)]
pub(crate) struct Known {
    pub item: Arc<[u8]>,
    pub tracks: Arc<[Defined]>,
}

/// The definitions read of a chain's pieces, by hash.
#[derive(Debug, Clone, Default)]
pub(crate) struct KnownDefinitions(BTreeMap<ItemHash, Known>);

/// Definitions of a piece looked up one by one at most: past it one lookup of all of them reads fewer blocks.
pub(crate) const LOOKED_UP_MAX: usize = 64;

/// The definitions in force at a piece's end, as [KnownDefinitions::at_end] finds them.
#[derive(Debug, Default)]
pub(crate) struct PieceDefinitions {
    /// Each definition slot's newest record that reads, in slot order, with its hash
    pub items: Vec<(ItemHash, Known)>,
    /// Blocks of definitions that didn't read, offsets in the piece: an older record of their slots was taken
    pub lost: Vec<u64>,
    /// Whether the index leaves part of the piece uncovered, or the lookup ran out of its read budget
    pub partial: bool,
    /// The blocks of state records holding a definition no earlier piece named, of copies one after the other the last, or
    /// a record the index doesn't name, offsets in the piece, ascending: those whose damage an open checks
    pub check: Vec<u64>,
}

impl KnownDefinitions {
    /// Read the few definitions in force at the end of piece `piece` of `t` that no piece read before named, each by its
    /// hash, so that [Self::at_end] reads no other block of the piece. Nothing where they are many or one doesn't read:
    /// [Self::at_end] then looks all of them up.
    pub(crate) fn look_up_few<S: ByteSource + ?Sized>(
        &mut self,
        t: &TapeReader<&S>,
        piece: usize,
        entries: &[IndexEntry],
    ) -> Result<(), ReadError<S::Error>> {
        let states = entries.iter().filter(|e| e.kind == BlockKind::Records && e.track_id == STATE_TRACK_ID);
        let definitions = states.filter_map(IndexEntry::state).filter(|s| s.slot.is_definition());
        let newest: BTreeMap<Slot, ItemHash> = definitions.map(|s| (s.slot, s.hash)).collect();
        let missing: BTreeSet<ItemHash> = newest.into_values().filter(|h| !self.0.contains_key(h)).collect();
        if missing.len() > LOOKED_UP_MAX {
            return Ok(());
        }
        for hash in missing {
            let Some(found) = t.item_by_hash(piece, hash)?.item else {
                return Ok(());
            };
            let known = Known {
                tracks: tracks_defined(&found.item).into(),
                item: found.item.into(),
            };
            self.0.insert(hash, known);
        }
        Ok(())
    }

    /// The definitions in force at the end of piece `piece` of `t`, whose index entries `entries` holds in file
    /// order. Looked up by ww_tape ([TapeReader::definitions_at]) where a slot's newest record names a hash not read
    /// before; otherwise taken from those read, no block read. A lookup never fails on damage: what didn't read is
    /// listed, an older record taken.
    pub(crate) fn at_end<S: ByteSource + ?Sized>(
        &mut self,
        t: &TapeReader<&S>,
        piece: usize,
        entries: &[IndexEntry],
    ) -> Result<PieceDefinitions, ReadError<S::Error>> {
        let mut said: BTreeMap<Slot, (ItemHash, u64)> = BTreeMap::new();
        let mut check = Vec::new();
        for e in entries.iter().filter(|e| e.kind == BlockKind::Records && e.track_id == STATE_TRACK_ID) {
            match e.state() {
                Some(s) if !s.slot.is_definition() => {}
                Some(s) => {
                    // the same definition said again: its last copy is the one a lookup reads
                    if let Some((was, at)) = said.insert(s.slot, (s.hash, e.offset))
                        && was != s.hash
                        && !self.0.contains_key(&was)
                    {
                        check.push(at);
                    }
                }
                None => check.push(e.offset),
            }
        }
        let newest: BTreeMap<Slot, ItemHash> = said.iter().map(|(slot, (hash, _))| (*slot, *hash)).collect();
        check.extend(said.into_values().filter(|(hash, _)| !self.0.contains_key(hash)).map(|(_, at)| at));
        check.sort_unstable();
        check.dedup();
        if let Some(items) = newest.values().map(|h| Some((*h, self.0.get(h)?.clone()))).collect::<Option<Vec<_>>>() {
            let info = t.pieces().get(piece);
            return Ok(PieceDefinitions {
                items,
                lost: Vec::new(),
                partial: info.is_some_and(uncovered),
                check,
            });
        }
        let at = t.definitions_at(piece, u64::MAX)?;
        let items = at
            .items
            .into_values()
            .map(|s| {
                let known = self
                    .0
                    .entry(s.hash)
                    .or_insert_with(|| Known { tracks: tracks_defined(&s.item).into(), item: s.item.into() });
                (s.hash, known.clone())
            })
            .collect();
        Ok(PieceDefinitions {
            items,
            lost: at.lost.iter().map(|l| l.offset).collect(),
            partial: !at.uncovered.is_empty() || at.spent,
            check,
        })
    }
}

/// Whether the index of `p` leaves a stretch of it uncovered, as ww_tape's lookups report it: a gap a scan passed
/// over, or the place where the piece was cut.
fn uncovered(p: &PieceInfo) -> bool {
    p.cut.is_some() || p.gaps.iter().any(|(_, len)| *len > 0)
}
