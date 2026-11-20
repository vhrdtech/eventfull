//! The summaries of a track's aligned blocks above its leaf nodes: what a zoomed-out read takes without reading a
//! chunk or walking the leaf nodes one by one.
//!
//! A block of level `j` holds the ordinals `k << s .. (k + 1) << s` with `s` = [EVENT_BASE_SHIFT] + `j`: level 0 is
//! the item tree's level-0 node, each level up twice as wide. Its entry merges the directory's leaf nodes inside it
//! and counts the items they cover; a block is whole when they cover every one of its ordinals, and only a whole block
//! answers for its items. A leaf node that crosses a level-0 block's edge is left out, so the blocks over it are not
//! whole and a summary takes the node itself.
//!
//! Entries are kept per level in ordinal order, only for blocks holding a node, so ordinals a lost chunk leaves out
//! cost nothing. The levels go up to the first that holds every node in one block. Adding a node merges it into the
//! last entry of each level or appends one there: O(levels) per node, and a copy shares all but the last segment
//! of each level, as the directory's own arrays do.

use std::sync::Arc;

use ww_tape_summary::{EVENT_BASE_SHIFT, EventNode};

use super::events::LeafNode;

/// Entries a segment of a level holds.
const SEGMENT: usize = 64;

/// One block of a level: its first ordinal shifted by the level's shift, and the merge of the nodes inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Block {
    pub k: u64,
    pub summary: EventNode,
    /// Items of the nodes inside it
    pub covered: u64,
}

/// One level's blocks in order of `k`, as shared segments.
#[derive(Debug, Clone, Default)]
struct Level {
    segments: Vec<Arc<Vec<Block>>>,
}

impl Level {
    #[cfg(test)]
    fn last(&self) -> Option<&Block> {
        self.segments.last()?.last()
    }

    fn len(&self) -> usize {
        self.segments.iter().map(|s| s.len()).sum()
    }

    /// Merge `summary` of `items` items into block `k`, at or after the last block.
    fn add(&mut self, k: u64, summary: EventNode, items: u64) {
        let seg = match self.segments.last_mut() {
            Some(s) if s.last().is_some_and(|b| b.k == k) => s,
            Some(s) if s.len() < SEGMENT => {
                Arc::make_mut(s).push(Block { k, summary, covered: items });
                return;
            }
            _ => {
                self.segments.push(Arc::new(vec![Block { k, summary, covered: items }]));
                return;
            }
        };
        let b = Arc::make_mut(seg).last_mut().expect("the segment's last block is block k");
        b.summary.merge(&summary);
        b.covered += items;
    }

    fn get(&self, k: u64) -> Option<&Block> {
        // a level without gaps, the common case: block k is at its distance from the first
        let first = self.segments.first()?.first()?.k;
        if let Some(i) = k.checked_sub(first).and_then(|d| usize::try_from(d).ok())
            && let Some(b) = self.segments.get(i / SEGMENT).and_then(|s| s.get(i % SEGMENT))
            && b.k == k
        {
            return Some(b);
        }
        let s = self.segments.partition_point(|s| s.last().is_some_and(|b| b.k < k));
        let seg = self.segments.get(s)?;
        seg.get(seg.partition_point(|b| b.k < k)).filter(|b| b.k == k)
    }

    fn iter(&self) -> impl Iterator<Item = &Block> {
        self.segments.iter().flat_map(|s| s.iter())
    }
}

/// The block summaries over a directory's leaf nodes, see the [module docs](self).
#[derive(Debug, Clone, Default)]
pub(crate) struct Pyramid {
    levels: Vec<Level>,
}

/// The shift of level `j`: its blocks hold `1 << shift` ordinals.
pub(crate) const fn level_shift(j: usize) -> u32 {
    EVENT_BASE_SHIFT as u32 + j as u32
}

impl Pyramid {
    /// Merge leaf node `n`, after every node added so far, into its blocks; a node crossing a level-0 block's edge is
    /// left out.
    pub(crate) fn add(&mut self, n: &LeafNode) {
        // the directory keeps nodes that end below u64::MAX and hold an item
        let last = n.first_item + (n.items - 1);
        if n.first_item >> level_shift(0) != last >> level_shift(0) {
            return;
        }
        let summary = EventNode::from(n.summary);
        if self.levels.is_empty() {
            self.levels.push(Level::default());
        }
        for (j, level) in self.levels.iter_mut().enumerate() {
            level.add(n.first_item >> level_shift(j), summary, n.items);
        }
        // a level up while the top holds more than one block
        while self.levels.last().is_some_and(|l| l.len() > 1) && level_shift(self.levels.len()) < u64::BITS {
            let top = self.levels.last().expect("checked above");
            let mut up = Level::default();
            for b in top.iter() {
                up.add(b.k >> 1, b.summary, b.covered);
            }
            self.levels.push(up);
        }
    }

    /// Levels held.
    pub(crate) fn levels(&self) -> usize {
        self.levels.len()
    }

    /// The summary of the block of level `j` starting at ordinal `first` when it is whole: the nodes inside it
    /// cover every one of its ordinals.
    pub(crate) fn whole(&self, j: usize, first: u64) -> Option<EventNode> {
        let shift = level_shift(j);
        let b = self.levels.get(j)?.get(first >> shift)?;
        (b.covered == 1u64 << shift).then_some(b.summary)
    }

    #[cfg(test)]
    pub(crate) fn blocks(&self, j: usize) -> Vec<Block> {
        self.levels.get(j).map(|l| l.iter().copied().collect()).unwrap_or_default()
    }

    /// The last block of the top level.
    #[cfg(test)]
    pub(crate) fn top(&self) -> Option<&Block> {
        self.levels.last()?.last()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::EventSummary;

    fn node(first_item: u64, items: u64) -> LeafNode {
        let first = first_item.cast_signed() * 10;
        let last = (first_item + items - 1).cast_signed() * 10;
        let summary = EventSummary {
            first_start: first,
            last_start: last,
            flags: 1 << (first_item % 3),
            latest_end: last + 5,
            unread: 0,
        };
        LeafNode { first_item, items, summary }
    }

    /// Nodes split at chunk edges merge into whole blocks; a level is added while the top holds two blocks.
    #[test]
    fn nodes_merge_into_whole_blocks() {
        let leaf = 1u64 << level_shift(0);
        let mut p = Pyramid::default();
        for (first, items) in [(0, 1000), (1000, leaf - 1000), (leaf, leaf), (2 * leaf, 7)] {
            p.add(&node(first, items));
        }
        assert_eq!(p.levels(), 3, "three level-0 blocks need two levels above");
        let whole = p.whole(0, 0).expect("block 0 is whole");
        assert_eq!((whole.first_tick, whole.last_tick, whole.flags), (0, (leaf.cast_signed() - 1) * 10, 0b011));
        assert!(p.whole(1, 0).is_some(), "blocks 0 and 1 make a whole level-1 block");
        assert_eq!(p.whole(0, 2 * leaf), None, "seven items of 2048");
        assert_eq!(p.whole(2, 0), None);
        assert_eq!(p.top().map(|b| (b.k, b.covered)), Some((0, 2 * leaf + 7)));
    }

    /// A node crossing a level-0 edge is left out; ordinals between nodes cost no entry.
    #[test]
    fn a_crossing_node_and_a_gap() {
        let leaf = 1u64 << level_shift(0);
        let mut p = Pyramid::default();
        p.add(&node(leaf - 1, 2));
        assert_eq!(p.levels(), 0);
        p.add(&node(3 * leaf, leaf));
        p.add(&node(1000 * leaf, leaf));
        assert_eq!(p.blocks(0).iter().map(|b| b.k).collect::<Vec<_>>(), vec![3, 1000]);
        assert!(p.whole(0, 1000 * leaf).is_some());
        assert_eq!(p.top().map(|b| b.covered), Some(2 * leaf));
    }
}
