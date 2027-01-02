//! The definitions a reader has read of a chain, by hash (TL-98). A closed piece's index names each definition slot's
//! newest record by its hash: a piece whose index names only definitions an earlier piece gave reads none of their
//! blocks again. An open checks only the blocks of state records holding a definition no earlier piece named, and of the
//! copies a slot has of it one after the other the first alone, by their hashes: it lies beside the piece's head, which the
//! open reads anyway, the later ones lie among the data. Where the first doesn't read, the next equal one is taken. Damage
//! in another copy shows when a read reaches the block, or in [ChainReader::verify_pieces].
//!
//! A piece that a gather made holds no data, and a follower starts after it with the last copies: an open that starts there
//! takes the last copy of each ([KnownDefinitions::by_last]), so that one is read and not two.
//!
//! [ChainReader::verify_pieces]: super::ChainReader::verify_pieces

use std::collections::BTreeMap;
use std::sync::Arc;

use shrink_wrap::DeserializeShrinkWrap;
use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::reader::StateItem;
use ww_tape::{BlockKind, ByteSource, ItemHash, PieceInfo, ReadError, RecordTrack, Slot, TapeReader};

use crate::describe::{Defined, tracks_defined};

/// A definition as read once: its item and the tracks it defines.
#[derive(Debug, Clone)]
pub(crate) struct Known {
    pub item: Arc<[u8]>,
    pub tracks: Arc<[Defined]>,
}

/// The definitions read of a chain's pieces, by hash.
#[derive(Debug, Clone, Default)]
pub(crate) struct KnownDefinitions {
    known: BTreeMap<ItemHash, Known>,
    /// Whether the last of equal copies is read, not the first
    by_last: bool,
}

/// Definitions of a piece whose first record doesn't read looked up one by one at most: past it one lookup of all of them
/// reads fewer blocks.
pub(crate) const LOOKED_UP_MAX: usize = 64;

/// The newest record of a definition slot with the equal ones right before it.
#[derive(Debug)]
struct Equal {
    hash: ItemHash,
    /// Where their blocks start in the piece, the first said first
    at: Vec<u64>,
}

impl Equal {
    /// Where the copy to read lies: the last, or the first.
    fn read_at(&self, by_last: bool) -> Option<u64> {
        if by_last { self.at.last() } else { self.at.first() }.copied()
    }
}

/// What [look_up] found of one slot.
#[derive(Debug, Default)]
struct Found {
    item: Option<StateItem>,
    /// Blocks that didn't read, offsets in the piece
    lost: Vec<u64>,
    is_spent: bool,
}

/// The first record of `equal` in `slot` that reads in piece `piece` of `t`, `by_last` the last one; where none does, the
/// newest one before them.
fn look_up<S: ByteSource + ?Sized>(
    t: &TapeReader<&S>,
    piece: usize,
    (slot, equal): (Slot, &Equal),
    by_last: bool,
) -> Result<Found, ReadError<S::Error>> {
    let mut out = Found::default();
    // the newest before the end of them all is the last one that reads
    let copies = if by_last { equal.at.len().saturating_sub(1).. } else { 0.. };
    for at in equal.at.get(copies).unwrap_or_default() {
        // the newest record whose block starts before the next byte: this one, else one before it
        let found = t.state_at(piece, slot, at.saturating_add(1))?;
        out.lost.extend(found.lost.iter().map(|l| l.offset));
        out.is_spent |= found.spent;
        let is_equal = found.item.as_ref().is_some_and(|i| i.hash == equal.hash);
        if is_equal || out.item.is_none() {
            out.item = found.item;
        }
        if is_equal || out.is_spent {
            break;
        }
    }
    out.lost.sort_unstable();
    out.lost.dedup();
    Ok(out)
}

/// The definitions in force at a piece's end, as [KnownDefinitions::at_end] finds them.
#[derive(Debug, Default)]
pub(crate) struct PieceDefinitions {
    /// Each definition slot's newest record that reads, in slot order, with its hash
    pub items: Vec<(ItemHash, Known)>,
    /// Blocks of definitions that didn't read, offsets in the piece: an older record of their slots was taken
    pub lost: Vec<u64>,
    /// Whether the index leaves part of the piece uncovered, or the lookup ran out of its read budget
    pub partial: bool,
    /// The blocks of state records holding a definition no earlier piece named, of copies one after the other the first, or
    /// a record the index doesn't name, offsets in the piece, ascending: those whose damage an open checks
    pub check: Vec<u64>,
}

impl KnownDefinitions {
    /// About how many bytes the definitions take: those of a project file are shared with its index, and counted here too.
    pub(crate) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_map_with(&self.known, |k| k.item.len() + size_of_val(&*k.tracks))
    }

    /// None read yet, the last of equal copies to be taken.
    pub(crate) fn by_last() -> Self {
        Self { by_last: true, ..Self::default() }
    }

    /// Read the first record of each definition of `said` not known yet in piece `piece` of `t`, whose index entries
    /// `entries` holds: each block once, none that starts within the one before. One that doesn't read, a definition its
    /// block doesn't hold as the index says and one of a group of puts said once, in force with the whole group alone, stay
    /// unknown. A copy of one is made once its group is whole, so it is in force. [Self::by_last] reads the last record of each.
    fn read_first<S: ByteSource + ?Sized>(
        &mut self,
        t: &TapeReader<&S>,
        piece: usize,
        entries: &[IndexEntry],
        said: &BTreeMap<Slot, Equal>,
    ) -> Result<(), ReadError<S::Error>> {
        // by block: each hash wanted of it, with whether it is said again
        let mut wanted: BTreeMap<u64, BTreeMap<ItemHash, bool>> = BTreeMap::new();
        for equal in said.values().filter(|e| !self.known.contains_key(&e.hash)) {
            if let Some(at) = equal.read_at(self.by_last) {
                *wanted.entry(at).or_default().entry(equal.hash).or_default() |= equal.at.len() > 1;
            }
        }
        let (mut buf, mut body, mut read_to) = (Vec::new(), Vec::new(), 0);
        for e in entries.iter().filter(|e| e.kind == BlockKind::Records && e.track_id == STATE_TRACK_ID) {
            if e.offset < read_to {
                continue;
            }
            let Some(hashes) = wanted.remove(&e.offset) else { continue };
            read_to = e.offset.saturating_add(u64::from(e.len));
            let block = match t.read_block(piece, e, &mut buf) {
                Ok(block) => block,
                Err(ReadError::Source(e)) => return Err(ReadError::Source(e)),
                Err(_) => continue,
            };
            let is_group = block.flags & ww_tape::FLAG_GROUP != 0;
            let Ok(plain) = block.decode(&mut body) else { continue };
            for record in plain.records().map_while(Result::ok).filter(|r| r.track == RecordTrack::Definitions) {
                let hash = ItemHash::of(record.item);
                if hashes.get(&hash).is_some_and(|is_copied| *is_copied || !is_group) {
                    self.know(hash, record.item);
                }
            }
        }
        Ok(())
    }

    /// The definition `item` of hash `hash`, known from here on.
    fn know(&mut self, hash: ItemHash, item: &[u8]) -> Known {
        let known = self
            .known
            .entry(hash)
            .or_insert_with(|| Known { tracks: tracks_defined(item).into(), item: item.into() });
        known.clone()
    }

    /// The definitions in force at the end of piece `piece` of `t`, whose index entries `entries` holds in file
    /// order. Looked up by ww_tape where a slot's newest record names a hash not read before; otherwise taken from
    /// those read, no block read. A lookup never fails on damage: what didn't read is listed, an equal record taken, else
    /// an older one.
    pub(crate) fn at_end<S: ByteSource + ?Sized>(
        &mut self,
        t: &TapeReader<&S>,
        piece: usize,
        entries: &[IndexEntry],
    ) -> Result<PieceDefinitions, ReadError<S::Error>> {
        let mut said: BTreeMap<Slot, Equal> = BTreeMap::new();
        let mut check = Vec::new();
        for e in entries.iter().filter(|e| e.kind == BlockKind::Records && e.track_id == STATE_TRACK_ID) {
            match e.state() {
                Some(s) if !s.slot.is_definition() => {}
                Some(s) => {
                    let replaced = said.get(&s.slot).filter(|old| old.hash != s.hash).and_then(|old| old.at.last().copied());
                    let is_copy = say(&mut said, s.slot, s.hash, e.offset);
                    if self.by_last {
                        check.extend(replaced);
                    } else if !is_copy && !self.known.contains_key(&s.hash) {
                        check.push(e.offset);
                    }
                }
                None => check.push(e.offset),
            }
        }
        if self.by_last {
            let unknown = said.values().filter(|e| !self.known.contains_key(&e.hash));
            check.extend(unknown.filter_map(|e| e.read_at(true)));
        }
        check.sort_unstable();
        check.dedup();
        if let Some(producer) = said.get(&Slot::Producer).filter(|e| !self.known.contains_key(&e.hash)) {
            // refuses a producer of a wire line not read here, before anything of the piece is taken
            if self.by_last {
                check_wire_line(t, piece)?;
            } else {
                let to = producer.at.first().map_or(0, |at| at.saturating_add(1));
                t.definitions_at(piece, to)?;
            }
        }
        self.read_first(t, piece, entries, &said)?;
        let mut out = PieceDefinitions {
            partial: t.pieces().get(piece).is_some_and(uncovered) || has_blank_end(t, piece)?,
            check,
            ..PieceDefinitions::default()
        };
        if said.values().filter(|e| !self.known.contains_key(&e.hash)).count() > LOOKED_UP_MAX {
            let all = t.definitions_at(piece, u64::MAX)?;
            out.items = all.items.into_values().map(|s| (s.hash, self.know(s.hash, &s.item))).collect();
            out.lost = all.lost.iter().map(|l| l.offset).collect();
            out.partial |= !all.uncovered.is_empty() || all.spent;
            return Ok(out);
        }
        for (slot, equal) in said {
            if let Some(known) = self.known.get(&equal.hash) {
                out.items.push((equal.hash, known.clone()));
                continue;
            }
            let found = look_up(t, piece, (slot, &equal), self.by_last)?;
            out.lost.extend(found.lost);
            out.partial |= found.is_spent;
            out.items.extend(found.item.map(|s| (s.hash, self.know(s.hash, &s.item))));
        }
        out.lost.sort_unstable();
        out.lost.dedup();
        Ok(out)
    }
}

/// Note in `said` that `slot` is said at `at` to be the definition `hash`: whether that is a copy of the one said right before.
fn say(said: &mut BTreeMap<Slot, Equal>, slot: Slot, hash: ItemHash, at: u64) -> bool {
    match said.get_mut(&slot) {
        Some(equal) if equal.hash == hash => {
            equal.at.push(at);
            true
        }
        _ => {
            said.insert(slot, Equal { hash, at: vec![at] });
            false
        }
    }
}

/// Refuse piece `piece` of `t` where its newest producer that reads states a wire line not read here, as
/// [TapeReader::definitions_at] does: that one also walks the definitions the piece carries, which a read of the last copies
/// leaves alone.
fn check_wire_line<S: ByteSource + ?Sized>(t: &TapeReader<&S>, piece: usize) -> Result<(), ReadError<S::Error>> {
    let newest = t.state_at(piece, Slot::Producer, u64::MAX)?;
    let Some(Ok(ww_tape::Describe::Producer(p))) =
        newest.item.as_ref().map(|i| <ww_tape::Describe as DeserializeShrinkWrap>::from_ww_bytes(&i.item))
    else {
        return Ok(());
    };
    p.check_line().map_err(|error| ReadError::WireLine { piece, error: Box::new(error) })
}

/// Whether blank bytes follow piece `piece` of `t`, up to the next piece or the file's end: no writer reserves room, so
/// records written there never reached the disk, or were lost with a sector. A resume cuts zeros off. While a file grows
/// its new length may show before its new bytes: once the first is there, a writer is at work and nothing is lost.
fn has_blank_end<S: ByteSource + ?Sized>(t: &TapeReader<&S>, piece: usize) -> Result<bool, ReadError<S::Error>> {
    let Some(p) = t.pieces().get(piece) else { return Ok(false) };
    if let Some(next) = t.pieces().get(piece.saturating_add(1)) {
        return Ok(p.end < next.start);
    }
    if p.end >= t.source().size().map_err(ReadError::Source)? {
        return Ok(false);
    }
    let mut first = [0; 1];
    t.source().read_at(p.end, &mut first).map_err(ReadError::Source)?;
    Ok(first == [0x00] || first == [0xff])
}

/// Whether the index of `p` leaves a stretch of it uncovered, as ww_tape's lookups report it: a gap a scan passed
/// over, one looked at neither by a damaged index nor without it, or the place where the piece was cut.
fn uncovered(p: &PieceInfo) -> bool {
    let lost = p.index_loss().map_or(&[][..], |loss| &loss.gaps);
    p.cut.is_some() || p.gaps.iter().chain(lost).any(|(_, len)| *len > 0)
}
