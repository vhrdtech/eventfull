//! A mux: encoded video and sound in one file.

use std::path::Path;
use std::time::Duration;

use eventfull_time::Tick;

use super::out::{FileStream, Setup};
use super::sound::SoundPart;
use super::video::{VideoPart, stretches};
use super::{Encoded, Muxed};
use crate::error::FfmpegError;
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::{SoundEncoderOptions, VideoEncoderOptions};

/// The longest sound a mux holds while it waits for its first video frame, which gives the video stream's size: the
/// file's header lists every stream, so nothing is written before it. Sound and video start together in a file;
/// a longer wait is a file whose video starts late, refused with [`FfmpegError::VideoLate`].
const SOUND_AHEAD_MAX: Duration = Duration::from_secs(10);

/// How a mux writes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MuxOptions {
    /// The video's encoder.
    pub video: VideoEncoderOptions,
    /// The sound's encoder; `None` writes no sound.
    pub sound: Option<SoundEncoderOptions>,
}

/// A mux: the video encoded as a [`VideoEncoder`](crate::VideoEncoder) does and the sound as a
/// [`SoundEncoder`](crate::SoundEncoder) does, both into one file whose extension names the container.
///
/// The video stream opens at the first frame, which gives the source's size; the sound before it is held, at most
/// ten seconds of it. Without video frames the file holds the sound alone.
pub struct Mux {
    muxed: Muxed,
    setup: Setup,
    video: VideoEncoderOptions,
    open: Option<(VideoPart, FileStream)>,
    sound: Option<(SoundPart, FileStream)>,
    /// The span of a read from a keyframe, for the video once it opens.
    span: Option<(Tick, Tick)>,
    finished: bool,
}

/// Where a part's packets go: `stream`'s lane of `muxed`; a stream's first parameters are added as `added`.
fn into_file(
    muxed: &mut Muxed,
    stream: Option<&FileStream>,
    added: &mut Option<FileStream>,
    encoded: Encoded<'_>,
) -> Result<(), FfmpegError> {
    match (stream, encoded) {
        (Some(s), e) => s.take(muxed, &e),
        (None, Encoded::Stream(s)) => {
            *added = Some(FileStream::add(muxed, &s)?);
            Ok(())
        }
        (None, Encoded::Packet(_)) => Err(FfmpegError::BadOption { what: "stream" }),
    }
}

impl Mux {
    /// A mux into `path`; the encoders are checked now.
    pub fn create(path: &Path, options: MuxOptions) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        VideoPart::check(&options.video)?;
        let (mut muxed, global) = Muxed::create(path)?;
        let setup = if global { Setup::Apart } else { Setup::InKeyframes };
        let sound = match &options.sound {
            Some(o) => {
                let mut added = None;
                let part = SoundPart::create(o, setup, &mut |e| into_file(&mut muxed, None, &mut added, e))?;
                Some((part, added.ok_or(FfmpegError::BadOption { what: "sound" })?))
            }
            None => None,
        };
        Ok(Self {
            muxed,
            setup,
            video: options.video,
            open: None,
            sound,
            span: None,
            finished: false,
        })
    }

    /// Video frames written: slots at a rate, frames at every frame.
    pub fn frames(&self) -> u64 {
        self.open.as_ref().map_or(0, |(v, _)| v.frames())
    }

    /// Samples per channel of sound placed.
    pub fn samples(&self) -> u64 {
        self.sound.as_ref().map_or(0, |(s, _)| s.samples())
    }
}

impl FrameSink for Mux {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let Self { muxed, setup, video, open, sound, span, .. } = self;
        if open.is_none() {
            let mut added = None;
            let mut part = VideoPart::open(video, frame, *setup, &mut |e| into_file(muxed, None, &mut added, e))?;
            if let Some((from, end)) = *span {
                part.span(from, end);
            }
            muxed.header()?;
            *open = Some((part, added.ok_or(FfmpegError::BadOption { what: "video" })?));
            if let Some((part, stream)) = sound.as_mut() {
                part.flush_held(&mut |e| stream.take(muxed, &e))?;
            }
        }
        let (part, stream) = open.as_mut().expect("opened above when missing");
        part.video(frame, &mut |e| stream.take(muxed, &e))
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let Self { muxed, open, sound: part, .. } = self;
        let Some((part, stream)) = part.as_mut() else {
            return Ok(());
        };
        if open.is_some() {
            return part.sound(sound, Some(&mut |e| stream.take(muxed, &e)));
        }
        part.sound(sound, None)?;
        if part.held() > SOUND_AHEAD_MAX.as_secs() * u64::from(part.rate()) {
            return Err(FfmpegError::VideoLate { at: sound.start().0 });
        }
        Ok(())
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.span = Some((from, end));
        if let Some((part, _)) = self.open.as_mut() {
            part.span(from, end);
        }
        if let Some((part, _)) = self.sound.as_mut() {
            part.span(from, end);
        }
        Ok(stretches(self.video.restart, from, end).1)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        let Self { muxed, open, sound, .. } = self;
        match open.as_mut() {
            Some((part, stream)) => part.finish(pumped.video_end, &mut |e| stream.take(muxed, &e))?,
            None => muxed.header()?,
        }
        if let Some((part, stream)) = sound.as_mut() {
            part.finish(pumped, &mut |e| stream.take(muxed, &e))?;
        }
        muxed.trailer()
    }
}
