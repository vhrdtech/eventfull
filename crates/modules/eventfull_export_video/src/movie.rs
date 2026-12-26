//! Single frames of a finished film.

use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use shiguredo_mp4::TrackKind;
use shiguredo_mp4::bitstream::h264::parse_sps;
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::demux::{Input, Mp4FileDemuxer};

use crate::VideoError;
use crate::boxes::time;
use crate::colour::rgba;
use crate::h264::{PIXELS_MAX, SIDE_MAX};
use crate::hybrid::FRAMES_MAX;

/// The largest index this reads into memory. One of [FRAMES_MAX] frames is smaller.
const INDEX_BYTES_MAX: usize = 512 << 20;

/// What starts a unit of a coded picture.
const START: [u8; 4] = [0, 0, 0, 1];

/// The types of the units a picture is decoded from (H.264, table 7-1).
const SLICES: [u8; 2] = [1, 5];

/// Where a frame lies in the file.
struct Place {
    since: u64,
    length: u32,
    key: bool,
    at: u64,
    bytes: usize,
}

/// A frame of a film.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieFrame {
    /// The time in the film it shows from.
    pub since: Duration,
    /// The time it shows until.
    pub until: Duration,
    /// Its width and height, in pixels.
    pub size: [u32; 2],
    /// Its rows of RGBA from the top, without gaps.
    pub rgba: Vec<u8>,
}

/// A finished film to take frames from.
pub struct Movie<R> {
    file: R,
    size: [u32; 2],
    clock: u32,
    /// The parameters every decoding starts with.
    parameters: Vec<u8>,
    frames: Vec<Place>,
    decoder: rusty_h264::Decoder,
    /// The frame decoded last: the next one goes on from it.
    decoded: Option<usize>,
}

impl<R: Read + Seek> Movie<R> {
    /// Reads the index of the film in `file`.
    ///
    /// # Errors
    ///
    /// [VideoError::Damaged] when it is no film of this crate, not finished, or larger than one can be.
    pub fn open(mut file: R) -> Result<Self, VideoError> {
        let mut index = read_index(&mut file)?;
        let mut frames = Vec::new();
        let mut film = None;
        while let Some(sample) = index.next_sample()? {
            if sample.track.kind != TrackKind::Video {
                continue;
            }
            if film.is_none() {
                film = Some((sample.track.timescale.get(), parameters(sample.sample_entry)?));
            }
            if frames.len() >= FRAMES_MAX as usize {
                return Err(VideoError::Full);
            }
            frames.push(Place {
                since: sample.timestamp,
                length: sample.duration,
                key: sample.keyframe,
                at: sample.data_offset,
                bytes: sample.data_size,
            });
        }
        let (clock, (size, parameters)) = film.ok_or(VideoError::Damaged("it has no pictures"))?;
        Ok(Self {
            file,
            size,
            clock,
            parameters,
            frames,
            decoder: rusty_h264::Decoder::new(),
            decoded: None,
        })
    }

    /// The width and the height of its frames, in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Its length.
    pub fn length(&self) -> Duration {
        self.frames.last().map_or(Duration::ZERO, |last| self.end(last))
    }

    /// How many frames it has.
    pub fn frames(&self) -> usize {
        self.frames.len()
    }

    /// The frame that shows at `at`, the last one after the end. Frames asked for in order of time are decoded once.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or its pictures are damaged.
    pub fn frame(&mut self, at: Duration) -> Result<MovieFrame, VideoError> {
        let wanted = self.frames.partition_point(|place| time(place.since, self.clock) <= at).saturating_sub(1);
        let key = self
            .frames
            .get(..=wanted)
            .and_then(|before| before.iter().rposition(|place| place.key))
            .unwrap_or(0);
        // the one decoded last is asked for again: it is not kept, so it is decoded from its key frame
        let on = self.decoded.map(|decoded| decoded + 1).filter(|next| (key..=wanted).contains(next));
        let from = on.unwrap_or(key);
        if on.is_none() {
            self.decoder = rusty_h264::Decoder::new();
        }
        self.decoded = None;
        let mut picture = None;
        for place in from..=wanted {
            picture = self.decode(place, place == from && on.is_none())?;
        }
        let picture = picture.ok_or(VideoError::Damaged("a frame has no picture"))?;
        if [picture.width, picture.height] != self.size.map(|side| side as usize) {
            return Err(VideoError::Damaged("a frame has another size than its film"));
        }
        self.decoded = Some(wanted);
        let place = self.frames.get(wanted).ok_or(VideoError::Damaged("it has no pictures"))?;
        Ok(MovieFrame {
            since: time(place.since, self.clock),
            until: self.end(place),
            size: self.size,
            rgba: rgba(&picture),
        })
    }

    fn end(&self, place: &Place) -> Duration {
        time(place.since.saturating_add(u64::from(place.length)), self.clock)
    }

    /// Decodes the frame at `place` of the list; `first` starts with the parameters.
    fn decode(&mut self, place: usize, first: bool) -> Result<Option<rusty_h264::YuvFrame>, VideoError> {
        let place = self.frames.get(place).ok_or(VideoError::Damaged("it has no pictures"))?;
        let mut coded = if first { self.parameters.clone() } else { Vec::new() };
        let bytes = read_part(&mut self.file, place.at, place.bytes)?;
        let mut rest = bytes.as_slice();
        while let Some((length, after)) = rest.split_first_chunk() {
            let length = u32::from_be_bytes(*length) as usize;
            let unit = after.get(..length).ok_or(VideoError::Damaged("a picture is cut off"))?;
            if unit.first().is_some_and(|first| SLICES.contains(&(first & 0x1f))) {
                coded.extend(START);
                coded.extend(unit);
            }
            rest = after.get(length..).unwrap_or_default();
        }
        self.decoder.decode(&coded).map_err(VideoError::Decode)
    }
}

/// The index of a finished file.
pub(crate) fn read_index(file: &mut (impl Read + Seek)) -> Result<Mp4FileDemuxer, VideoError> {
    let mut index = Mp4FileDemuxer::new();
    while let Some(required) = index.required_input() {
        // the size of a box as the file says it: nothing that is not there is kept room for
        let size = required.size.unwrap_or(INDEX_BYTES_MAX);
        let bytes = read_part(file, required.position, size.min(INDEX_BYTES_MAX))?;
        index.handle_input(Input { position: required.position, data: &bytes });
    }
    index.tracks()?;
    Ok(index)
}

/// Up to `size` bytes from `at`.
pub(crate) fn read_part(file: &mut (impl Read + Seek), at: u64, size: usize) -> Result<Vec<u8>, VideoError> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(at))?;
    file.by_ref().take(size as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The size of the pictures that `entry` describes and the parameters to decode them, with start codes.
fn parameters(entry: Option<&SampleEntry>) -> Result<([u32; 2], Vec<u8>), VideoError> {
    let Some(SampleEntry::Avc1(entry)) = entry else {
        return Err(VideoError::Damaged("its pictures are not H.264"));
    };
    let described = [u32::from(entry.visual.width), u32::from(entry.visual.height)];
    let mut parameters = Vec::new();
    for unit in &entry.avcc_box.sps_list {
        let coded = parse_sps(unit)?;
        // a decoder makes room for what this says
        if [u32::from(coded.width), u32::from(coded.height)] != described {
            return Err(VideoError::Damaged("its pictures have two sizes"));
        }
        parameters.extend(START);
        parameters.extend(unit);
    }
    let [width, height] = described;
    if width.max(height) > SIDE_MAX || width.saturating_mul(height) > PIXELS_MAX || width.min(height) == 0 {
        return Err(VideoError::Size(width, height));
    }
    for unit in &entry.avcc_box.pps_list {
        parameters.extend(START);
        parameters.extend(unit);
    }
    Ok((described, parameters))
}
