//! A film being made: frames and sound go in, a file grows.

use std::io::{Seek, Write};
use std::time::Duration;

use crate::VideoError;
use crate::boxes::{TICKS, picture_entry, slices, ticks};
use crate::colour::{Planes, RGBA_BYTES};
use crate::h264::{PIXELS_MAX, PictureCoder, SIDE_MAX, coder};
use crate::hybrid::{Hybrid, Track};
use crate::sound::{Mixer, Packet, Sound, Sounds, sample_entry};

/// The shortest side of a frame, in pixels.
pub const SIDE_MIN: u32 = 16;

/// The longest a frame stands before it is written again: a player can jump to any second.
pub const STILL_MAX: Duration = Duration::from_secs(1);

/// The time between two frames a player can start at.
const KEY_EVERY: Duration = Duration::from_secs(2);

/// How long the last frame stands where the film ends with it.
const LAST: Duration = Duration::from_millis(16);

/// What a film is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilmSettings {
    /// The width and the height of each frame, in pixels, both even.
    pub size: [u32; 2],
    /// The most frames a second it will get: it tells players what they must be able to do.
    pub rate_max: u32,
    /// The sounds it gets.
    pub sounds: Sounds,
}

/// A film that is finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filmed {
    /// Its length.
    pub length: Duration,
    /// Its frames, those that were written again among them.
    pub frames: u32,
    /// The size of its file.
    pub bytes: u64,
}

/// A coded picture whose length is not known before the next one comes.
struct Shown {
    since: Duration,
    bytes: Vec<u8>,
    key: bool,
}

/// Writes a film to `W` while its frames and its sound come.
///
/// Each second of it is complete in the file before the next one begins. Call [Encoder::finish] at the end; without it
/// the file plays in players that read fragments, and [repair](crate::repair) finishes it.
pub struct Encoder<W: Write + Seek> {
    settings: FilmSettings,
    file: Hybrid<W>,
    coder: Box<dyn PictureCoder>,
    planes: Planes,
    mixer: Mixer,
    shown: Option<Shown>,
    key_at: Duration,
}

impl<W: Write + Seek> Encoder<W> {
    /// Starts a film in `out`, at its beginning.
    ///
    /// # Errors
    ///
    /// [VideoError::Size] for a size no film has; else what failed.
    pub fn new(out: W, settings: FilmSettings) -> Result<Self, VideoError> {
        let [width, height] = settings.size;
        let sides = [width, height]
            .into_iter()
            .all(|side| side.is_multiple_of(2) && (SIDE_MIN..=SIDE_MAX).contains(&side));
        if !sides || width.saturating_mul(height) > PIXELS_MAX {
            return Err(VideoError::Size(width, height));
        }
        let mixer = Mixer::new(settings.sounds);
        Ok(Self {
            file: Hybrid::new(out, settings.sounds.tracks(), mixer.lead())?,
            coder: coder(width, height, settings.rate_max.max(1))?,
            planes: Planes::black(width as usize, height as usize),
            mixer,
            shown: None,
            key_at: Duration::ZERO,
            settings,
        })
    }

    /// The bytes written so far.
    pub fn bytes(&self) -> u64 {
        self.file.bytes()
    }

    /// Adds a frame that shows from `at` of the film on: rows of RGBA from the top without gaps. The first one shows
    /// from the start, whatever `at` it has.
    ///
    /// # Errors
    ///
    /// [VideoError::Order] when it is not later than the one before, [VideoError::Frame] when its size is another one;
    /// else what failed.
    pub fn frame(&mut self, at: Duration, rgba: &[u8]) -> Result<(), VideoError> {
        let [width, height] = self.settings.size.map(|side| side as usize);
        let wanted = width * height * RGBA_BYTES;
        if rgba.len() != wanted {
            return Err(VideoError::Frame { got: rgba.len(), wanted });
        }
        let since = match &self.shown {
            None => Duration::ZERO,
            Some(shown) if ticks(at) > ticks(shown.since) => at,
            Some(_) => return Err(VideoError::Order),
        };
        self.show_until(since)?;
        self.planes.fill(rgba);
        self.code(since)
    }

    /// Adds the next samples of `sound` at 48 kHz, left and right by turns. The first ones are heard at the start.
    ///
    /// # Errors
    ///
    /// [VideoError::Sound] when the film has no such sound or it is far ahead of the other one; else what failed.
    pub fn sound(&mut self, sound: Sound, samples: &[f32]) -> Result<(), VideoError> {
        let packets = self.mixer.push(sound, samples)?;
        self.packets(packets)
    }

    /// Ends the film at `end`, or with its last frame where that is later, and gives `W` back.
    ///
    /// # Errors
    ///
    /// [VideoError::Damaged] when it has no frame; else what failed.
    pub fn finish(mut self, end: Duration) -> Result<(Filmed, W), VideoError> {
        let last = self.shown.as_ref().map(|shown| shown.since).ok_or(VideoError::Damaged("it has no frame"))?;
        let end = end.max(last + LAST);
        self.show_until(end)?;
        if let Some(shown) = self.shown.take() {
            self.write(&shown, end)?;
        }
        let packets = self.mixer.finish(end)?;
        self.packets(packets)?;
        let (frames, bytes, out) = self.file.finish()?;
        let length = Duration::from_nanos((ticks(end) as u128 * 1_000_000_000 / u128::from(TICKS)) as u64);
        Ok((Filmed { length, frames, bytes }, out))
    }

    /// Writes the picture that shows, so that it stands until `at`. One that stands long is coded again and again.
    fn show_until(&mut self, at: Duration) -> Result<(), VideoError> {
        while let Some(shown) = self.shown.take() {
            let next = shown.since + STILL_MAX;
            if at <= next {
                return self.write(&shown, at);
            }
            self.write(&shown, next)?;
            self.code(next)?;
        }
        Ok(())
    }

    /// Codes the planes as the picture that shows from `since` on.
    fn code(&mut self, since: Duration) -> Result<(), VideoError> {
        let key = !self.file.has_pictures() || since.saturating_sub(self.key_at) >= KEY_EVERY;
        let bytes = self.coder.code(&self.planes, key)?;
        if key {
            self.key_at = since;
        }
        self.shown = Some(Shown { since, bytes, key });
        Ok(())
    }

    /// Writes the coded picture `shown`, which stands until `end`.
    fn write(&mut self, shown: &Shown, end: Duration) -> Result<(), VideoError> {
        if !self.file.has_pictures() {
            self.file.describe(Track::Picture, picture_entry(&shown.bytes)?);
            for track in 0..self.settings.sounds.tracks().len() {
                self.file.describe(Track::Sound(track), sample_entry()?);
            }
        }
        let units = ticks(end).saturating_sub(ticks(shown.since));
        let Ok(length) = u32::try_from(units) else {
            return Err(VideoError::Order);
        };
        self.file.push(Track::Picture, slices(&shown.bytes)?, length, shown.key)
    }

    fn packets(&mut self, packets: Vec<Packet>) -> Result<(), VideoError> {
        for packet in packets {
            self.file.push(Track::Sound(packet.track), packet.bytes, packet.samples, true)?;
        }
        Ok(())
    }
}
