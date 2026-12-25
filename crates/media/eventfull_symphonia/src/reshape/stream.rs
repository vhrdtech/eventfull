//! The sound of a span read from a source at its own shape, mixed and resampled to another.

use eventfull_sound::{SoundShape, SoundStream};
use eventfull_time::{Tick, TickSpan};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, Resampler};

use super::mix::mix;
use super::{CHUNK, ReshapeError};
use crate::{TICKS_PER_SECOND, div_ceil};

/// The resampler of a [Reshaped] stream and what it has been fed.
struct Resampling {
    resampler: Async<f32>,
    /// The resampler's output samples still to drop before sample 0.
    skip: u64,
    /// The source's samples read since its start.
    fed: u64,
    /// The source's start, its rate and the span's start: where the sound ends once the source ends.
    inner_start: i128,
    rate_in: i128,
    /// One call's input, at the resampler's channels.
    chunk: Vec<f32>,
}

/// The sound of a span read through a [Reshape](super::Reshape); [read](SoundStream::read) fills a buffer.
pub struct Reshaped<S> {
    inner: S,
    shape: SoundShape,
    start: Tick,
    ch_in: usize,
    ch_mid: usize,
    ch_out: usize,
    /// Samples in the span; less once the source ends early.
    total: u64,
    /// Samples delivered.
    next: u64,
    resampling: Option<Resampling>,
    /// The source's samples as read.
    raw: Vec<f32>,
    /// Resampled samples at the resampler's channels, and the values of them delivered.
    staged: Vec<f32>,
    staged_len: usize,
    taken: usize,
    /// The source gave its last sample.
    inner_ended: bool,
}

impl<S: SoundStream> Reshaped<S> {
    /// The sound of `span` from a source at the same rate: only the channels change.
    pub(super) fn direct(inner: S, span: TickSpan, shape: SoundShape) -> Self {
        Self::new(inner, span, shape, None)
    }

    /// The sound of `span` through `resampler`, from a source read from before the span; the first `skip` samples
    /// it gives are dropped.
    pub(super) fn resampled(inner: S, span: TickSpan, shape: SoundShape, resampler: Async<f32>, skip: u64) -> Self {
        let ch_mid = resampler.nbr_channels();
        let staged = vec![0.0; resampler.output_frames_max() * ch_mid];
        let resampling = Resampling {
            resampler,
            skip,
            fed: 0,
            inner_start: i128::from(inner.start().0),
            rate_in: i128::from(inner.shape().rate.get()),
            chunk: vec![0.0; CHUNK * ch_mid],
        };
        let mut s = Self::new(inner, span, shape, Some(resampling));
        s.staged = staged;
        s
    }

    fn new(inner: S, span: TickSpan, shape: SoundShape, resampling: Option<Resampling>) -> Self {
        let rate = i128::from(shape.rate.get());
        let len = i128::from(span.end().0) - i128::from(span.start().0);
        // a span is never reversed, so `len` is not negative
        let total = u64::try_from((len * rate + TICKS_PER_SECOND - 1) / TICKS_PER_SECOND).unwrap_or(u64::MAX);
        let ch_in = usize::from(inner.shape().channels.get());
        let ch_out = usize::from(shape.channels.get());
        Self {
            inner,
            shape,
            start: span.start(),
            ch_in,
            ch_mid: ch_in.min(ch_out),
            ch_out,
            total,
            next: 0,
            resampling,
            raw: Vec::new(),
            staged: Vec::new(),
            staged_len: 0,
            taken: 0,
            inner_ended: false,
        }
    }

    /// Fill `out` with the next samples, the channels of each interleaved: the values written, 0 at the end.
    ///
    /// # Panics
    ///
    /// When `out` is shorter than one sample of every channel.
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize, ReshapeError<S::Error>> {
        assert!(out.len() >= self.ch_out, "a buffer holds at least one sample of every channel");
        if self.resampling.is_none() {
            return self.read_direct(out);
        }
        let room = out.len() / self.ch_out;
        let mut got = 0;
        while got < room && self.next < self.total {
            if self.taken < self.staged_len {
                let n = (room - got).min((self.staged_len - self.taken) / self.ch_mid).min(to_index(self.total - self.next));
                let src = self.staged.get(self.taken..self.taken + n * self.ch_mid).expect("n is at most what is staged");
                let dst = out.get_mut(got * self.ch_out..(got + n) * self.ch_out).expect("n is at most the room left");
                mix(src, self.ch_mid, dst, self.ch_out);
                self.taken += n * self.ch_mid;
                got += n;
                self.next += n as u64;
            } else {
                self.resample()?;
            }
        }
        Ok(got * self.ch_out)
    }

    /// Read the source straight into `out`, mixing its channels.
    fn read_direct(&mut self, out: &mut [f32]) -> Result<usize, ReshapeError<S::Error>> {
        let room = out.len() / self.ch_out;
        self.raw.resize(room * self.ch_in, 0.0);
        let n = self.inner.read(&mut self.raw).map_err(ReshapeError::Source)? / self.ch_in;
        let src = self.raw.get(..n * self.ch_in).expect("the source writes at most the buffer");
        mix(src, self.ch_in, out, self.ch_out);
        Ok(n * self.ch_out)
    }

    /// Feed the resampler one chunk of the source, silence past its end, and stage what it gives.
    fn resample(&mut self) -> Result<(), ReshapeError<S::Error>> {
        let r = self.resampling.as_mut().expect("resample runs only with a resampler");
        let mut have = 0;
        while have < CHUNK && !self.inner_ended {
            self.raw.resize((CHUNK - have) * self.ch_in, 0.0);
            let n = self.inner.read(&mut self.raw).map_err(ReshapeError::Source)? / self.ch_in;
            if n == 0 {
                self.inner_ended = true;
                break;
            }
            let src = self.raw.get(..n * self.ch_in).expect("the source writes at most the buffer");
            let dst = r.chunk.get_mut(have * self.ch_mid..(have + n) * self.ch_mid).expect("n is at most the chunk left");
            mix(src, self.ch_in, dst, self.ch_mid);
            have += n;
        }
        r.fed += have as u64;
        if self.inner_ended {
            r.chunk.get_mut(have * self.ch_mid..).expect("have is inside the chunk").fill(0.0);
            self.total = self.total.min(sound_end(r, self.start, self.shape));
        }
        let input = InterleavedSlice::new(&r.chunk, self.ch_mid, CHUNK).expect("the chunk holds CHUNK samples");
        let frames = self.staged.len() / self.ch_mid;
        let mut output = InterleavedSlice::new_mut(&mut self.staged, self.ch_mid, frames).expect("staged holds its frames");
        let (_, n) = r.resampler.process_into_buffer(&input, &mut output, None).map_err(ReshapeError::Resample)?;
        let drop = to_index(r.skip.min(n as u64));
        r.skip -= drop as u64;
        self.staged_len = n * self.ch_mid;
        self.taken = drop * self.ch_mid;
        Ok(())
    }
}

/// Samples of the span before the source's sound ends, from the samples it was fed.
fn sound_end(r: &Resampling, start: Tick, shape: SoundShape) -> u64 {
    let rate_out = i128::from(shape.rate.get());
    let end = r.inner_start + div_ceil(i128::from(r.fed) * TICKS_PER_SECOND, r.rate_in);
    let samples = div_ceil((end - i128::from(start.0)) * rate_out, TICKS_PER_SECOND);
    u64::try_from(samples.max(0)).unwrap_or(u64::MAX)
}

/// A count of samples that fits a buffer, as an index.
fn to_index(n: u64) -> usize {
    usize::try_from(n).expect("a count of samples in a buffer fits usize")
}

impl<S: SoundStream> SoundStream for Reshaped<S> {
    type Error = ReshapeError<S::Error>;

    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self) -> Tick {
        self.start
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Self::Error> {
        Self::read(self, out)
    }
}
