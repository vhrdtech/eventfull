//! The sounds of a film: mixed where there are two, coded as AAC-LC.

use std::collections::VecDeque;
use std::time::Duration;

use rusty_aac::{AacEncoder, AacEncoderConfig, Error, audio_specific_config_bytes};
use shiguredo_mp4::bitstream::aac::{Mp4aSampleEntryConfig, build_mp4a_box, parse_audio_specific_config};
use shiguredo_mp4::boxes::SampleEntry;

use crate::VideoError;

/// The samples of a second of a film's sound, for each channel.
pub const SOUND_RATE: u32 = 48_000;

/// The channels of a film's sound: left and right.
pub const SOUND_CHANNELS: u16 = 2;

/// How far one of two sounds may be ahead of the other: what is ahead waits in memory to be mixed.
pub const SOUND_AHEAD_MAX: Duration = Duration::from_secs(10);

/// The bits of a second of coded sound.
const BITS: u32 = 192_000;

/// A sound a film is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    /// Of the recorded data.
    Data,
    /// Of a person who speaks.
    Voice,
}

/// The sounds of a film.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sounds {
    /// It is silent and has no sound track.
    #[default]
    None,
    /// It has one.
    One(Sound),
    /// It has three tracks: both mixed, which players play, then the data and the voice alone.
    Both,
}

impl Sounds {
    /// The names of the tracks, in their order in the file.
    pub(crate) fn tracks(self) -> &'static [&'static str] {
        match self {
            Self::None => &[],
            Self::One(Sound::Data) => &["Data"],
            Self::One(Sound::Voice) => &["Voice"],
            Self::Both => &["Mix", "Data", "Voice"],
        }
    }
}

/// A piece of coded sound: 1024 samples.
pub(crate) struct Packet {
    /// The track among the sound tracks.
    pub(crate) track: usize,
    pub(crate) bytes: Vec<u8>,
    pub(crate) samples: u32,
}

/// What came of one sound.
#[derive(Default)]
struct Taken {
    /// The samples taken in, left and right counted once.
    count: u64,
    /// What waits for the other sound to be mixed.
    waiting: VecDeque<f32>,
}

/// Takes the sounds in and gives packets of each track.
pub(crate) struct Mixer {
    sounds: Sounds,
    coders: Vec<AacEncoder>,
    data: Taken,
    voice: Taken,
}

impl Mixer {
    pub(crate) fn new(sounds: Sounds) -> Self {
        let coder = |_: &&str| {
            let mut coder = AacEncoder::new(AacEncoderConfig { bitrate_bps: BITS, ..AacEncoderConfig::default() });
            coder.set_streaming(true);
            coder
        };
        Self {
            sounds,
            coders: sounds.tracks().iter().map(coder).collect(),
            data: Taken::default(),
            voice: Taken::default(),
        }
    }

    fn of(&mut self, sound: Sound) -> &mut Taken {
        match sound {
            Sound::Data => &mut self.data,
            Sound::Voice => &mut self.voice,
        }
    }

    /// The samples a decoder gives before the first one of the sound.
    pub(crate) fn lead(&self) -> u32 {
        self.coders.first().map_or(0, AacEncoder::priming_samples)
    }

    /// Takes the next samples of `sound` in, left and right by turns.
    pub(crate) fn push(&mut self, sound: Sound, samples: &[f32]) -> Result<Vec<Packet>, VideoError> {
        if !samples.len().is_multiple_of(usize::from(SOUND_CHANNELS)) {
            return Err(VideoError::Sound("a sample lacks its right channel"));
        }
        match self.sounds {
            Sounds::One(one) if one == sound => self.code(0, samples)?,
            Sounds::Both => {
                let ahead_max = SOUND_AHEAD_MAX.as_secs() as usize * SOUND_RATE as usize * usize::from(SOUND_CHANNELS);
                if self.of(sound).waiting.len() + samples.len() > ahead_max {
                    return Err(VideoError::Sound("it is more than 10 s ahead of the other one"));
                }
                self.code(if sound == Sound::Data { 1 } else { 2 }, samples)?;
                self.of(sound).waiting.extend(samples);
                self.mix()?;
            }
            _ => return Err(VideoError::Sound("the film has no track for it")),
        }
        self.of(sound).count += samples.len() as u64 / u64::from(SOUND_CHANNELS);
        self.packets()
    }

    /// Codes what both sounds have.
    fn mix(&mut self) -> Result<(), VideoError> {
        let (data, voice) = (&mut self.data.waiting, &mut self.voice.waiting);
        let both = data.len().min(voice.len());
        let mixed: Vec<f32> = data.drain(..both).zip(voice.drain(..both)).map(|(a, b)| (a + b).clamp(-1.0, 1.0)).collect();
        self.code(0, &mixed)
    }

    fn code(&mut self, track: usize, samples: &[f32]) -> Result<(), VideoError> {
        if samples.is_empty() {
            return Ok(());
        }
        let coder = self.coders.get_mut(track).ok_or(VideoError::Sound("the film has no track for it"))?;
        coder.push_pcm(samples, SOUND_CHANNELS, SOUND_RATE).map_err(VideoError::CodeSound)
    }

    /// Ends the sounds at `end`: silence up to there where one is shorter.
    pub(crate) fn finish(&mut self, end: Duration) -> Result<Vec<Packet>, VideoError> {
        let wanted = (end.as_nanos() * u128::from(SOUND_RATE)).div_ceil(1_000_000_000) as u64;
        let ends: &[Sound] = match self.sounds {
            Sounds::None => &[],
            Sounds::One(Sound::Data) => &[Sound::Data],
            Sounds::One(Sound::Voice) => &[Sound::Voice],
            // the one that is behind first, so that nothing piles up
            Sounds::Both if self.data.count <= self.voice.count => &[Sound::Data, Sound::Voice],
            Sounds::Both => &[Sound::Voice, Sound::Data],
        };
        let mut packets = Vec::new();
        // by turns a second at a time: neither gets far ahead
        let second = vec![0.0; SOUND_RATE as usize * usize::from(SOUND_CHANNELS)];
        loop {
            let mut fed = false;
            for sound in ends {
                let missing = wanted.saturating_sub(self.of(*sound).count);
                let part = (missing.min(u64::from(SOUND_RATE)) as usize) * usize::from(SOUND_CHANNELS);
                if part > 0 {
                    packets.extend(self.push(*sound, second.get(..part).unwrap_or(&second))?);
                    fed = true;
                }
            }
            if !fed {
                break;
            }
        }
        for coder in &mut self.coders {
            coder.finish();
        }
        packets.extend(self.packets()?);
        Ok(packets)
    }

    /// The packets that are ready.
    fn packets(&mut self) -> Result<Vec<Packet>, VideoError> {
        let mut packets = Vec::new();
        for (track, coder) in self.coders.iter_mut().enumerate() {
            loop {
                match coder.next_packet() {
                    Ok(packet) => packets.push(Packet { track, bytes: packet.data, samples: packet.duration }),
                    Err(Error::Again | Error::Eof) => break,
                    Err(error) => return Err(VideoError::CodeSound(error)),
                }
            }
        }
        Ok(packets)
    }
}

/// How the file describes a sound track.
pub(crate) fn sample_entry() -> Result<SampleEntry, VideoError> {
    let config = parse_audio_specific_config(&audio_specific_config_bytes(SOUND_RATE, SOUND_CHANNELS))?;
    let entry = Mp4aSampleEntryConfig {
        es_id: 1,
        buffer_size_db: 0,
        max_bitrate: BITS,
        avg_bitrate: BITS,
    };
    Ok(SampleEntry::Mp4a(build_mp4a_box(&config, &entry)?))
}
