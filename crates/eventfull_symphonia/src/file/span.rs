//! The sound of a span of a file at its own shape, read on from a seek.

use eventfull_sound::{SoundShape, SoundStream};
use eventfull_time::{Tick, TickSpan};

use super::SoundFile;
use crate::{SymphoniaError, TICKS_PER_SECOND};

/// The sound of a span of a [SoundFile] at its own rate and channels; [read](SoundStream::read) fills a buffer.
///
/// Sample `k` is the file's sample nearest to `start + k / rate`. Silence fills before the file's first sample and
/// over a jump in its timestamps; the sound ends at the span's end or the file's.
pub struct FileSpan<'r> {
    file: &'r mut SoundFile,
    start: Tick,
    channels: usize,
    /// Samples in the span.
    total: u64,
    /// Samples delivered.
    next: u64,
    /// Samples of silence to deliver before the file's sample `want`.
    silence: u64,
    /// The file's index of the next sample to deliver after the silence.
    want: u64,
    /// The decoded block, interleaved, and the values of it delivered or dropped.
    block: Vec<f32>,
    taken: usize,
    /// The file's index of the block's sample at `taken`.
    block_at: u64,
    /// The file has no more blocks.
    ended: bool,
}

impl<'r> FileSpan<'r> {
    pub(super) fn new(file: &'r mut SoundFile, span: TickSpan) -> Result<Self, SymphoniaError> {
        let rate = i128::from(file.info.rate.get());
        let start = i128::from(span.start().0);
        let len = i128::from(span.end().0) - start;
        // a span is never reversed, so `len` is not negative
        let total = u64::try_from((len * rate + TICKS_PER_SECOND - 1) / TICKS_PER_SECOND).unwrap_or(u64::MAX);
        let first = (2 * start * rate + TICKS_PER_SECOND).div_euclid(2 * TICKS_PER_SECOND);
        let silence = u64::try_from(-first.min(0)).unwrap_or(u64::MAX).min(total);
        let want = u64::try_from(first.max(0)).unwrap_or(u64::MAX);
        let past_end = file.info.length.is_some_and(|l| i128::from(l.0) * rate <= i128::from(want) * TICKS_PER_SECOND);
        let ended = past_end || !file.seek_to(want)?;
        let channels = usize::from(file.info.channels.get());
        Ok(Self {
            file,
            start: span.start(),
            channels,
            total,
            next: 0,
            silence,
            want,
            block: Vec::new(),
            taken: 0,
            block_at: 0,
            ended,
        })
    }

    /// Fill `out` with the next samples, the channels of each interleaved: the values written, 0 at the end.
    ///
    /// # Panics
    ///
    /// When `out` is shorter than one sample of every channel.
    pub fn read(&mut self, out: &mut [f32]) -> Result<usize, SymphoniaError> {
        assert!(out.len() >= self.channels, "a buffer holds at least one sample of every channel");
        let room = (out.len() / self.channels) as u64;
        let mut got = 0u64;
        while got < room && self.next < self.total {
            let left = (room - got).min(self.total - self.next);
            let at = to_index(got) * self.channels;
            let n = if self.silence > 0 {
                let n = left.min(self.silence);
                out.get_mut(at..at + to_index(n) * self.channels).expect("n is at most the room left").fill(0.0);
                self.silence -= n;
                n
            } else if self.taken < self.block.len() {
                self.copy(out.get_mut(at..).expect("at is inside out"), left)
            } else if self.ended {
                break;
            } else {
                self.decode()?;
                0
            };
            got += n;
            self.next += n;
        }
        Ok(to_index(got) * self.channels)
    }

    /// Deliver up to `left` samples of the block into `out`; samples before `want` are dropped, a jump past it is
    /// silence.
    fn copy(&mut self, out: &mut [f32], left: u64) -> u64 {
        let have = ((self.block.len() - self.taken) / self.channels) as u64;
        if self.block_at < self.want {
            let drop = have.min(self.want - self.block_at);
            self.taken += to_index(drop) * self.channels;
            self.block_at += drop;
            return 0;
        }
        if self.block_at > self.want {
            self.silence = self.block_at - self.want;
            self.want = self.block_at;
            return 0;
        }
        let n = left.min(have);
        let k = to_index(n) * self.channels;
        let from = self.block.get(self.taken..self.taken + k).expect("n is at most what the block holds");
        out.get_mut(..k).expect("n is at most the room left").copy_from_slice(from);
        self.taken += k;
        self.block_at += n;
        self.want += n;
        n
    }

    /// Decode the next block; at the file's end, mark the span ended.
    fn decode(&mut self) -> Result<(), SymphoniaError> {
        match self.file.next_block(&mut self.block)? {
            Some(at) => {
                self.block_at = at;
                self.taken = 0;
            }
            None => self.ended = true,
        }
        Ok(())
    }
}

/// A count of samples that fits a buffer, as an index.
fn to_index(n: u64) -> usize {
    usize::try_from(n).expect("a count of samples in a buffer fits usize")
}

impl SoundStream for FileSpan<'_> {
    type Error = SymphoniaError;

    fn shape(&self) -> SoundShape {
        self.file.info.shape()
    }

    fn start(&self) -> Tick {
        self.start
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, SymphoniaError> {
        FileSpan::read(self, out)
    }
}
