//! A sound edit: decoded sound as samples a closure changes, on to a sink.

use eventfull_sound::SoundShape;
use eventfull_time::Tick;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, frame};

use crate::error::{FfmpegError, ff};
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::sound::resample;

/// A frame sink that resamples the sound to a shape and lets a closure change its samples before the sink behind it
/// gets them: a mute, a tone over a range. Video goes on as it is.
///
/// The closure gets the number of the first sample and the samples, 32-bit floats from -1 to 1 with the channels of
/// each sample interleaved. Sample `k` is at `k / rate` of the clock the sound comes on, counted from the first
/// sound's start; where the timestamps jump by more than a fiftieth of a second, the count goes on from the jump.
pub struct SoundEdit<S, F> {
    shape: SoundShape,
    layout: ChannelLayout,
    resampler: Option<resampling::Context>,
    out: frame::Audio,
    samples: Vec<f32>,
    /// The next sample's number, counted from tick 0.
    next: Option<i64>,
    edit: F,
    sink: S,
}

impl<S: FrameSink, F: FnMut(i64, &mut [f32])> SoundEdit<S, F> {
    /// `sink` behind `edit`, the sound resampled to `shape`.
    pub fn new(shape: SoundShape, edit: F, sink: S) -> Self {
        Self {
            shape,
            layout: ChannelLayout::default(i32::from(shape.channels.get())),
            resampler: None,
            out: frame::Audio::empty(),
            samples: Vec::new(),
            next: None,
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

    /// The tick of sample `k`.
    fn tick(&self, k: i64) -> Tick {
        let ns = i128::from(k) * crate::source::NANOS / i128::from(self.shape.rate.get());
        Tick(i64::try_from(ns).unwrap_or(i64::MAX))
    }

    /// Edit the samples the resampler gave and hand them to the sink.
    fn give(&mut self) -> Result<(), FfmpegError> {
        let n = self.out.samples();
        let Some(k) = self.next.filter(|_| n > 0) else {
            return Ok(());
        };
        let channels = usize::from(self.shape.channels.get());
        let bytes = n * channels * 4;
        let at = self.tick(k);
        let data = self.out.data_mut(0).get_mut(..bytes).expect("a packed frame holds its samples");
        self.samples.clear();
        self.samples.extend(data.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
        (self.edit)(k, &mut self.samples);
        for (dst, v) in data.as_chunks_mut::<4>().0.iter_mut().zip(&self.samples) {
            *dst = v.to_ne_bytes();
        }
        self.out.set_rate(self.shape.rate.get());
        self.sink.sound(&DecodedSound::new(&self.out, at.0))?;
        self.next = Some(k + i64::try_from(n).unwrap_or(i64::MAX));
        Ok(())
    }
}

impl<S: FrameSink, F: FnMut(i64, &mut [f32])> FrameSink for SoundEdit<S, F> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        self.sink.video(frame)
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let rate = i128::from(self.shape.rate.get());
        let at = i64::try_from(i128::from(sound.start().0) * rate / crate::source::NANOS).unwrap_or(i64::MAX);
        let jump = i64::from(self.shape.rate.get() / 50);
        if self.next.is_none_or(|k| (at - k).abs() > jump) {
            self.next = Some(at);
        }
        if self.resampler.is_none() {
            let frame = sound.frame;
            let layout = if frame.channel_layout().channels() > 0 {
                frame.channel_layout()
            } else {
                ChannelLayout::default(i32::from(frame.channels()))
            };
            let context = resampling::Context::get(
                frame.format(),
                layout,
                frame.rate(),
                Sample::F32(Layout::Packed),
                self.layout,
                self.shape.rate.get(),
            )
            .map_err(ff("make the audio resampler"))?;
            self.resampler = Some(context);
        }
        let resampler = self.resampler.as_mut().expect("made above when missing");
        resample::run(resampler, Some(sound.frame), &mut self.out)?;
        self.give()
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if let Some(resampler) = self.resampler.as_mut() {
            resample::run(resampler, None, &mut self.out)?;
            self.give()?;
        }
        self.sink.finish(pumped)
    }
}
