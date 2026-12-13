//! Decoded sound placed on a grid of samples from tick 0: resampled to a shape, sample `k` at `k / rate`.

use eventfull_sound::SoundShape;
use eventfull_time::Tick;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, frame};

use crate::error::{FfmpegError, ff};
use crate::pump::{DecodedSound, trim};
use crate::sound::resample;
use crate::source::NS_PER_S;

/// Sound placed: silence or samples, each from the number of its first sample on the grid.
pub(super) enum Placed<'a> {
    /// `count` samples of silence per channel.
    Silence { first: u64, count: u64 },
    /// Samples, the channels of each interleaved: 32-bit floats from -1 to 1.
    Samples { first: u64, values: &'a mut [f32] },
}

/// Where placed sound goes.
pub(super) type Give<'g> = dyn FnMut(Placed<'_>) -> Result<(), FfmpegError> + 'g;

/// A resampler running over sound that goes on without a jump.
struct Running {
    context: resampling::Context,
    /// The input's rate.
    rate: u32,
    /// The input sample it takes next, on the input's grid from tick 0.
    next_in: i64,
    /// The output sample it gives next.
    next_out: i64,
}

/// Decoded sound resampled to a shape and placed on its grid of samples from tick 0.
///
/// Input sample `n` of a frame starting at `t` is sample `round(t * rate_in) + n` of the input's grid. A resampler
/// starts at an input sample whose time is a whole number of output samples, the start of the resampler's period:
/// it gives the same samples there whatever came before, once its filter has filled. A frame within a fiftieth
/// of a second of where the input left off goes on through the same resampler; a later one, or the first, starts
/// a fresh one, the old one's tail flushed first. Silence fills the samples no sound reaches, from the window's
/// start.
///
/// Only the samples in the window are given out: from tick 0 to the end, or the span a read from a keyframe gives.
pub(super) struct Placer {
    shape: SoundShape,
    running: Option<Running>,
    resampled: frame::Audio,
    values: Vec<f32>,
    /// The sample given out next.
    written: u64,
    /// The first sample past the window.
    end: u64,
}

impl Placer {
    pub(super) fn new(shape: SoundShape) -> Self {
        Self {
            shape,
            running: None,
            resampled: frame::Audio::empty(),
            values: Vec::new(),
            written: 0,
            end: u64::MAX,
        }
    }

    /// The rate it writes.
    pub(super) fn rate(&self) -> u32 {
        self.shape.rate.get()
    }

    /// The default layout of the shape's channels; built where used, as FFmpeg's layout holds a pointer and is not
    /// `Send`.
    pub(super) fn layout(&self) -> ChannelLayout {
        ChannelLayout::default(i32::from(self.shape.channels.get()))
    }

    /// The sample given out next: samples per channel given, counted from tick 0.
    pub(super) fn written(&self) -> u64 {
        self.written
    }

    /// The shape it writes.
    pub(super) fn shape(&self) -> SoundShape {
        self.shape
    }

    /// Give out only the samples from `from` to `end`: from the first sample at or after each.
    pub(super) fn span(&mut self, from: Tick, end: Tick) {
        let rate = i128::from(self.rate());
        let at = |t: Tick| {
            let ns = i128::from(t.0) * rate;
            u64::try_from(ns.div_euclid(NS_PER_S) + i128::from(ns.rem_euclid(NS_PER_S) != 0)).unwrap_or(0)
        };
        self.written = self.written.max(at(from));
        self.end = at(end).max(self.written);
    }

    /// Take `sound`: what it places goes to `give`.
    pub(super) fn sound(&mut self, sound: &DecodedSound<'_>, give: &mut Give<'_>) -> Result<(), FfmpegError> {
        let frame = sound.frame;
        let rate = frame.rate();
        if rate == 0 || frame.samples() == 0 {
            return Ok(());
        }
        let at = (i128::from(sound.start().0) * i128::from(rate) * 2 + NS_PER_S).div_euclid(2 * NS_PER_S);
        let at = i64::try_from(at).map_err(|_far| FfmpegError::Range { at: sound.start().0 })?;
        let goes_on = self.running.as_ref().is_some_and(|r| r.rate == rate && at - r.next_in <= i64::from(rate / 50));
        let cut;
        let input = if goes_on {
            frame
        } else {
            self.flush(give)?;
            let period = i64::from(rate / gcd(rate, self.rate()));
            let start = at.div_euclid(period) * period + if at.rem_euclid(period) == 0 { 0 } else { period };
            let skip = usize::try_from(start - at).expect("the period's start is at or after the frame's");
            if skip >= frame.samples() {
                return Ok(());
            }
            let layout = if frame.channel_layout().channels() > 0 {
                frame.channel_layout()
            } else {
                ChannelLayout::default(i32::from(frame.channels()))
            };
            let context = resampling::Context::get(frame.format(), layout, rate, Sample::F32(Layout::Packed), self.layout(), self.rate())
                .map_err(ff("make the audio resampler"))?;
            let next_out = i64::try_from(i128::from(start) * i128::from(self.rate()) / i128::from(rate))
                .map_err(|_far| FfmpegError::Range { at: sound.start().0 })?;
            self.running = Some(Running { context, rate, next_in: start, next_out });
            if skip == 0 {
                frame
            } else {
                cut = trim(frame, skip, frame.samples());
                &cut
            }
        };
        let running = self.running.as_mut().expect("running: kept on or started above");
        resample::run(&mut running.context, Some(input), &mut self.resampled)?;
        running.next_in += i64::try_from(input.samples()).unwrap_or(i64::MAX);
        self.give(give)
    }

    /// The sound ended: the resampler's tail goes to `give`.
    pub(super) fn flush(&mut self, give: &mut Give<'_>) -> Result<(), FfmpegError> {
        let Some(running) = self.running.as_mut() else {
            return Ok(());
        };
        resample::run(&mut running.context, None, &mut self.resampled)?;
        self.give(give)?;
        self.running = None;
        Ok(())
    }

    /// Give the resampled samples, from the running resampler's next output, with the silence before them; only
    /// what falls in the window.
    fn give(&mut self, give: &mut Give<'_>) -> Result<(), FfmpegError> {
        let running = self.running.as_mut().expect("a resampler gave the samples");
        let n = self.resampled.samples();
        let first = running.next_out;
        running.next_out += i64::try_from(n).unwrap_or(i64::MAX);
        let last = running.next_out;
        let channels = usize::from(self.shape.channels.get());
        // silence from the window's next sample to the first one given here
        let lo = u64::try_from(first).unwrap_or(0).min(self.end);
        if lo > self.written {
            give(Placed::Silence { first: self.written, count: lo - self.written })?;
            self.written = lo;
        }
        let hi = u64::try_from(last).unwrap_or(0).min(self.end);
        if hi <= self.written {
            return Ok(());
        }
        let skip = usize::try_from(i128::from(self.written) - i128::from(first)).expect("the window's next sample is in the frame");
        let keep = usize::try_from(hi - self.written).expect("a frame's samples fit usize");
        let bytes = self.resampled.data(0).get(..n * channels * 4).expect("a packed frame holds its samples");
        let floats = bytes.as_chunks::<4>().0.get(skip * channels..(skip + keep) * channels).expect("in the frame");
        self.values.clear();
        self.values.extend(floats.iter().map(|b| f32::from_ne_bytes(*b)));
        give(Placed::Samples { first: self.written, values: &mut self.values })?;
        self.written = hi;
        Ok(())
    }
}

/// The greatest common divisor of two rates.
fn gcd(a: u32, b: u32) -> u32 {
    let (mut a, mut b) = (a, b);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}
