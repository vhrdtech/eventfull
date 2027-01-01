//! A series of bits by its stored bit summaries (CORE-276): columns and the search for a change without a look at every
//! sample.
//!
//! A node says of each channel its first and last bit, how often it changed, and where first and last. That is enough for
//! a column a node lies in, and for two columns that meet inside one: the first change lies on one side and the last on the
//! other, or the levels where they meet are known. Whatever no node covers is read by its samples.

use std::ops::Range;

use eventfull_signal::{
    ColumnsBuf, ColumnsFill, Edge, Level, LevelSet, Levels, ReadError, Repeats, SignalRead, columns_by_changes, known_part,
    next_change_by_changes, prev_change_by_changes,
};
use eventfull_store::{BitStats, GROUP_SHIFT_MAX, SummaryRead};
use eventfull_time::{Tick, TickSpan};

use crate::samples::read_error;
use crate::signal::SeriesSignal;
use crate::stretches::Ruler;

/// Most samples of a node a search for a change looks at: it reads the samples of the one that changed.
const SEARCH_NODE_MAX: u64 = 1 << 16;
/// Nodes looked at first by a search, and how many times more each time after.
const SEARCH_NODES: u64 = 64;
const SEARCH_WIDEN: u64 = 4;
/// Most nodes looked at at once by a search.
const SEARCH_NODES_MAX: u64 = 1 << 14;

/// The nodes of a stretch of samples, the channels of each side by side.
#[derive(Debug, Default)]
struct Nodes {
    items: Vec<Range<u64>>,
    bits: Vec<BitStats>,
    lanes: usize,
}

impl Nodes {
    /// The nodes `pick` names over `items`.
    fn read(signal: &SeriesSignal, pick: Pick, items: Range<u64>) -> Result<Self, ReadError> {
        let mut nodes = Self { lanes: signal.lanes(), ..Self::default() };
        let reads = signal.chain().series_reads(signal.track()).map_err(read_error)?;
        reads
            .visit_grouped(pick.level, items, pick.group, &mut SummaryRead::default(), |node| {
                let of = node.first_item..node.first_item.saturating_add(node.items);
                let is_behind = nodes.items.last().is_none_or(|last| last.end <= of.start);
                if is_behind && !of.is_empty() && node.bits.len() == nodes.lanes {
                    nodes.items.push(of);
                    nodes.bits.extend_from_slice(node.bits);
                }
            })
            .map_err(read_error)?;
        Ok(nodes)
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = Node<'_>> {
        let of = self.items.iter().zip(self.bits.chunks_exact(self.lanes));
        of.map(|(items, bits)| Node { items: items.clone(), bits })
    }
}

/// A node: what each channel did over some samples.
#[derive(Debug)]
struct Node<'a> {
    items: Range<u64>,
    bits: &'a [BitStats],
}

/// A wire's level at a place of a node, and whether it changed on either side.
struct Cut {
    is_changed_before: bool,
    is_changed_after: bool,
    /// None where the node does not tell
    level: Option<bool>,
}

/// What `bits` say of the samples before place `at` and those from it on.
fn cut(bits: &BitStats, at: u64) -> Cut {
    let is_still = bits.transitions == 0;
    let (is_changed_before, is_changed_after) = (!is_still && bits.first_edge < at, !is_still && bits.last_edge >= at);
    let level = match (is_changed_before, is_changed_after) {
        (false, _) => Some(bits.first),
        (true, false) => Some(bits.last),
        (true, true) => (bits.transitions == 2).then_some(!bits.first),
    };
    Cut { is_changed_before, is_changed_after, level }
}

fn level(bit: bool) -> LevelSet {
    LevelSet::EMPTY.with(if bit { Level::One } else { Level::Zero })
}

/// The levels of a wire that changed.
fn both() -> LevelSet {
    level(false).union(level(true))
}

/// The bits `of` each wire, a word per 64.
fn put(words: &mut [u64], of: impl Iterator<Item = bool>) {
    words.fill(0);
    for (i, _) in of.enumerate().filter(|(_, bit)| *bit) {
        if let Some(word) = words.get_mut(i / 64) {
            *word |= 1 << (i % 64);
        }
    }
}

/// Columns as they are filled from nodes.
struct Filling<'s, 'f> {
    signal: &'s SeriesSignal,
    fill: ColumnsFill<'f>,
    /// The levels at the last sample told of
    at: Vec<u64>,
    /// Those of a node's ends
    next: Vec<u64>,
}

impl Filling<'_, '_> {
    /// The ticks from `from` up to `to`, by the samples.
    fn samples(&mut self, from: i64, to: i64) -> Result<(), ReadError> {
        let Some(range) = TickSpan::new(Tick(from), Tick(to)) else {
            return Ok(());
        };
        self.fill.take(&mut *self.signal.changes(range, Repeats::Last)?)
    }

    /// The stats of each wire of `node`.
    fn wires<'a>(&self, node: &'a Node<'_>) -> impl Iterator<Item = &'a BitStats> + use<'a, '_> {
        self.signal.channels().of().iter().filter_map(|c| node.bits.get(*c))
    }

    /// A node whose samples lie on `ruler`, the levels at its first sample told of where `is_begun`.
    fn node(&mut self, node: &Node<'_>, ruler: &Ruler, is_begun: bool) {
        let first = Tick(ruler.tick(node.items.start));
        let mut next = std::mem::take(&mut self.next);
        put(&mut next, self.wires(node).map(|b| b.first));
        if is_begun || next == self.at {
            self.fill.close_to(first);
        } else {
            self.fill.change(first, Levels::of_bits(&next));
        }
        if self.wires(node).any(|b| b.transitions != 0) {
            let last = Tick(ruler.tick(node.items.end - 1));
            match self.fill.end().filter(|end| *end <= last) {
                Some(end) => self.over_end(node, ruler, (end, &mut next)),
                None => self.fill.pass(
                    self.wires(node)
                        .fold(LevelSet::EMPTY, |seen, b| seen.union(if b.transitions == 0 { level(b.first) } else { both() })),
                ),
            }
            put(&mut next, self.wires(node).map(|b| b.last));
            self.fill.state(Levels::of_bits(&next));
        }
        self.next = std::mem::replace(&mut self.at, next);
    }

    /// A node in which the column open ends, at `end`: what changed on either side.
    fn over_end(&mut self, node: &Node<'_>, ruler: &Ruler, (end, words): (Tick, &mut [u64])) {
        let at = ruler.first_from(end.0).saturating_sub(node.items.start);
        let (mut before, mut after) = (LevelSet::EMPTY, LevelSet::EMPTY);
        let (mut is_changed_before, mut is_changed_after, mut is_told) = (false, false, true);
        for bits in self.wires(node) {
            let cut = cut(bits, at);
            let of = |is_changed: bool| cut.level.filter(|_| !is_changed).map_or(both(), level);
            before = before.union(of(cut.is_changed_before));
            after = after.union(of(cut.is_changed_after));
            is_changed_before |= cut.is_changed_before;
            is_changed_after |= cut.is_changed_after;
            is_told &= cut.level.is_some();
        }
        if is_changed_before {
            self.fill.pass(before);
        }
        if !is_told {
            self.fill.pass_end(after);
            return;
        }
        put(words, self.wires(node).map(|b| cut(b, at).level.unwrap_or(b.first)));
        self.fill.state(Levels::of_bits(words));
        self.fill.close_to(end);
        if is_changed_after {
            self.fill.pass(after);
        }
    }
}

/// The samples the narrowest column over `bounds` holds at least; 0 where one holds none.
fn narrowest(signal: &SeriesSignal, bounds: &[Tick]) -> u64 {
    let widths = bounds.iter().zip(bounds.iter().skip(1)).map(|(a, b)| b.0.abs_diff(a.0));
    let (num, den) = signal.stretches().period().parts();
    let samples = u128::from(widths.min().unwrap_or(0)) * u128::from(den) / u128::from(num.max(1));
    u64::try_from(samples).unwrap_or(u64::MAX)
}

/// Which nodes to read: a level of the summaries, its nodes merged by groups.
#[derive(Debug, Clone, Copy)]
struct Pick {
    level: u8,
    /// `2^group` nodes to one
    group: u8,
    /// Samples of a group
    samples: u64,
}

/// The level and group whose nodes hold at most `samples`.
fn level_for(signal: &SeriesSignal, samples: u64) -> Result<Option<Pick>, ReadError> {
    let levels = signal.chain().series_levels(signal.track()).map_err(read_error)?;
    let found = levels.into_iter().filter(|(_, n)| (1..=samples).contains(n)).max_by_key(|(_, n)| *n);
    Ok(found.map(|(level, n)| {
        let group = u8::try_from((samples / n).ilog2()).unwrap_or(u8::MAX).min(GROUP_SHIFT_MAX);
        Pick { level, group, samples: n << group }
    }))
}

/// [SignalRead::columns] of `signal`.
pub(crate) fn columns(signal: &SeriesSignal, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
    let whole = bounds.first().zip(bounds.last()).and_then(|(start, end)| TickSpan::new(*start, *end));
    let Some(range) = whole.and_then(|whole| known_part(signal, whole)) else {
        return columns_by_changes(signal, bounds, out);
    };
    let Some(of) = level_for(signal, narrowest(signal, bounds))? else {
        return columns_by_changes(signal, bounds, out);
    };
    let (start, end) = (range.start().0, range.end().0);
    let stretches = signal.stretches();
    let nodes = Nodes::read(signal, of, stretches.first_from(start)..stretches.first_from(end))?;
    let words = signal.words();
    let mut filling = Filling {
        signal,
        fill: ColumnsFill::new(signal, bounds, out),
        at: vec![0; words],
        next: vec![0; words],
    };
    // where the samples not told of begin, and the sample there where a node was told of last
    let (mut from, mut behind) = (start, None);
    for node in nodes.iter() {
        let on = stretches.from(node.items.start).first();
        let Some(ruler) = on.filter(|r| r.first <= node.items.start && node.items.end <= r.end) else {
            continue;
        };
        let (first, last) = (ruler.tick(node.items.start), ruler.tick(node.items.end - 1));
        if first < from.min(start) || last >= end {
            continue;
        }
        let is_next = behind == Some(node.items.start) && ruler.first < node.items.start;
        if !is_next {
            filling.samples(from, from.max(first.saturating_add(1)))?;
        }
        filling.node(&node, ruler, !is_next);
        from = last.saturating_add(1);
        behind = Some(node.items.end);
    }
    if from < end || behind.is_none() {
        filling.samples(from, end)?;
    }
    filling.fill.finish();
    Ok(())
}

/// Which way a search goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Back,
    Ahead,
}

/// How far the levels at sample `item` of `ruler` hold, by the nodes: the last sample that way known to have them.
fn quiet(signal: &SeriesSignal, (item, ruler): (u64, &Ruler), way: Way) -> Result<u64, ReadError> {
    let Some(of) = level_for(signal, SEARCH_NODE_MAX)? else {
        return Ok(item);
    };
    let wires = signal.channels().of();
    let mut level: Option<Vec<bool>> = None;
    let (mut at, mut looked) = (item, SEARCH_NODES);
    loop {
        let room = looked.saturating_mul(of.samples);
        // the sample at hand is looked at again: the nodes meet there
        let window = match way {
            Way::Ahead => at..at.saturating_add(room).min(ruler.end),
            Way::Back => at.saturating_sub(room).max(ruler.first)..at + 1,
        };
        let nodes = Nodes::read(signal, of, window.clone())?;
        let mut is_moved = false;
        let mut look = |node: &Node<'_>| {
            let is_inside = ruler.first <= node.items.start && node.items.end <= ruler.end;
            // the node that holds the sample at hand, or the one right behind it
            let place = match way {
                Way::Ahead if node.items.start == at + 1 && level.is_some() => 0,
                Way::Back if node.items.end == at && level.is_some() => node.items.end - 1 - node.items.start,
                _ if node.items.contains(&at) => at - node.items.start,
                _ => return false,
            };
            let is_still = |bits: &BitStats| {
                bits.transitions == 0
                    || match way {
                        Way::Ahead => bits.last_edge <= place,
                        Way::Back => bits.first_edge > place,
                    }
            };
            let of_wires = || wires.iter().filter_map(|c| node.bits.get(*c));
            let near = |b: &BitStats| if way == Way::Ahead { b.last } else { b.first };
            let is_same = level.as_ref().is_none_or(|level| of_wires().map(near).eq(level.iter().copied()));
            if !is_inside || !is_same || !of_wires().all(is_still) {
                return false;
            }
            level.get_or_insert_with(|| of_wires().map(near).collect());
            let to = if way == Way::Ahead { node.items.end - 1 } else { node.items.start };
            is_moved |= to != at;
            at = to;
            true
        };
        let is_over = match way {
            Way::Ahead => nodes.iter().all(|n| look(&n)),
            Way::Back => nodes.iter().rev().all(|n| look(&n)),
        };
        if !is_over || !is_moved {
            return Ok(at);
        }
        looked = looked.saturating_mul(SEARCH_WIDEN).min(SEARCH_NODES_MAX);
    }
}

/// [SignalRead::next_change] of `signal`: over the nodes without a change, then by the samples.
pub(crate) fn next_change(signal: &SeriesSignal, after: Tick) -> Result<Edge, ReadError> {
    let stretches = signal.stretches();
    let mut from = after;
    if let Some((item, ruler)) = stretches.before(stretches.first_from(after.0.saturating_add(1))) {
        let held = quiet(signal, (item, &ruler), Way::Ahead)?;
        // the levels hold at `after` only where the next sample has them too
        if held > item {
            from = Tick(ruler.tick(held)).max(after);
        }
    }
    next_change_by_changes(signal, from)
}

/// [SignalRead::prev_change] of `signal`: back over the nodes without a change, then by the samples.
pub(crate) fn prev_change(signal: &SeriesSignal, before: Tick) -> Result<Edge, ReadError> {
    let stretches = signal.stretches();
    let mut to = before.min(signal.known_to());
    // the first sample at the tick or behind it: the levels hold up to it where no change lies before
    if let Some((item, ruler)) = stretches.before(stretches.first_from(to.0.saturating_sub(1)).saturating_add(1)) {
        let held = quiet(signal, (item, &ruler), Way::Back)?;
        let tick = ruler.tick(held);
        if held < item && tick < to.0 {
            to = Tick(tick.saturating_add(1));
        }
    }
    prev_change_by_changes(signal, to)
}
