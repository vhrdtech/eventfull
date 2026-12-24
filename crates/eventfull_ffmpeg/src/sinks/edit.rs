//! A sound edit: decoded sound as samples a closure changes, on to a sink.

use eventfull_sound::SoundShape;
use eventfull_time::Tick;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::{ChannelLayout, frame};

use super::place::{Placed, Placer};
use crate::error::FfmpegError;
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::skip::SkippedPacket;
use crate::source::NS_PER_S;

/// A frame sink that resamples the sound to a shape and lets a closure change its samples before the sink behind it
/// gets them: a mute, a tone over a range. Video goes on as it is.
///
/// The closure gets the number of the first sample and the samples, 32-bit floats from -1 to 1 with the channels of
/// each sample interleaved. Sample `k` is at `k / rate` of the media clock, placed as a [`RawSound`](crate::RawSound)
/// places it; where the file has no sound, the sink gets none.
pub struct SoundEdit<S, F> {
    placer: Placer,
    out: frame::Audio,
    edit: F,
    sink: S,
}

impl<S: FrameSink, F: FnMut(i64, &mut [f32])> SoundEdit<S, F> {
    /// `sink` behind `edit`, the sound resampled to `shape`.
    pub fn new(shape: SoundShape, edit: F, sink: S) -> Self {
        Self {
            placer: Placer::new(shape),
            out: frame::Audio::empty(),
            edit,
            sink,
        }
    }

    /// The sink.
    pub fn sink(&self) -> &S {
        &self.sink
    }

    /// The sink, the edit dropped.
    pub fn into_sink(self) -> S {
        self.sink
    }
}

/// Edit placed samples with `edit` and hand them to `sink` in `out`, a frame of the placer's shape; silence is not
/// handed on.
fn give<S: FrameSink>(
    shape: SoundShape,
    out: &mut frame::Audio,
    edit: &mut impl FnMut(i64, &mut [f32]),
    sink: &mut S,
    placed: Placed<'_>,
) -> Result<(), FfmpegError> {
    let Placed::Samples { first, values } = placed else {
        return Ok(());
    };
    let k = i64::try_from(first).map_err(|_far| FfmpegError::BadOption { what: "sound" })?;
    edit(k, values);
    let n = values.len() / usize::from(shape.channels.get());
    *out = frame::Audio::new(Sample::F32(Layout::Packed), n, ChannelLayout::default(i32::from(shape.channels.get())));
    out.set_rate(shape.rate.get());
    for (dst, v) in out.data_mut(0).as_chunks_mut::<4>().0.iter_mut().zip(values.iter()) {
        *dst = v.to_ne_bytes();
    }
    let ns = i128::from(first) * NS_PER_S / i128::from(shape.rate.get());
    sink.sound(&DecodedSound::new(out, i64::try_from(ns).unwrap_or(i64::MAX)))
}

impl<S: FrameSink, F: FnMut(i64, &mut [f32])> FrameSink for SoundEdit<S, F> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.sink.video(frame)
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let Self { placer, out, edit, sink } = self;
        let shape = placer.shape();
        placer.sound(sound, &mut |p| give(shape, out, edit, sink, p))
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.placer.span(from, end);
        self.sink.span(from, end)
    }

    fn skipped(&mut self, packet: &SkippedPacket) -> Result<(), FfmpegError> {
        self.sink.skipped(packet)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        let Self { placer, out, edit, sink } = self;
        if pumped.until.is_none() {
            let shape = placer.shape();
            placer.flush(&mut |p| give(shape, out, edit, sink, p))?;
        }
        sink.finish(pumped)
    }
}
