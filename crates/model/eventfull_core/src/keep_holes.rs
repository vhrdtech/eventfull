//! The holes that keep rules (CORE-277) left in one track, found by item number and by tick.

use std::collections::BTreeMap;
use std::vec::Vec;

use eventfull_time::{Tick, TickSpan};

use crate::ids::{RunId, TrackId};
use crate::keep::{DroppedSpan, HOLES_MAX, HoleOwned};
use crate::keep_state::join;
use crate::slots::HoleKey;

/// Holes in one [Block] at most.
const BLOCK_HOLES_MAX: usize = 256;

/// What a hole is found by, in order of item number: those without an item come before the one that starts with the next item, in
/// order of tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HoleAt {
    first: u64,
    /// The first tick of one without an item, which has ticks and so never starts at the last; that for one with items
    from: Tick,
}

impl HoleAt {
    /// The one with items from number `first` on.
    fn items(first: u64) -> Self {
        Self { first, from: Tick(i64::MAX) }
    }

    pub(crate) fn of(gone: &DroppedSpan) -> Self {
        if gone.first == gone.end {
            Self { first: gone.first, from: gone.span.start() }
        } else {
            Self::items(gone.first)
        }
    }

    pub(crate) fn of_key(key: &HoleKey) -> Self {
        key.from.map_or(Self::items(key.first), |from| Self { first: key.first, from })
    }

    pub(crate) fn key(self, run: RunId, track: TrackId) -> HoleKey {
        let from = (self.from != Tick(i64::MAX)).then_some(self.from);
        HoleKey { run, track, first: self.first, from }
    }
}

/// What is gone of one track by its keep rules.
///
/// Holes are in order and apart by their item numbers; several without an item at one number are in order and apart by their
/// ticks. Of the others the ticks need not be: late items get later numbers at earlier
/// ticks, so holes of such a track lie in any order of tick and over each other.
#[derive(Clone, Default)]
pub struct Holes {
    by_first: BTreeMap<HoleAt, HoleOwned>,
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

    pub(crate) fn get(&self, at: HoleAt) -> Option<&HoleOwned> {
        self.by_first.get(&at)
    }

    /// The one with the highest item numbers.
    pub fn last(&self) -> Option<&HoleOwned> {
        self.by_first.last_key_value().map(|(_, h)| h)
    }

    /// The one that item `number` lies in.
    pub fn at_item(&self, number: u64) -> Option<&HoleOwned> {
        let (_, hole) = self.by_first.range(..=HoleAt::items(number)).next_back()?;
        (number < hole.gone.end).then_some(hole)
    }

    /// The one that answers for `tick`. Of several over it that is the one that starts last, and of those that start
    /// together the one with the highest item numbers.
    pub fn at_tick(&self, tick: Tick) -> Option<&HoleOwned> {
        self.by_tick.covering(tick).and_then(|at| self.get(at))
    }

    /// Those that overlap `range` ([TickSpan::overlaps]), in order of their first tick.
    pub fn over(&self, range: TickSpan) -> impl Iterator<Item = &HoleOwned> + '_ {
        self.by_tick.over(range).filter_map(|at| self.get(at))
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

    /// Whether no hole has an item of `gone`, and for one without an item none of its ticks either: of the holes that touch its
    /// number.
    pub(crate) fn is_free(&self, gone: &DroppedSpan) -> bool {
        let before = self.by_first.range(..HoleAt { first: gone.end, from: Tick(i64::MIN) }).next_back();
        if before.is_some_and(|(_, h)| h.gone.end > gone.first) {
            return false;
        }
        let [before, after] = self.near(gone);
        let is_apart = |h: &HoleOwned| !h.gone.span.overlaps(gone.span);
        let is_empty = |g: &DroppedSpan| g.first == g.end;
        let mut near = before.into_iter().chain(after).flatten().filter_map(|at| self.get(at));
        near.all(|h| is_apart(h) || !(is_empty(gone) || is_empty(&h.gone)))
    }

    /// The holes whose numbers touch those of `gone`, which is none of them: the two before it, the nearest first, and the two
    /// after it. Of several without an item at its number the nearest in time.
    fn near(&self, gone: &DroppedSpan) -> [[Option<HoleAt>; 2]; 2] {
        let at = HoleAt::of(gone);
        let mut before = self.by_first.range(..at).rev().take_while(|(_, h)| h.gone.end == gone.first).map(|(at, _)| *at);
        let from = HoleAt {
            first: gone.end,
            from: if gone.first == gone.end { at.from } else { Tick(i64::MIN) },
        };
        let mut after = self.by_first.range(from..).take_while(|(a, _)| a.first == gone.end).map(|(at, _)| *at);
        [[before.next(), before.next()], [after.next(), after.next()]]
    }

    /// Add `new`, joined to those it touches; where the holes that changed or went are.
    pub(crate) fn add(&mut self, mut new: HoleOwned) -> Vec<HoleAt> {
        let mut changed = Vec::new();
        for side in self.near(&new.gone) {
            for at in side.into_iter().flatten() {
                let many = self.len() >= HOLES_MAX;
                let Some(near) = self.by_first.get(&at) else { continue };
                // past one that stays there are others between
                let Some(joined) = join(near, &new, many) else { break };
                self.by_tick.remove(near.gone.span, at);
                self.by_first.remove(&at);
                changed.push(at);
                new = joined;
            }
        }
        changed.push(HoleAt::of(&new.gone));
        self.put(new);
        changed
    }

    /// Take `hole` as it is, joined to none; it must be free.
    pub(crate) fn put(&mut self, hole: HoleOwned) {
        let at = HoleAt::of(&hole.gone);
        self.by_tick.insert(hole.gone.span, at);
        self.by_first.insert(at, hole);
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

/// The ticks of one hole, and where it is by number.
#[derive(Clone, Copy)]
struct HoleTicks {
    span: TickSpan,
    at: HoleAt,
}

impl HoleTicks {
    fn key(&self) -> (Tick, HoleAt) {
        (self.span.start(), self.at)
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

    fn start(&self) -> (Tick, HoleAt) {
        self.holes
            .first()
            .map_or((Tick(i64::MIN), HoleAt { first: 0, from: Tick(i64::MIN) }), HoleTicks::key)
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
    fn block_of(&self, key: (Tick, HoleAt)) -> usize {
        self.blocks.partition_point(|b| b.start() <= key).saturating_sub(1)
    }

    fn insert(&mut self, span: TickSpan, hole: HoleAt) {
        let new = HoleTicks { span, at: hole };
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

    fn remove(&mut self, span: TickSpan, at: HoleAt) {
        let key = (span.start(), at);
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

    /// The hole over `tick` that starts last.
    fn covering(&self, tick: Tick) -> Option<HoleAt> {
        let from = self.blocks.partition_point(|b| b.start().0 <= tick);
        let blocks = self.blocks.get(..from)?.iter().rev().filter(|b| tick <= b.end_max);
        blocks.flat_map(|b| b.holes.iter().rev()).find(|h| h.span.contains(tick)).map(|h| h.at)
    }

    /// The holes that overlap `range`, in order of start.
    fn over(&self, range: TickSpan) -> impl Iterator<Item = HoleAt> + '_ {
        let blocks = self.blocks.iter().take_while(move |b| b.start().0 <= range.end());
        let blocks = blocks.filter(move |b| range.start() <= b.end_max);
        blocks.flat_map(|b| b.holes.iter()).filter(move |h| h.span.overlaps(range)).map(|h| h.at)
    }
}
