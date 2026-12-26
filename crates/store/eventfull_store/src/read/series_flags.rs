//! The flags of a series' samples (CORE-242): what [SeriesWriter::push_flagged](crate::SeriesWriter::push_flagged)
//! was given, read back as runs of flagged samples; a grid's time steps the same way, by their own chunks.
//!
//! A chunk keeps them beside its samples as flag runs ([FlagRuns](ww_tape::FlagRuns)), checked when the chunk is
//! parsed: a chunk whose runs overlap, pass its end or are too many is a damaged chunk. The open frames of a run
//! being written keep theirs with their samples ([OpenSeries::visit_flags](crate::OpenSeries::visit_flags)).

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;

use super::{ChainReader, ChunkParsed, ChunkRef, ParsedChunk, ReadMode, SeriesRead, chunk_list};
use crate::error::StoreError;
use crate::sources::PieceSources;

/// Runs handed on in order, those that touch with the same flags as one.
pub(super) struct Joined<'f> {
    f: &'f mut dyn FnMut(Range<u64>, u32),
    /// The run a next one may go on with
    held: Option<(Range<u64>, u32)>,
}

impl Joined<'_> {
    /// Take samples `run`, not empty and after those before, of flags `flags`.
    pub(super) fn push(&mut self, run: Range<u64>, flags: u32) {
        match &mut self.held {
            Some((held, f)) if held.end == run.start && *f == flags => held.end = run.end,
            _ => {
                self.end();
                self.held = Some((run, flags));
            }
        }
    }

    /// [Self::push] the part of `run` that lies in `items`, if any does.
    pub(super) fn push_within(&mut self, run: Range<u64>, flags: u32, items: &Range<u64>) {
        let run = run.start.max(items.start)..run.end.min(items.end);
        if !run.is_empty() {
            self.push(run, flags);
        }
    }

    /// Hand on the run held.
    fn end(&mut self) {
        if let Some((run, flags)) = self.held.take() {
            (self.f)(run, flags);
        }
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// The flagged samples of series or grid track `track` in `range`, as runs of consecutive samples of the same flags, to
    /// `f`: in order, cut to the range, never empty and never of flags 0. A sample in no run has flags 0. Runs that
    /// touch have other flags, whatever chunks they lie in. Sealed chunks and the open frames given
    /// ([Self::set_open_series], as [Store::read_run](crate::Store::read_run) gives them) read alike.
    ///
    /// It reads the chunks [Self::visit_samples] reads, through the same chunks kept, so flags read beside their
    /// samples read no chunk twice. A chunk written without flags, by an older build too, has none.
    ///
    /// A grid's flags are those of its time steps, each of all its cells: `range` and the runs count steps. They are read
    /// from the chunks of one tile, without a cell.
    ///
    /// A salvaging read goes on without the flags of a chunk whose flags don't read. Its samples read as suspect where
    /// its bytes rotted, and don't read where its flags are what no writer writes: no such sample passes for a good one.
    /// Flags in a codec this build doesn't know leave the samples readable, their flags missing from a salvaging read.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged] in a prefix read at a chunk that doesn't read or whose flags don't, after `f` got the
    /// runs before it; a grid whose blocks are not all listed gives it before any run. Refused for a track that is
    /// unknown or neither a series nor a grid.
    pub fn visit_flags(&self, track: TrackId, range: Range<u64>, f: &mut dyn FnMut(Range<u64>, u32)) -> Result<(), StoreError> {
        let grid = self.is_grid(track);
        if !grid {
            self.series_def(track)?;
        }
        if range.is_empty() {
            return Ok(());
        }
        let mut runs = Joined { f, held: None };
        let read = if grid {
            self.grid_flag_runs(track, range, &mut runs)
        } else {
            self.flag_runs_in(track, range, &mut runs)
        };
        // what came before a damaged chunk is handed on too
        runs.end();
        read
    }

    /// [Self::visit_flags] of a series, into `runs`, whose last run it leaves held.
    fn flag_runs_in(&self, track: TrackId, range: Range<u64>, runs: &mut Joined<'_>) -> Result<(), StoreError> {
        let series = self.series_read_to(track, range.end)?;
        let mut next = range.start;
        let mut scratch = chunk_list::Scratch::take(&self.range_scratch);
        self.chunks_in_to(track, range.clone(), &mut scratch)?;
        for c in &scratch.chunks {
            // a copy of samples read already gives nothing new
            let from = c.first_item.max(next);
            let to = c.end_item().min(range.end);
            if from >= to {
                continue;
            }
            let Some(chunk) = self.flagged_chunk((track, &series), c)? else {
                continue;
            };
            for r in chunk.flag_runs().and_then(Result::ok).unwrap_or_default().iter() {
                let first = c.first_item.saturating_add(u64::from(r.first));
                runs.push_within(first..first.saturating_add(u64::from(r.count)), r.flags, &(from..to));
            }
            next = to;
        }
        if let Some(open) = self.open.get(&track).filter(|_| series.open) {
            open.visit_flags(next..range.end, &mut |run, flags| runs.push(run, flags));
        }
        Ok(())
    }

    /// Chunk `c` of series `track`, its flag runs read; None in a salvaging read for one whose flags don't read, or
    /// that the track's timeline `series` refused.
    fn flagged_chunk(&self, (track, series): (TrackId, &SeriesRead), c: &ChunkRef) -> Result<Option<Arc<ParsedChunk>>, StoreError> {
        let damage = self.chunk_damage(c);
        let read = if series.refused.contains(&(damage.source, damage.offset)) {
            ChunkParsed::Skip
        } else {
            self.parsed_chunk(track, c)?
        };
        let damage = match read {
            ChunkParsed::Read(chunk) if matches!(chunk.flag_runs(), Some(Ok(_))) => return Ok(Some(chunk)),
            ChunkParsed::Stop(d) => d,
            ChunkParsed::Read(_) | ChunkParsed::Skip => damage,
        };
        match self.mode {
            ReadMode::Prefix => Err(StoreError::Damaged(damage)),
            ReadMode::Salvage => Ok(None),
        }
    }
}
