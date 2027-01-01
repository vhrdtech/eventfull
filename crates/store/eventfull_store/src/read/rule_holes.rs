//! What a keep rule let go of in the files of a run (CORE-277): a chain in memory shows such holes by its pieces, one in files
//! has them from the project's entries.

use std::collections::BTreeMap;

use eventfull_core::{RunState, TrackId};
use ww_tape_summary::LEVEL_MAX;

use super::held::Held;
use super::{ChainReader, ChunkRef, RunReader};
use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::sources::PieceSources;

/// The holes of the tracks of a chain in files, by track.
#[derive(Debug, Clone, Default)]
pub(super) struct RuleHoles(BTreeMap<TrackId, RuleHole>);

#[derive(Debug, Clone, Default)]
struct RuleHole {
    /// As the entries say
    told: Gone,
    /// Those of [Self::told] that no chunk held reaches into
    gone: Gone,
    /// Past the last piece looked through for chunks that are in a hole; None before the first look
    looked_to: Option<usize>,
}

impl RuleHoles {
    /// The items of `track` that are gone.
    pub(super) fn of(&self, track: TrackId) -> Gone {
        self.0.get(&track).map(|h| h.gone.clone()).unwrap_or_default()
    }

    fn set(&mut self, track: TrackId, told: Gone) {
        let hole = self.0.entry(track).or_default();
        if hole.told != told {
            *hole = RuleHole { gone: told.clone(), told, looked_to: None };
        }
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// Leave out the chunks that lie in a hole, whose bytes a stop between an entry and its drop left in the files: they are
    /// never read again. Whether a track lost any.
    fn leave_out_gone(&mut self) -> Result<bool, StoreError> {
        let pieces = self.pieces.end();
        let due: Vec<(TrackId, Gone)> = self
            .rule_holes
            .0
            .iter()
            .filter(|(_, h)| h.looked_to != Some(pieces))
            .map(|(t, h)| (*t, h.told.clone()))
            .collect();
        let mut any = false;
        for (track, told) in due {
            let mut reaching = Vec::new();
            for (first, end) in told.ranges() {
                reaching.extend(self.chunks_in(track, first..end)?);
            }
            let is_gone = |c: &ChunkRef| told.left_of((c.first_item, c.end_item())).is_empty();
            if reaching.iter().any(is_gone) {
                self.keep_chunks(track, &is_gone)?;
                any = true;
            }
            // a hole ends where a chunk does: one that says otherwise hides no item of a chunk that stays
            let stays: Gone = reaching.iter().filter(|c| !is_gone(c)).map(|c| (c.first_item, c.end_item())).collect();
            let hole = self.rule_holes.0.entry(track).or_default();
            hole.gone = told.ranges().flat_map(|range| stays.left_of(range)).collect();
            hole.looked_to = Some(pieces);
            // what was made with the holes of before
            self.directories.get_mut().expect("no panic holds the directories").remove(&track);
            self.chunks_changed(track);
        }
        Ok(any)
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

impl RunReader {
    /// Take what the project's entries say that keep rules let go of, for the chains in files.
    pub(crate) fn set_rule_holes(&mut self, state: &RunState) {
        for (track, holes) in &state.keep.holes {
            let chain = self.streams.get_mut(track).unwrap_or(&mut self.events);
            if !chain.sources.in_memory() {
                chain.rule_holes.set(*track, holes.iter().map(|h| (h.gone.first, h.gone.end)).collect());
            }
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
