//! A close that the disk refused (CORE-277): what is in memory only, until the run is closed again or its data is given up.
//!
//! A run whose tracks have their window in memory ([KeepOnDisk::KeptWhileRecording](eventfull_core::KeepOnDisk::KeptWhileRecording))
//! writes it as it is closed. Where the disk refuses, the run is not closed: it takes no more data, reads on from memory and has no
//! entry of a close. The same close writes the rest once there is room, and only a close that says so in its name loses it.

use eventfull_core::{RunId, TrackId};
use exact_units::Bytes;

use crate::error::StoreError;

/// A close that waits to be tried again, as the disk refused what is in memory only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloseWaits {
    /// The runs that are not closed yet.
    pub runs: Vec<RunId>,
    /// What is left of each track, none for a track that is written whole. Empty once pieces that were tried again in between
    /// left nothing: the next close ends the runs.
    pub tracks: Vec<LeftInMemory>,
}

/// What of one track is in memory only after the disk refused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftInMemory {
    /// The run, or its backfill run for late items.
    pub run: RunId,
    pub track: TrackId,
    pub bytes: Bytes<u64>,
    /// Of [Self::bytes], what kept stretches hold: it is written before anything else.
    pub kept: Bytes<u64>,
    /// Why the disk refused, for people.
    pub why: String,
}

impl CloseWaits {
    /// Bytes left of all tracks.
    pub fn bytes(&self) -> Bytes<u64> {
        Bytes::new(self.tracks.iter().map(|t| t.bytes.get()).sum())
    }
}

impl std::fmt::Display for CloseWaits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (bytes, tracks) = (self.bytes().get(), self.tracks.len());
        write!(f, "not closed yet: {bytes} bytes of {tracks} tracks are in memory only")?;
        self.tracks.first().map_or(Ok(()), |t| write!(f, ", as the disk refused them: {}", t.why))
    }
}

impl std::error::Error for CloseWaits {}

/// What a close does with data that the disk refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnRefused {
    /// It stays in memory, and the close waits to be tried again
    Wait,
    /// It is let go of, as entries say
    Lose,
}

impl From<CloseWaits> for StoreError {
    fn from(waits: CloseWaits) -> Self {
        Self::CloseWaits(Box::new(waits))
    }
}
