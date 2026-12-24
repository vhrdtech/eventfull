//! The sound reader: a file's best audio stream, the sound of any span resampled to a shape.

pub(crate) mod resample;
mod stream;

use std::path::Path;

use eventfull_sound::{AudioInfo, SoundRead, SoundShape};
use eventfull_time::TickSpan;
use ffmpeg_next::{Packet, Rational, decoder};

use crate::MediaSource;
use crate::error::{FfmpegError, ff};
use crate::pump::PacketKind;
use crate::skip::{OnSkipped, Sent, SkippedPacket, span_of};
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
    pub(crate) sent: Sent,
    on_skipped: Option<OnSkipped>,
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
        let sent = Sent::new(index, PacketKind::Sound, &decoder);
        Ok(Self {
            input,
            index,
            tb,
            decoder,
            sent,
            on_skipped: None,
            info,
            generation,
        })
    }

    /// Open the decoder again on the stream's parameters as they are now; the old one gave all it held.
    pub(crate) fn reopen(&mut self) -> Result<(), FfmpegError> {
        let (decoder, info) =
            open_audio(&self.input, self.index)?.ok_or_else(|| FfmpegError::NoAudio { input: self.input.name.clone() })?;
        (self.decoder, self.info) = (decoder, info);
        self.sent.restart(&self.decoder);
        self.tb = self.input.time_base(self.index);
        self.generation = self.input.generation(self.index);
        Ok(())
    }

    /// Tell `told` of each packet the decoder refuses as invalid data from now on; the read goes on past it.
    ///
    /// Without it such a packet is skipped unsaid. Each read decodes from before its span, and may step back further to
    /// find its start: a packet decoded again is told again. A read from the file's start to its end of which nothing
    /// decodes is an error.
    pub fn on_skipped(&mut self, told: impl FnMut(&SkippedPacket) + Send + 'static) {
        self.on_skipped = Some(Box::new(told));
    }

    /// Send `packet` to the decoder; one it refuses is skipped and told.
    pub(crate) fn send(&mut self, packet: &Packet) -> Result<(), FfmpegError> {
        let span = span_of(packet, self.tb, self.input.clock, None);
        if let Some(skipped) = self.sent.send(&mut self.decoder, packet, span).map_err(ff("decode the audio"))? {
            self.skipped(&skipped);
        }
        Ok(())
    }

    /// Tell the caller of a packet skipped.
    pub(crate) fn skipped(&mut self, packet: &SkippedPacket) {
        if let Some(told) = self.on_skipped.as_mut() {
            told(packet);
        }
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
