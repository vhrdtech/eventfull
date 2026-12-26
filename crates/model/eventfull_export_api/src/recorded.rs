//! Samples that come as recorded blocks.

use eventfull_feed_api::RunId;
use shrink_wrap::prelude::*;

use crate::JobId;

/// Where the samples of a track are in the feed, and what is taken of them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Recorded<'i> {
    /// Whether a channel is one number or an I/Q pair. The element of the recorded track says it.
    pub parts: Parts,
    /// The channels a recorded frame holds.
    pub held: u16,
    /// Which of them are written, rising: one for each channel of the shape.
    pub picked: RefVec<'i, u16>,
    /// Whether the numbers go out scaled to 64-bit floats, each by the scale it was recorded with: they have no one exact
    /// scale.
    pub is_scaled: bool,
    /// The parts of runs, one after the other in time. At most [INPUTS_MAX](crate::INPUTS_MAX).
    pub inputs: RefVec<'i, RecordedInput>,
}

/// What a channel holds in each frame.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Parts {
    /// One number.
    Real,
    /// Two numbers: in phase, then quadrature.
    Iq,
}

impl Parts {
    /// The numbers of a channel in one frame; none for a kind this version does not know.
    pub const fn count(self) -> Option<usize> {
        match self {
            Self::Real => Some(1),
            Self::Iq => Some(2),
            Self::Unknown(_) => None,
        }
    }
}

/// Samples of one run, in the order they were recorded.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct RecordedInput {
    /// The first item taken.
    pub first_item: u64,
    /// The item after the last one taken.
    pub end_item: u64,
    /// The ticks to add to the run's clock to stand on the clock of the track.
    pub shift: i64,
}

/// The bits of a run's number that hold the input.
const INPUT_BITS: u32 = 32;

/// The output run of the attach that brings input `input` of the export `job`, counted over all its tracks.
pub const fn feed_run(job: JobId, input: u32) -> RunId {
    RunId {
        record: [0; 16],
        nonce: ((job.0 as u64) << INPUT_BITS) | input as u64,
    }
}

/// The export and the input of `run`; none where [feed_run] did not make it.
pub fn job_of(run: &RunId) -> Option<(JobId, u32)> {
    let job = u32::try_from(run.nonce >> INPUT_BITS).ok()?;
    let input = u32::try_from(run.nonce & u64::from(u32::MAX)).ok()?;
    (run.record == [0; 16]).then_some((JobId(job), input))
}
