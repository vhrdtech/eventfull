//! The file being written: the records as they come, then what describes them.

use eventfull_export_module::api::{BlockOwned, LossOwned};
use eventfull_export_module::{End, OutFile, Result, Writer, bad_block};

use crate::VERSION;
use crate::blocks::{Blocks, Header};
use crate::plan::{Plan, Track, folded};
use crate::xml::history;

/// About as many bytes one step of the end writes.
const STEP_BYTES: u64 = 4 << 20;

/// A measurement file being written.
pub(crate) struct Measurement {
    blocks: Blocks,
    plan: Plan,
    /// The track whose data comes.
    at: usize,
    /// What only the data could show.
    told: Vec<LossOwned>,
    end: Option<Ending>,
}

/// How far the end is. The groups are described from the last to the first, so each can link to the next.
#[derive(Clone, Copy)]
struct Ending {
    /// Tracks not described yet.
    left: usize,
    /// The address of the first group described.
    first: u64,
}

impl Measurement {
    pub(crate) fn begin(plan: Plan, file: OutFile) -> Result<Self> {
        Ok(Self {
            blocks: Blocks::begin(file)?,
            plan,
            at: 0,
            told: Vec::new(),
            end: None,
        })
    }

    /// Ends the data of the track that was written.
    fn close(&mut self) -> Result<()> {
        match self.plan.tracks.get_mut(self.at) {
            Some(Track::Table(table)) => table.close(&mut self.blocks, &mut self.told),
            Some(Track::Clip(clip)) => clip.close(&mut self.blocks, &mut self.told),
            Some(Track::Can(can)) => can.close(&mut self.blocks, &mut self.told),
            None => Ok(()),
        }
    }

    fn finish(&mut self, first_group: u64) -> Result<End> {
        let history = self.blocks.comment(&history(&self.plan.program, VERSION))?;
        // no next one, and the time it was made is not known
        let history = self.blocks.block(*b"##FH", &[0, history], &[0; 16])?;
        let comment = self.blocks.comment(&self.plan.comment)?;
        let start_ns = self.plan.start_ns;
        self.blocks.finish(Header { first_group, history, comment, start_ns })?;
        Ok(End::Done { losses: folded(core::mem::take(&mut self.told)) })
    }
}

impl Writer for Measurement {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let track = usize::from(block.track);
        if track != self.at {
            self.close()?;
            self.at = track;
        }
        match self.plan.tracks.get_mut(track) {
            Some(Track::Table(table)) => table.take(&block.data, &mut self.blocks),
            Some(Track::Clip(clip)) => clip.take(&block.data, &mut self.blocks),
            Some(Track::Can(can)) => can.take(&block.data, &mut self.blocks),
            None => Err(bad_block("The block is of a track the request does not have.")),
        }
    }

    fn end(&mut self) -> Result<End> {
        let from = self.blocks.len();
        let tracks = self.plan.tracks.len();
        let mut end = if let Some(end) = self.end {
            end
        } else {
            self.close()?;
            Ending { left: tracks, first: 0 }
        };
        while let Some(track) = end.left.checked_sub(1).and_then(|n| self.plan.tracks.get(n)) {
            if self.blocks.len() - from > STEP_BYTES {
                self.end = Some(end);
                let done_permille = Some(((tracks - end.left) * 1000 / tracks) as u16);
                return Ok(End::More { done_permille });
            }
            for group in track.groups().into_iter().rev() {
                end.first = group.describe(&mut self.blocks, end.first)?;
            }
            end.left -= 1;
        }
        self.finish(end.first)
    }
}
