//! The holes that keep rules (CORE-277) left in one track, found by item number and by tick.

use std::collections::BTreeMap;
use std::vec::Vec;

use eventfull_time::{Tick, TickSpan};

use crate::keep::{HOLES_MAX, HoleOwned};
use crate::keep_state::join;

/// Holes in one [Block] at most.
const BLOCK_HOLES_MAX: usize = 256;

/// What is gone of one track by its keep rules.
///
/// Holes are in order and apart by their item numbers. Their ticks need not be: late items get later numbers at earlier
/// ticks, so holes of such a track lie in any order of tick and over each other.
#[derive(Clone, Default)]
pub struct Holes {
    /// By the number of its first item
    by_first: BTreeMap<u64, HoleOwned>,
    /// The same holes by tick, made from [Self::by_first]
    by_tick: ByTick,
}

impl Holes {
    /// How many there are.
    pub fn len(&self) -> usize {
        self.by_first.len()
    }

    /// Whether nothing of the track is gone.
    pub fn is_empty(&self) -> bool {
        self.by_first.is_empty()
    }

    /// All of them, in order of item number.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &HoleOwned> + '_ {
        self.by_first.values()
    }

    /// The one whose first item is number `first`.
    pub fn get(&self, first: u64) -> Option<&HoleOwned> {
        self.by_first.get(&first)
    }

    /// The one with the highest item numbers.
    pub fn last(&self) -> Option<&HoleOwned> {
        self.by_first.last_key_value().map(|(_, h)| h)
    }

    /// The one that item `number` lies in.
    pub fn at_item(&self, number: u64) -> Option<&HoleOwned> {
        let (_, hole) = self.by_first.range(..=number).next_back()?;
        (number < hole.gone.end).then_some(hole)
    }

    /// The one that answers for `tick`. Of several over it that is the one that starts last, and of those that start
    /// together the one with the highest item numbers.
    pub fn at_tick(&self, tick: Tick) -> Option<&HoleOwned> {
        self.by_tick.covering(tick).and_then(|first| self.get(first))
    }

    /// Those that overlap `range` ([TickSpan::overlaps]), in order of their first tick.
    pub fn over(&self, range: TickSpan) -> impl Iterator<Item = &HoleOwned> + '_ {
        self.by_tick.over(range).filter_map(|first| self.get(first))
    }

    /// The ticks of `range` that lie in a hole, in order, those that touch joined.
    pub fn ticks_in(&self, range: TickSpan) -> Vec<TickSpan> {
        joined(self.over(range).filter_map(|h| range.intersect(h.gone.span)))
    }

    /// Whether every tick of `span` lies in a hole. A hole that is an instant covers nothing: an item still there starts at
    /// its tick too.
    pub(crate) fn covers(&self, span: TickSpan) -> bool {
        if span.is_instant() {
            return self.over(span).any(|h| !h.gone.span.is_instant());
        }
        self.ticks_in(span) == [span]
    }

    /// Whether no hole has an item numbered `first` up to `end`.
    pub(crate) fn is_free(&self, first: u64, end: u64) -> bool {
        let before = self.by_first.range(..end).next_back();
        before.is_none_or(|(_, h)| h.gone.end <= first)
    }

    /// Add `new`, joined to those it touches; the first numbers of the holes that changed or went.
    pub(crate) fn add(&mut self, mut new: HoleOwned) -> Vec<u64> {
        let mut changed = Vec::new();
        let before = self.by_first.range(..new.gone.first).next_back();
        let before = before.filter(|(_, h)| h.gone.end == new.gone.first);
        let after = self.by_first.get_key_value(&new.gone.end);
        let near: Vec<u64> = before.into_iter().chain(after).map(|(first, _)| *first).collect();
        for first in near {
            let many = self.len() >= HOLES_MAX;
            let Some(near) = self.by_first.get(&first) else { continue };
            let Some(joined) = join(near, &new, many) else { continue };
            self.by_tick.remove(near.gone.span, first);
            self.by_first.remove(&first);
            changed.push(first);
            new = joined;
        }
        changed.push(new.gone.first);
        self.put(new);
        changed
    }

    /// Take `hole` as it is, joined to none; its first number must be free.
    pub(crate) fn put(&mut self, hole: HoleOwned) {
        self.by_tick.insert(hole.gone.span, hole.gone.first);
        self.by_first.insert(hole.gone.first, hole);
    }
}

/// The search by tick follows from the holes, and its blocks from the order they came in.
impl PartialEq for Holes {
    fn eq(&self, other: &Self) -> bool {
        self.by_first == other.by_first
    }
}

impl Eq for Holes {}

impl core::fmt::Debug for Holes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_map().entries(&self.by_first).finish()
    }
}

/// `spans`, in order of start, with those that touch or overlap as one. An instant at the end of another stays apart: the end
/// of a span is not in it.
pub(crate) fn joined(spans: impl IntoIterator<Item = TickSpan>) -> Vec<TickSpan> {
    let mut joined: Vec<TickSpan> = Vec::new();
    for s in spans {
        // the span that starts with an instant has its tick, and may touch the one before
        joined.pop_if(|last| last.is_instant() && last.start() == s.start());
        match joined.last_mut() {
            Some(last) if s.start() < last.end() || (s.start() == last.end() && !s.is_instant()) => *last = last.hull(s),
            _ => joined.push(s),
        }
    }
    joined
}

/// The ticks of one hole, and the number of its first item.
#[derive(Clone, Copy)]
struct HoleTicks {
    span: TickSpan,
    first: u64,
}

impl HoleTicks {
    fn key(&self) -> (Tick, u64) {
        (self.span.start(), self.first)
    }
}

/// Some holes that follow each other by start.
#[derive(Clone)]
struct Block {
    /// Never empty, in order of [HoleTicks::key]
    holes: Vec<HoleTicks>,
    /// The greatest end among them: a search passes over the block by it
    end_max: Tick,
}

impl Block {
    fn new(holes: Vec<HoleTicks>) -> Self {
        let end_max = holes.iter().map(|h| h.span.end()).max().unwrap_or(Tick(i64::MIN));
        Self { holes, end_max }
    }

    fn start(&self) -> (Tick, u64) {
        self.holes.first().map_or((Tick(i64::MIN), 0), HoleTicks::key)
    }
}

/// Holes in order of start, in blocks of at most [BLOCK_HOLES_MAX]: a search reads the bounds of the blocks and the holes
/// of the few that can have a match, a change moves the holes of one block.
#[derive(Clone, Default)]
struct ByTick {
    blocks: Vec<Block>,
}

impl ByTick {
    /// The place of the block that `key` belongs in; 0 without a block.
    fn block_of(&self, key: (Tick, u64)) -> usize {
        self.blocks.partition_point(|b| b.start() <= key).saturating_sub(1)
    }

    fn insert(&mut self, span: TickSpan, first: u64) {
        let new = HoleTicks { span, first };
        let place = self.block_of(new.key());
        let Some(block) = self.blocks.get_mut(place) else {
            self.blocks.push(Block::new(vec![new]));
            return;
        };
        let at = block.holes.partition_point(|h| h.key() < new.key());
        block.holes.insert(at, new);
        block.end_max = block.end_max.max(span.end());
        if block.holes.len() > BLOCK_HOLES_MAX {
            // a run drops its oldest first, so most holes come at the end: the block before stays nearly full
            let keep = if at + 1 == block.holes.len() {
                BLOCK_HOLES_MAX
            } else {
                BLOCK_HOLES_MAX / 2
            };
            let rest = block.holes.split_off(keep);
            *block = Block::new(std::mem::take(&mut block.holes));
            self.blocks.insert(place + 1, Block::new(rest));
        }
    }

    fn remove(&mut self, span: TickSpan, first: u64) {
        let key = (span.start(), first);
        let place = self.block_of(key);
        let Some(block) = self.blocks.get_mut(place) else { return };
        let mut holes = std::mem::take(&mut block.holes);
        holes.retain(|h| h.key() != key);
        if holes.is_empty() {
            self.blocks.remove(place);
        } else {
            *block = Block::new(holes);
        }
    }

    /// The first item of the hole over `tick` that starts last.
    fn covering(&self, tick: Tick) -> Option<u64> {
        let from = self.blocks.partition_point(|b| b.start().0 <= tick);
        let blocks = self.blocks.get(..from)?.iter().rev().filter(|b| tick <= b.end_max);
        blocks.flat_map(|b| b.holes.iter().rev()).find(|h| h.span.contains(tick)).map(|h| h.first)
    }

    /// The first items of the holes that overlap `range`, in order of start.
    fn over(&self, range: TickSpan) -> impl Iterator<Item = u64> + '_ {
        let blocks = self.blocks.iter().take_while(move |b| b.start().0 <= range.end());
        let blocks = blocks.filter(move |b| range.start() <= b.end_max);
        blocks.flat_map(|b| b.holes.iter()).filter(move |h| h.span.overlaps(range)).map(|h| h.first)
    }
}
