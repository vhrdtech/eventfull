//! The sound of a span, resampled to a given rate and channel count, sample-placed on the media clock.

use std::collections::VecDeque;

use eventfull_sound::{SoundShape, SoundStream};
use eventfull_time::{Tick, TickSpan, Ticks};
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as SampleLayout;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, Packet, frame};

use super::{SoundReader, resample};
use crate::error::{FfmpegError, ff};
use crate::skip::Received;
use crate::source::{Follow, NS_PER_S, seek_target};

/// The sound decoded before a span's start and dropped: a decoder's first frames after a seek lack the overlap
/// of the frame before them (AAC needs one frame, Opus 80 ms), and the resampler's filter fills from them.
const PREROLL: Ticks = Ticks(200_000_000);

/// The largest step between where a frame starts and where the frame before it ended that still counts as
/// continuous; a larger one is a gap, silent in the output, and a larger overlap starts the output again there.
const GAP: Ticks = Ticks(20_000_000);

/// Queued sound: silence, then samples.
#[derive(Debug, Default)]
struct Chunk {
    /// Samples of silence before `values`.
    silence: u64,
    /// Samples, interleaved, from `taken` on.
    values: Vec<f32>,
    taken: usize,
}

/// Where the resampler's output starts on the media clock.
#[derive(Debug, Clone, Copy)]
struct Anchor {
    /// The start of the first input frame since the resampler started, in ns.
    t0: i64,
    /// Samples the resampler has given since then.
    out: u64,
    /// Where the last input frame ended, in ns.
    in_end: i64,
}

/// The sound of a span, read on from a seek; [`read`](Self::read) fills a buffer.
///
/// Sample `k` is the sound at `start + k / rate`. Silence fills where the file has no sound: before its first
/// frame and over a jump in its timestamps. The sound ends at the span's end, or where the file's sound ends.
pub struct SoundSpan<'r> {
    reader: &'r mut SoundReader,
    shape: SoundShape,
    start: i64,
    rate: u32,
    channels: usize,
    layout: ChannelLayout,
    /// Samples in the span.
    total: u64,
    /// Samples delivered.
    next: u64,
    /// Sound decoded and not delivered yet, in order.
    queue: VecDeque<Chunk>,
    /// Samples in `queue`.
    queued: u64,
    resampler: Option<resampling::Context>,
    anchor: Option<Anchor>,
    resampled: frame::Audio,
    /// The frame the seek read first.
    pending: Option<(frame::Audio, i64)>,
    scratch: frame::Audio,
    packet: Packet,
    /// The decoder has been told the file ended.
    drained: bool,
    /// The seek went back to the file's first packet.
    from_start: bool,
    /// No more sound comes: the decoder is empty, or the span is covered.
    ended: bool,
    /// A packet on parameters newer than the decoder's, sent once the old decoder gave what it held.
    deferred: Option<Packet>,
}

impl<'r> SoundSpan<'r> {
    pub(super) fn new(reader: &'r mut SoundReader, span: TickSpan, shape: SoundShape) -> Result<Self, FfmpegError> {
        let rate = shape.rate.get();
        let len = i128::from(span.end().0) - i128::from(span.start().0);
        // a span is never reversed, so `len` is not negative
        let total = u64::try_from((len * i128::from(rate) + NS_PER_S - 1) / NS_PER_S).unwrap_or(u64::MAX);
        let mut audio = Self {
            reader,
            shape,
            start: span.start().0,
            rate,
            channels: usize::from(shape.channels.get()),
            layout: ChannelLayout::default(i32::from(shape.channels.get())),
            total,
            next: 0,
            queue: VecDeque::new(),
            queued: 0,
            resampler: None,
            anchor: None,
            resampled: frame::Audio::empty(),
            pending: None,
            scratch: frame::Audio::empty(),
            packet: Packet::empty(),
            drained: false,
            from_start: false,
            ended: false,
            deferred: None,
        };
        audio.seek()?;
        Ok(audio)
    }

    /// Seek so the first frame read starts at least [`PREROLL`] before the span, or is the file's first.
    fn seek(&mut self) -> Result<(), FfmpegError> {
        for tries in 0.. {
            let target = seek_target(self.start, PREROLL.0, tries);
            self.reader.input.seek(target)?;
            self.reader.decoder.flush();
            self.reader.sent.begin(&self.reader.decoder);
            self.from_start = target <= 0;
            self.drained = false;
            self.deferred = None;
            let first = self.pull()?;
            if first.as_ref().is_some_and(|(_, t)| *t > self.start - PREROLL.0) && target > 0 {
                continue;
            }
            self.pending = first;
            break;
        }
        Ok(())
    }

    /// The next decoded frame and its start in ns.
    fn pull(&mut self) -> Result<Option<(frame::Audio, i64)>, FfmpegError> {
        if let Some(p) = self.pending.take() {
            return Ok(Some(p));
        }
        let r = &mut *self.reader;
        let clock = r.input.clock;
        loop {
            let received = r.sent.receive(&mut r.decoder, &mut self.scratch);
            if let Received::Skipped(skipped) = received {
                r.skipped(&skipped);
                continue;
            }
            if matches!(received, Received::Frame) {
                let mut frame = frame::Audio::empty();
                std::mem::swap(&mut frame, &mut self.scratch);
                let Some(ts) = frame.timestamp().or_else(|| frame.pts()) else {
                    continue;
                };
                return Ok(Some((frame, clock.at(ts, r.tb))));
            }
            if let Some(packet) = self.deferred.take() {
                r.reopen()?;
                r.send(&packet)?;
                continue;
            }
            if self.drained {
                if self.from_start {
                    r.sent.undecoded()?;
                }
                return Ok(None);
            }
            if !r.input.read(&mut self.packet, Follow::No)? {
                r.sent.end(&mut r.decoder).map_err(ff("decode the audio"))?;
                self.drained = true;
            } else if self.packet.stream() == r.index && r.input.generation(r.index) != r.generation {
                // the old decoder gives what it holds, then the packet goes to a new one
                r.sent.end(&mut r.decoder).map_err(ff("decode the audio"))?;
                self.deferred = Some(std::mem::replace(&mut self.packet, Packet::empty()));
            } else if self.packet.stream() == r.index {
                r.send(&self.packet)?;
            }
        }
    }

    /// Fill `out` with the next samples, the channels of each interleaved: the values written, 0 at the end.
    ///
    /// # Panics
    ///
    /// When `out` is shorter than one sample of every channel.
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize, FfmpegError> {
        assert!(out.len() >= self.channels, "a buffer holds at least one sample of every channel");
        let want = (out.len() / self.channels) as u64;
        let mut got = 0u64;
        while got < want && self.next < self.total {
            let room = (want - got).min(self.total - self.next);
            let at = usize::try_from(got).expect("a buffer's length fits usize") * self.channels;
            let n = if let Some(chunk) = self.queue.front_mut() {
                let n = if chunk.silence > 0 {
                    let n = room.min(chunk.silence);
                    let k = usize::try_from(n).expect("n is at most the buffer's length") * self.channels;
                    out.get_mut(at..at + k).expect("n is at most the room left").fill(0.0);
                    chunk.silence -= n;
                    n
                } else {
                    let n = room.min(((chunk.values.len() - chunk.taken) / self.channels) as u64);
                    let k = usize::try_from(n).expect("n is at most the buffer's length") * self.channels;
                    let from = chunk.values.get(chunk.taken..chunk.taken + k).expect("n is at most what is queued");
                    out.get_mut(at..at + k).expect("n is at most the room left").copy_from_slice(from);
                    chunk.taken += k;
                    n
                };
                if chunk.silence == 0 && chunk.taken == chunk.values.len() {
                    self.queue.pop_front();
                }
                self.queued -= n;
                n
            } else if self.ended {
                break;
            } else {
                self.fill()?;
                0
            };
            got += n;
            self.next += n;
        }
        Ok(usize::try_from(got).expect("a buffer's length fits usize") * self.channels)
    }

    /// Decode the next frame into the queue; at the file's end, the resampler's last samples.
    fn fill(&mut self) -> Result<(), FfmpegError> {
        let Some((mut frame, t)) = self.pull()? else {
            self.flush()?;
            self.ended = true;
            return Ok(());
        };
        if let Some(anchor) = self.anchor
            && (t - anchor.in_end).abs() > GAP.0
        {
            self.flush()?;
            self.resampler = None;
            self.anchor = None;
        }
        if frame.channel_layout().is_empty() {
            // a plain WAV's frame carries its channel count with an unspecified order (no channel mask): give it
            // the default layout for that count, so the resampler is built from, and fed, a layout it can place
            // channels from; left unspecified, swr takes each frame's layout as changed from the one before it
            frame.set_channel_layout(ChannelLayout::default(i32::from(frame.channels())));
        }
        if self.resampler.is_none() {
            let layout = frame.channel_layout();
            let context =
                resampling::Context::get(frame.format(), layout, frame.rate(), Sample::F32(SampleLayout::Packed), self.layout, self.rate)
                    .map_err(ff("make the audio resampler"))?;
            self.resampler = Some(context);
            self.anchor = Some(Anchor { t0: t, out: 0, in_end: t });
        }
        let resampler = self.resampler.as_mut().expect("made above when missing");
        resample::run(resampler, Some(&frame), &mut self.resampled)?;
        let in_ns = i128::from(frame.samples() as u64) * NS_PER_S / i128::from(frame.rate().max(1));
        let anchor = self.anchor.as_mut().expect("set with the resampler");
        anchor.in_end = t.saturating_add(i64::try_from(in_ns).unwrap_or(i64::MAX));
        self.place();
        Ok(())
    }

    /// Put the resampler's remaining samples into the queue.
    fn flush(&mut self) -> Result<(), FfmpegError> {
        if let Some(resampler) = self.resampler.as_mut() {
            resample::run(resampler, None, &mut self.resampled)?;
            self.place();
        }
        Ok(())
    }

    /// Queue the resampled frame's samples at their place in the span, silence before them where they start late.
    fn place(&mut self) {
        let n = self.resampled.samples() as u64;
        let Some(anchor) = self.anchor.as_mut() else {
            return;
        };
        if n == 0 {
            return;
        }
        let first = (i128::from(anchor.t0) - i128::from(self.start)) * i128::from(self.rate);
        let k0 = first.div_euclid(NS_PER_S) + i128::from(first.rem_euclid(NS_PER_S) * 2 >= NS_PER_S) + i128::from(anchor.out);
        anchor.out += n;
        let tail = i128::from(self.next) + i128::from(self.queued);
        let silence = u64::try_from((k0 - tail).max(0)).expect("not negative");
        let skip = u64::try_from((tail - k0).max(0)).unwrap_or(u64::MAX).min(n);
        let k_from = k0.max(tail);
        let keep = u64::try_from((i128::from(self.total) - k_from).max(0)).unwrap_or(0).min(n - skip);
        let (from, to) = (
            usize::try_from(skip).expect("a frame's samples fit usize") * self.channels,
            usize::try_from(skip + keep).expect("a frame's samples fit usize") * self.channels,
        );
        let values = self
            .resampled
            .data(0)
            .get(from * 4..to * 4)
            .expect("a packed frame holds its samples")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_ne_bytes(*b))
            .collect();
        let silence = silence.min(u64::try_from((i128::from(self.total) - tail).max(0)).unwrap_or(0));
        self.queued += silence + keep;
        self.queue.push_back(Chunk { silence, values, taken: 0 });
        if k0 + i128::from(n) >= i128::from(self.total) {
            self.ended = true;
        }
    }
}

impl SoundStream for SoundSpan<'_> {
    type Error = FfmpegError;

    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self) -> Tick {
        Tick(self.start)
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, FfmpegError> {
        SoundSpan::read(self, out)
    }
}
