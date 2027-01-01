//! A run opened further: a reader of its other stream files over what an earlier one read of the run (CORE-254).
//!
//! A run asked for what its definitions say leaves the stream files unopened that the project file tells of
//! ([OpenStreams::Untold]). Asked for its items later, those files alone are opened. What was read of the project file and
//! of the other stream files is taken over as it is, without a read.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::ChainRef;

use super::{ChainReader, OpenStreams, PieceSources, RunReader, StreamFiles, chunk_list, work};
use crate::error::StoreError;
use crate::sync::Mutex;

impl<P: PieceSources + Clone> ChainReader<P> {
    /// Another reader of the chain as this one found it, nothing read again. What this one kept of its reads for the
    /// next is left out: each reader makes its own. None where a source did not open: only another open tells
    /// whether it does now.
    pub(super) fn over_again(&self) -> Option<Self> {
        if !self.unread.is_empty() {
            return None;
        }
        let marks = self.marks();
        let bad_pages = self.bad_pages.held("no panic holds the pages found bad").clone();
        let late_indexes = self.late_indexes.held("no panic holds the damage found late").clone();
        let late_damage = self.late_damage.held("no panic holds the damage found late").clone();
        Some(Self {
            sources: self.sources.clone(),
            mode: self.mode,
            infos: self.infos.clone(),
            lens: self.lens.clone(),
            pieces: self.pieces.clone(),
            report: self.report.clone(),
            described: Arc::clone(&self.described),
            chunks: self.chunks.clone(),
            summaries: self.summaries.clone(),
            paged: self.paged.clone(),
            page_cache: Mutex::new(marks.lock("run.page_cache"), chunk_list::PageCache::default()),
            shared_pages: self.shared_pages.clone(),
            range_scratch: Mutex::new(marks.lock("run.range_scratch"), chunk_list::RangeScratch::default()),
            late_damage: Mutex::new(marks.lock("run.late_damage"), late_damage),
            late_indexes: Mutex::new(marks.lock("run.late_indexes"), late_indexes),
            twice: self.twice.clone(),
            bad_pages: Mutex::new(marks.lock("run.bad_pages"), bad_pages),
            records: self.records.clone(),
            puts: self.puts.clone(),
            entry_order: self.entry_order.clone(),
            record_marks: self.record_marks.clone(),
            definitions: Arc::clone(&self.definitions),
            known: self.known.clone(),
            log: self.log.clone(),
            damage: self.damage.clone(),
            stretches: self.stretches.clone(),
            attributed: self.attributed.clone(),
            named_end: self.named_end.clone(),
            unread: Vec::new(),
            timelines: Mutex::new(marks.lock("run.timelines"), Default::default()),
            unstated: AtomicBool::new(self.unstated.load(Ordering::Relaxed)),
            directories: Mutex::new(marks.lock("run.directories"), Default::default()),
            state_reads: Mutex::new(marks.lock("run.state_reads"), Default::default()),
            state_gaps: self.state_gaps.clone(),
            rule_holes: self.rule_holes.clone(),
            paged_dirs: Mutex::new(marks.lock("run.paged_dirs"), Default::default()),
            event_nodes: Mutex::new(marks.lock("run.event_nodes"), Default::default()),
            grids: Mutex::new(marks.lock("run.grids"), Default::default()),
            series_blocks: Mutex::new(marks.lock("run.series_blocks"), Default::default()),
            tails: Mutex::new(marks.lock("run.tails"), Default::default()),
            summary_bytes: Mutex::new(marks.lock("run.summary_bytes"), Default::default()),
            work: work::WorkCounts::default(),
            verdicts: Arc::clone(&self.verdicts),
            run: self.run,
            generation: self.generation,
            cache: self.cache.clone(),
            relation_bounds: Mutex::new(marks.lock("run.relation_bounds"), Default::default()),
            walk: self.walk,
            unreported: self.unreported.clone(),
            open: self.open.clone(),
            pruned: self.pruned,
        })
    }
}

impl RunReader {
    /// Whether [Self::further] opens the rest of the run over this reader.
    pub(crate) fn goes_further(&self) -> bool {
        self.failed.is_empty() && self.events.unread.is_empty() && self.streams.values().all(|c| c.unread.is_empty())
    }

    /// The run with its unopened stream files opened from `files` as `which` says, the rest as this reader has it. None
    /// where a file of this reader did not read: the run is to be opened anew.
    pub(crate) fn further(&self, files: &StreamFiles<'_>, which: OpenStreams) -> Result<Option<Self>, StoreError> {
        if !self.goes_further() {
            return Ok(None);
        }
        let Some(events) = self.events.over_again() else { return Ok(None) };
        let streams = self.streams.iter().map(|(track, chain)| Some((*track, chain.over_again()?)));
        let Some(streams) = streams.collect::<Option<_>>() else {
            return Ok(None);
        };
        let mut further = Self {
            events,
            streams,
            manifest: self.manifest.clone(),
            missing: self.missing.clone(),
            failed: Vec::new(),
            pruned: self.pruned.clone(),
            memory: self.memory.clone(),
            as_stated: self.as_stated.clone(),
            short: self.short.clone(),
            unopened: Default::default(),
            beside: self.beside.clone(),
            numbers: self.numbers.clone(),
            banks: self.banks.further(),
        };
        further.open_streams(files, which, self.unopened.iter().map(|track| ChainRef::Stream(*track)))?;
        Ok(Some(further))
    }
}
