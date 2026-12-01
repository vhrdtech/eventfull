//! A mux: encoded video and sound in one file.

use std::path::Path;

use super::Muxed;
use super::sound::SoundPart;
use super::video::VideoPart;
use crate::error::FfmpegError;
use crate::pump::{DecodedSound, DecodedVideo, FrameSink, Pumped};
use crate::{SoundEncoderOptions, VideoEncoderOptions};

/// The longest sound a mux holds while it waits for its first video frame, which gives the video stream's size: the
/// file's header lists every stream, so nothing is written before it. Sound and video start together in a file;
/// a longer wait is a file whose video starts late, refused with [`FfmpegError::VideoLate`].
const SOUND_AHEAD_MAX_S: u64 = 10;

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
    global: bool,
    video: VideoEncoderOptions,
    open: Option<VideoPart>,
    sound: Option<SoundPart>,
    finished: bool,
}

impl Mux {
    /// A mux into `path`; the encoders are checked now.
    pub fn create(path: &Path, options: MuxOptions) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        VideoPart::check(&options.video)?;
        let (mut muxed, global) = Muxed::create(path)?;
        let sound = match &options.sound {
            Some(o) => Some(SoundPart::create(o, &mut muxed, global)?),
            None => None,
        };
        Ok(Self {
            muxed,
            global,
            video: options.video,
            open: None,
            sound,
            finished: false,
        })
    }

    /// Video frames written: slots at a rate, frames at every frame.
    pub fn frames(&self) -> u64 {
        self.open.as_ref().map_or(0, VideoPart::frames)
    }

    /// Samples per channel of sound placed.
    pub fn samples(&self) -> u64 {
        self.sound.as_ref().map_or(0, SoundPart::samples)
    }
}

impl FrameSink for Mux {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        if self.open.is_none() {
            let part = VideoPart::open(&self.video, frame, &mut self.muxed, self.global)?;
            self.muxed.header()?;
            self.open = Some(part);
            if let Some(sound) = self.sound.as_mut() {
                sound.flush_held(&mut self.muxed)?;
            }
        }
        let part = self.open.as_mut().expect("opened above when missing");
        part.video(frame, &mut self.muxed)
    }

    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let Some(part) = self.sound.as_mut() else {
            return Ok(());
        };
        if self.open.is_some() {
            return part.sound(sound, Some(&mut self.muxed));
        }
        part.sound(sound, None)?;
        if part.held() > SOUND_AHEAD_MAX_S * u64::from(part.rate()) {
            return Err(FfmpegError::VideoLate { at: sound.start().0 });
        }
        Ok(())
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        match self.open.as_mut() {
            Some(part) => part.finish(pumped.video_end, &mut self.muxed)?,
            None => self.muxed.header()?,
        }
        if let Some(sound) = self.sound.as_mut() {
            sound.finish(&mut self.muxed)?;
        }
        self.muxed.trailer()
    }
}
