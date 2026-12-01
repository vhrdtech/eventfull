//! The sound reader: a file's best audio stream, the sound of any span resampled to a shape.

pub(crate) mod resample;
mod stream;

use std::path::Path;

use eventfull_sound::{AudioInfo, SoundRead, SoundShape};
use eventfull_time::TickSpan;
use ffmpeg_next::{Rational, decoder};

use crate::MediaSource;
use crate::error::FfmpegError;
use crate::source::{Input, open_audio};

pub use self::stream::SoundSpan;

/// A file's sound, open for reading any span on its media clock.
///
/// Tick 0 is the earliest start of the file's video and audio stream, a tick a nanosecond: a
/// [`VideoReader`](crate::VideoReader) of the same file counts the same ticks. Each call to [`sound`](Self::sound)
/// seeks before the span, decodes a pre-roll the resampler fills from, and reads on from there.
pub struct SoundReader {
    pub(crate) input: Input,
    pub(crate) index: usize,
    pub(crate) tb: Rational,
    pub(crate) decoder: decoder::Audio,
    info: AudioInfo,
    /// The generation of the stream's parameters the decoder opened on ([`Input::generation`]).
    pub(crate) generation: u32,
}

impl SoundReader {
    /// Open the sound of the file at `path`; a file of sound only, too.
    pub fn open(path: &Path) -> Result<Self, FfmpegError> {
        Self::open_source(MediaSource::File(path.to_owned()))
    }

    /// Open the sound of `source`: a file, or a caller's packets read where they lie.
    ///
    /// A packet source that is still being written reads as far as it holds packets now, as a file being written
    /// does; where its stream's parameters change, the decoder gives what it holds and opens again on the new ones.
    pub fn open_source(source: MediaSource) -> Result<Self, FfmpegError> {
        let input = Input::open_source(source)?;
        let no_audio = || FfmpegError::NoAudio { input: input.name.clone() };
        let index = input.audio.ok_or_else(no_audio)?;
        let (decoder, info) = open_audio(&input, index)?.ok_or_else(no_audio)?;
        let tb = input.time_base(index);
        let generation = input.generation(index);
        Ok(Self { input, index, tb, decoder, info, generation })
    }

    /// Open the decoder again on the stream's parameters as they are now; the old one gave all it held.
    pub(crate) fn reopen(&mut self) -> Result<(), FfmpegError> {
        let (decoder, info) =
            open_audio(&self.input, self.index)?.ok_or_else(|| FfmpegError::NoAudio { input: self.input.name.clone() })?;
        (self.decoder, self.info) = (decoder, info);
        self.tb = self.input.time_base(self.index);
        self.generation = self.input.generation(self.index);
        Ok(())
    }

    /// The audio stream.
    pub fn info(&self) -> &AudioInfo {
        &self.info
    }

    /// The sound of `span`, resampled to `shape`: sample `k` at `start + k / rate`, silent where the file has no
    /// sound.
    pub fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<SoundSpan<'_>, FfmpegError> {
        SoundSpan::new(self, span, shape)
    }
}

impl SoundRead for SoundReader {
    type Error = FfmpegError;
    type Stream<'r> = SoundSpan<'r>;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<SoundSpan<'_>, FfmpegError> {
        SoundSpan::new(self, span, shape)
    }
}
