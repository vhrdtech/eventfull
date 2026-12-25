//! A track held in memory.

use eventfull_export_host::api::{DataOwned, TrackOwned};
use eventfull_export_host::{Source, SourceError};

/// A track held in memory, given block by block.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// What it is.
    pub track: TrackOwned,
    /// The blocks not given yet.
    pub blocks: std::vec::IntoIter<DataOwned>,
}

impl Recorded {
    /// `blocks` of `track`.
    pub fn new(track: TrackOwned, blocks: Vec<DataOwned>) -> Self {
        Self { track, blocks: blocks.into_iter() }
    }

    /// All that `source` gives.
    ///
    /// # Panics
    ///
    /// When the source fails.
    pub fn of(mut source: impl Source) -> Self {
        let blocks = core::iter::from_fn(|| source.next().expect("a source that gives its blocks")).collect();
        Self::new(source.track().clone(), blocks)
    }
}

impl Source for Recorded {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        Ok(self.blocks.next())
    }
}
