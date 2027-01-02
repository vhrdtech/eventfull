//! The leaf nodes of an events track's item tree kept beside its paged directory (TL-98): those within the stretches
//! of ordinals the directory's chunks hold, read once and taken again by the directory a refresh makes where its chunks
//! are the same.
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;

use super::ChainReader;
use super::directory::LeafNodes;
use super::paged_dir::{GroupPages, PagedDir};
use crate::error::StoreError;
use crate::files::away::whole;
use crate::sources::PieceSources;

/// The leaf nodes kept of an events track for its paged directory `dir`: those within `runs`, the stretches of
/// ordinals its chunks hold.
pub(crate) struct NodesKept {
    dir: Arc<PagedDir>,
    nodes: Arc<LeafNodes>,
    runs: Vec<Range<u64>>,
}

impl NodesKept {
    /// About how many bytes the nodes take; the directory counts itself.
    pub(super) fn held_bytes(&self) -> usize {
        crate::held_bytes::shared::<LeafNodes>(self.nodes.held_bytes()) + crate::held_bytes::of_list(&self.runs)
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The leaf nodes of events track `track`'s item tree that lie within the chunks of its paged directory `dir`,
    /// whose groups `open` opens; none for a directory a chunk failed. They are read the first time and kept with
    /// `dir`; for the directory a refresh made, those kept stay where the chunks are the same, and the tree is read
    /// past them only. When the tree doesn't read, there are none, and none are kept: the next call reads it again.
    pub(crate) fn event_nodes(&self, track: TrackId, dir: &Arc<PagedDir>, open: &dyn GroupPages) -> Result<Arc<LeafNodes>, StoreError> {
        let lock = || self.event_nodes.held("no panic holds the leaf nodes kept");
        if let Some(k) = lock().get(&track).filter(|k| Arc::ptr_eq(&k.dir, dir)) {
            return Ok(Arc::clone(&k.nodes));
        }
        if dir.checked(track).is_err() {
            return Ok(Arc::default());
        }
        let runs = dir.held_runs(open)?;
        let first = runs.first().map_or(0, |r| r.start);
        let prior = lock().remove(&track).filter(|k| same_below(&k.runs, &runs, first));
        let from = prior.as_ref().map_or(0, |k| k.nodes.end()).max(first);
        let end = runs.last().map_or(0, |r| r.end);
        let read = if end > from {
            // for bytes that are away, what is kept stays for the next call
            match whole(|| Ok(self.leaf_nodes_of(track, from..end))) {
                Ok(Some(read)) => Some(read),
                Ok(None) => return Ok(Arc::default()),
                Err(e) => {
                    if let Some(prior) = prior {
                        lock().entry(track).or_insert(prior);
                    }
                    return Err(e);
                }
            }
        } else {
            None
        };
        let mut nodes = prior.map_or_else(LeafNodes::default, |k| Arc::try_unwrap(k.nodes).unwrap_or_else(|held| (*held).clone()));
        nodes.drop_before(first);
        if let Some(read) = read {
            nodes.keep_within(read.into_iter().filter(|n| n.first_item >= from), runs.iter().cloned());
        }
        let nodes = Arc::new(nodes);
        let mut kept = lock();
        // two threads may read at once: the first one kept stays
        if let Some(k) = kept.get(&track).filter(|k| Arc::ptr_eq(&k.dir, dir)) {
            return Ok(Arc::clone(&k.nodes));
        }
        kept.insert(track, NodesKept { dir: Arc::clone(dir), nodes: Arc::clone(&nodes), runs });
        Ok(nodes)
    }

    /// The blocks over the leaf nodes kept of events track `track` ([Self::event_nodes]); 0 for none kept.
    pub(crate) fn node_blocks_kept(&self, track: TrackId) -> usize {
        let kept = self.event_nodes.held("no panic holds the leaf nodes kept");
        kept.get(&track).map_or(0, |k| k.nodes.pyramid().blocks_total())
    }
}

/// Whether the stretches `runs` hold the same ordinals as `before` up to `before`'s end, from `first` on: the nodes
/// kept within `before` lie within `runs`.
fn same_below(before: &[Range<u64>], runs: &[Range<u64>], first: u64) -> bool {
    let end = before.last().map_or(0, |r| r.end);
    let old = before.iter().map(|r| r.start.max(first)..r.end).filter(|r| !r.is_empty());
    let new = runs.iter().map(|r| r.start..r.end.min(end)).filter(|r| !r.is_empty());
    old.eq(new)
}
