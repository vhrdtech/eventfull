//! Zoomed-out reads of an events track: the nodes of its stored item tree over a range of items.
//!
//! The writer keeps the item tree of each events track as it seals (ww_tape's `EventTree`): level-0 nodes of
//! 2048 items, each level up 16 times more, every node with its first and last start, the OR of its flags and its
//! latest end; no representative item. [ChainReader::event_tree] reads the nodes of one level that cover a range
//! of item numbers, falling back to lower levels where a stretch has none, as series summaries do. What no node
//! covers (items not sealed when the tree's blocks were written, a lost block) comes back as
//! [TreeRead::uncovered], where a caller summarises the items themselves ([EventReads::node](super::EventReads::node)).

use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::TrackKindOwned;
use ww_tape_summary::{EVENT_BASE_SHIFT, LEVEL_MAX};

use super::series_summaries::{Placed, node_shift};
use super::{ChainReader, Damage, EventSummary};
use crate::error::{Refused, StoreError};
use crate::sources::PieceSources;

/// One node of an events track's stored item tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeNode {
    /// The level the node is from: the level asked for, or a lower one for a stretch that has no node there.
    pub level: u8,
    /// Ordinal of the node's first item.
    pub first_item: u64,
    /// Items it covers, 1 and up.
    pub items: u64,
    pub node: EventSummary,
}

impl Placed for TreeNode {
    fn first_item(&self) -> u64 {
        self.first_item
    }
    fn items(&self) -> u64 {
        self.items
    }
}

/// The tree nodes a read found, in item order, the ranges no node covers, and the damage met.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeRead {
    pub nodes: Vec<TreeNode>,
    /// Parts of the range asked for that no node covers, ascending.
    pub uncovered: Vec<Range<u64>>,
    /// Summary blocks read.
    pub blocks: usize,
    /// Bad summary blocks passed over by a salvaging read.
    pub skipped: Vec<Damage>,
    /// The first bad block, where a prefix read stopped; None when it did not stop.
    pub stopped: Option<Damage>,
}

/// Items in a node of `level` of an event tree.
pub fn tree_node_items(level: u8) -> Option<u64> {
    node_shift(EVENT_BASE_SHIFT, level).map(|s| 1u64 << s)
}

impl<P: PieceSources> ChainReader<P> {
    pub(super) fn events_number(&self, track: TrackId) -> Result<u32, StoreError> {
        let def = self
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        match def.kind {
            TrackKindOwned::Events(_) => Ok(def.number.get()),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() })),
        }
    }

    /// The levels of events track `track`'s item tree in this chain, each with the items a node of it holds, from
    /// the chain's directory: no block is read.
    pub fn event_tree_levels(&self, track: TrackId) -> Result<Vec<(u8, u64)>, StoreError> {
        self.events_number(track)?;
        Ok(self
            .summaries
            .range((track.0, 0)..=(track.0, LEVEL_MAX))
            .filter_map(|((_, l), _)| Some((*l, tree_node_items(*l)?)))
            .collect())
    }

    /// The highest level of `track`'s item tree whose nodes hold at most `items` items (a pixel's worth); None
    /// when even a level-0 node holds more, or the chain has no tree of it.
    pub fn event_tree_level(&self, track: TrackId, items: u64) -> Result<Option<u8>, StoreError> {
        Ok(self.event_tree_levels(track)?.into_iter().filter(|(_, n)| *n <= items).map(|(l, _)| l).max())
    }

    /// The item tree nodes of `track` at `level` that cover items `range`, in order; a stretch without nodes at
    /// `level` gives those of its highest level below it. Nodes at the ends may reach past the range.
    pub fn event_tree(&self, track: TrackId, level: u8, range: Range<u64>) -> Result<TreeRead, StoreError> {
        self.events_number(track)?;
        let r = self.stored_nodes(
            track,
            level,
            range,
            |l| node_shift(EVENT_BASE_SHIFT, l),
            |s, i, level, first_item, items| Some(TreeNode { level, first_item, items, node: s.event_node(i)?.into() }),
        )?;
        Ok(TreeRead {
            nodes: r.nodes,
            uncovered: r.uncovered,
            blocks: r.blocks,
            skipped: r.skipped,
            stopped: r.stopped,
        })
    }
}
