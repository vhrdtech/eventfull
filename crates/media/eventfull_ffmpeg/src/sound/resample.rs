//! A resampler run into an output frame large enough for every sample it has ready.
//!
//! ffmpeg-next's `run` sizes its output frame once, from the first input, and keeps it; a resampler whose output
//! rate is above its input's then holds back more samples on every call. Its `flush` answers `None` once nothing is
//! left, so the answer does not say whether the last call gave samples. Here each call gets a fresh frame with room
//! for all of them, and the caller reads how many came from the frame.

use ffmpeg_next::frame;
use ffmpeg_next::software::resampling;

use crate::error::{FfmpegError, ff};

/// Room beyond the samples the input and the delay make: the filter's rounding.
const SLACK: usize = 32;

/// Resample `input` into `out`, or with `None` flush what the resampler holds; `out.samples()` says how many came.
pub(crate) fn run(resampler: &mut resampling::Context, input: Option<&frame::Audio>, out: &mut frame::Audio) -> Result<(), FfmpegError> {
    let (from, to) = (resampler.input().rate.max(1), resampler.output().rate);
    let held = resampler.delay().map_or(0, |d| usize::try_from(d.output).unwrap_or(0));
    let incoming = input.map_or(0, |f| {
        usize::try_from(u64::try_from(f.samples()).unwrap_or(u64::MAX) * u64::from(to) / u64::from(from)).unwrap_or(usize::MAX)
    });
    let room = incoming.saturating_add(held).saturating_add(SLACK);
    let definition = resampler.output();
    *out = frame::Audio::new(definition.format, room, definition.channel_layout);
    match input {
        Some(f) => resampler.run(f, out).map_err(ff("resample the audio"))?,
        None => resampler.flush(out).map_err(ff("resample the audio"))?,
    };
    Ok(())
}
