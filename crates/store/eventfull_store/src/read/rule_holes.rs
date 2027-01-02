//! What a keep rule let go of in the files of a run (CORE-277): a chain in memory shows such holes by its pieces, one in files
//! has them from the project's entries.
//!
//! An entry wins over the bytes: what it names is never read again, though a stop left its file. In a folder of piece files a
//! piece that is missing is let go of where an entry or the chain itself names it, and lost else.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{DroppedSpan, RunState, TrackId};
use ww_tape::piece::ChainLink;
use ww_tape_summary::LEVEL_MAX;

use super::held::Held;
use super::{ChainReader, ChunkRef, Damage, RunReader};
use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::sources::PieceSources;

/// The holes of the tracks of a chain in files, by track.
#[derive(Debug, Clone, Default)]
pub(super) struct RuleHoles(BTreeMap<TrackId, RuleHole>);

#[derive(Debug, Clone, Default)]
struct RuleHole {
    told: Told,
    /// What is not there and no chunk held reaches into: what the entries tell, and what pieces that are missing held
    gone: Gone,
    /// What of it neither an entry nor the chain names, and the first piece missing there
    lost: Vec<(usize, (u64, u64))>,
    /// The pieces whose every chunk is in a hole
    pieces: BTreeSet<usize>,
    /// Past the last piece looked through for chunks that are in a hole, and how many there were; None before the first look
    looked_to: Option<(usize, usize)>,
}

/// The holes of a track as the entries say.
#[derive(Debug, Clone, Default, PartialEq)]
struct Told {
    /// In order of item number
    spans: Vec<DroppedSpan>,
    items: Gone,
    /// No entry comes any more: the run is closed
    is_all: bool,
    /// What is missing may be in the memory of the process that writes the track, or was until it stopped: no one lost it yet
    in_memory: bool,
}

impl Told {
    fn new(spans: Vec<DroppedSpan>, (is_all, in_memory): (bool, bool)) -> Self {
        let items = spans.iter().map(|s| (s.first, s.end)).collect();
        Self { spans, items, is_all, in_memory }
    }

    /// Whether `chunk` lies in a hole. One of a bank in which no signal changed has no item: the ticks tell.
    fn has(&self, chunk: &ChunkRef) -> bool {
        let items = (chunk.first_item, chunk.end_item());
        if items.0 < items.1 {
            return self.items.left_of(items).is_empty();
        }
        let from = self.spans.partition_point(|s| s.end < items.0);
        let near = self.spans.iter().skip(from).take_while(|s| s.first <= items.0);
        // the chunk's end is the tick it is known to, which it says nothing of
        let last = crate::kinds::last_said(ww_tape::BlockKind::Levels, chunk.last_tick, chunk.latest_end);
        near.map(|s| s.span).any(|s| s.start().0 <= chunk.first_tick && last < s.end().0)
    }
}

impl RuleHoles {
    /// The items of `track` that are gone; None for a track that no entry was looked at for.
    pub(super) fn of(&self, track: TrackId) -> Option<Gone> {
        self.0.get(&track).map(|h| h.gone.clone())
    }

    fn set(&mut self, track: TrackId, told: Told) {
        let hole = self.0.entry(track).or_default();
        if hole.looked_to.is_none() || hole.told != told {
            let pieces = std::mem::take(&mut hole.pieces);
            *hole = RuleHole { gone: told.items.clone(), told, pieces, ..RuleHole::default() };
        }
    }

    /// Of the items of `track` those that missing pieces held, and no one let go of.
    pub(super) fn lost_of(&self, track: TrackId) -> Gone {
        self.0.get(&track).into_iter().flat_map(|h| &h.lost).map(|(_, items)| *items).collect()
    }

    /// The items that pieces held which are missing, and no one let go of.
    pub(super) fn lost(&self) -> impl Iterator<Item = Damage> + '_ {
        let of = |(piece, (first, end)): &(usize, (u64, u64))| Damage::new(*piece, 0, 0).with_ordinals(*first, *end);
        self.0.values().flat_map(move |h| h.lost.iter().map(of))
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// Leave out the chunks that lie in a hole, whose bytes a stop between an entry and its drop left in the files: they are
    /// never read again. Whether a track lost any.
    fn leave_out_gone(&mut self) -> Result<bool, StoreError> {
        let pieces = (self.pieces.end(), self.pieces.len());
        let due: Vec<(TrackId, Told)> = self
            .rule_holes
            .0
            .iter()
            .filter(|(_, h)| h.looked_to != Some(pieces))
            .map(|(t, h)| (*t, h.told.clone()))
            .collect();
        let mut any = false;
        for (track, told) in due {
            let missing = self.missing_items(track);
            let mut reaching = Vec::new();
            // a chunk of a bank may hold no item, which no item number reaches
            if self.is_bank(track) && !told.spans.is_empty() {
                reaching.extend(self.chunks(track)?.iter().copied());
            } else {
                for (first, end) in told.items.ranges() {
                    reaching.extend(self.chunks_in(track, first..end)?);
                }
            }
            let (gone, stays): (Vec<ChunkRef>, Vec<ChunkRef>) = reaching.into_iter().partition(|c| told.has(c));
            if !gone.is_empty() {
                self.keep_chunks(track, &|c| told.has(c))?;
                any = true;
            }
            let held: BTreeSet<usize> = self.chunks_of_pieces(track, &gone)?;
            // a hole ends where a chunk does: one that says otherwise hides no item of a chunk that stays
            let stays: Gone = stays.iter().map(|c| (c.first_item, c.end_item())).collect();
            let front = self.dropped_end(track).map_or(0, |(end, _)| end);
            let said: Gone = told.items.ranges().flat_map(|range| stays.left_of(range)).collect();
            let hole = self.rule_holes.0.entry(track).or_default();
            // what the first piece held goes on from says what is before it
            hole.gone = said.with(missing.iter().map(|m| m.items)).behind(front);
            hole.lost = missing
                .iter()
                .filter(|m| !told.in_memory && !m.is_named && (m.is_closed || told.is_all))
                .flat_map(|m| told.items.left_of(m.items).into_iter().map(|items| (m.piece, items)))
                .collect();
            let gone: BTreeSet<usize> = gone.iter().map(|c| c.piece).collect();
            hole.pieces.extend(gone.difference(&held));
            hole.looked_to = Some(pieces);
            // what was made with the holes of before
            self.directories.get_mut().expect("no panic holds the directories").remove(&track);
            self.chunks_changed(track);
        }
        Ok(any)
    }

    /// Of the pieces that `gone` lay in, those that hold a chunk of `track` still.
    fn chunks_of_pieces(&self, track: TrackId, gone: &[ChunkRef]) -> Result<BTreeSet<usize>, StoreError> {
        if gone.is_empty() {
            return Ok(BTreeSet::new());
        }
        Ok(self.chunks(track)?.iter().map(|c| c.piece).collect())
    }

    /// The items of `track` that pieces missing here held, where each source is a piece known by its number: those before the
    /// first piece held, and those between two.
    fn missing_items(&self, track: TrackId) -> Vec<Missing> {
        if !self.sources.numbers_pieces() {
            return Vec::new();
        }
        let front = self.dropped_end(track).map(|(end, _)| Missing {
            piece: self.pieces.first().saturating_sub(1),
            items: (0, end),
            is_named: false,
            is_closed: false,
        });
        let between = self.gaps_between(track).map(|(at, after, items)| Missing {
            piece: after + 1,
            items,
            is_named: matches!(self.report.links.get(at), Some(ChainLink::Removed { .. })),
            is_closed: true,
        });
        front.into_iter().chain(between).filter(|m| m.items.0 < m.items.1).collect()
    }

    /// The pieces of `track` whose every chunk a keep rule let go of, by number: a stop left their files.
    pub(crate) fn pieces_let_go(&self, track: TrackId) -> Vec<u64> {
        let pieces = self.rule_holes.0.get(&track).map(|h| &h.pieces);
        pieces.into_iter().flatten().map(|p| *p as u64).collect()
    }

    /// List the chunks of `track` that `is_gone` is false of and the summary blocks over those alone, in place of its index pages.
    fn keep_chunks(&mut self, track: TrackId, is_gone: &impl Fn(&ChunkRef) -> bool) -> Result<(), StoreError> {
        let all = self.chunks(track)?.to_vec();
        let (gone, held): (Vec<ChunkRef>, Vec<ChunkRef>) = all.into_iter().partition(is_gone);
        let over: Gone = gone.iter().map(|c| (c.first_item, c.end_item())).collect();
        let is_over_held = |c: &&ChunkRef| over.part_of((c.first_item, c.end_item())).next().is_none();
        let mut levels = Vec::new();
        for level in 0..=LEVEL_MAX {
            let blocks: Vec<ChunkRef> = self.summary_refs(track, level)?.iter().filter(is_over_held).copied().collect();
            levels.push(((track.0, level), blocks));
        }
        self.paged.remove(&track.0);
        self.chunks.insert(track.0, Held::from(held));
        for (key, blocks) in levels {
            self.summaries.remove(&key);
            if !blocks.is_empty() {
                self.summaries.insert(key, Held::from(blocks));
            }
        }
        self.timelines.get_mut().expect("no panic holds the timelines").remove(&track);
        Ok(())
    }
}

/// Items whose pieces are missing.
struct Missing {
    /// The number of one of those pieces
    piece: usize,
    items: (u64, u64),
    /// The chain names the pieces as removed
    is_named: bool,
    /// The chain is written past them: who let go of them has said so
    is_closed: bool,
}

impl RunReader {
    /// Take what the project's entries say that keep rules let go of, for the chains in files.
    pub(crate) fn set_rule_holes(&mut self, state: &RunState) {
        let is_all = state.is_closed();
        let in_memory = |track: &TrackId| !is_all && state.keep.in_memory.contains_key(track);
        for (track, holes) in &state.keep.holes {
            let chain = self.streams.get_mut(track).unwrap_or(&mut self.events);
            if !chain.sources.in_memory() {
                chain
                    .rule_holes
                    .set(*track, Told::new(holes.iter().map(|h| h.gone).collect(), (is_all, in_memory(track))));
            }
        }
        // a folder's pieces may be missing where no entry says why
        let folders = self
            .streams
            .iter_mut()
            .filter(|(t, c)| c.sources.numbers_pieces() && !state.keep.holes.contains_key(t));
        for (track, chain) in folders {
            chain.rule_holes.set(*track, Told::new(Vec::new(), (is_all, in_memory(track))));
        }
    }

    /// Leave out what the files still hold of the holes given with [Self::set_gaps]: after it, as it may read index pages.
    /// Whether anything was.
    ///
    /// # Errors
    ///
    /// An index page's source fails.
    pub(crate) fn leave_out_gone(&mut self) -> Result<bool, StoreError> {
        let mut any = self.events.leave_out_gone()?;
        for chain in self.streams.values_mut() {
            any |= chain.leave_out_gone()?;
        }
        Ok(any)
    }
}
