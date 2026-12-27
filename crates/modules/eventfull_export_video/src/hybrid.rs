//! The file of a film: fragments while it grows, an ordinary MP4 once it is finished.
//!
//! The file starts with its kind and a box that says nothing. Then come the fragments: an index of the tracks, and for
//! each second its own small index and its content. A reader of fragments plays that up to where it ends.
//!
//! At the end an index of the whole file goes behind it. Then the box at the start becomes the head of one content box
//! that spans all fragments, so an ordinary reader sees one content and one index. OBS Studio calls this a hybrid MP4.

use std::io::{Seek, SeekFrom, Write};

use shiguredo_mp4::boxes::{Brand, FtypBox, SampleEntry};
use shiguredo_mp4::mux::{Fmp4SegmentMuxer, Mp4FileMuxer, Sample};
use shiguredo_mp4::{Encode as _, TrackKind};

use crate::VideoError;
use crate::boxes::{TICKS, as_sound, closing, content_header, cut_to, filler, index_of, rate, without_kind};
use crate::sound::SOUND_RATE;

/// The most frames of a film: 38 hours at 60 a second. The index of a film is in memory until it is finished.
pub const FRAMES_MAX: u32 = 1 << 23;

/// The length of a fragment, in the pictures' ticks.
const FRAGMENT: u64 = TICKS as u64;

/// A track of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Track {
    Picture,
    /// By its place among the sounds.
    Sound(usize),
}

impl Track {
    /// Whether the fragments hold it: the pictures and the first sound. The library knows one track of each kind.
    fn is_main(self) -> bool {
        matches!(self, Self::Picture | Self::Sound(0))
    }

    fn sample(self, entry: &SampleEntry, piece: &Piece, at: u64) -> Sample {
        let (track_kind, clock) = match self {
            Self::Picture => (TrackKind::Video, TICKS),
            Self::Sound(_) => (TrackKind::Audio, SOUND_RATE),
        };
        Sample {
            track_kind,
            sample_entry: Some(entry.clone()),
            keyframe: piece.key,
            timescale: rate(clock),
            duration: piece.length,
            composition_time_offset: None,
            data_offset: at,
            data_size: piece.bytes.len(),
        }
    }
}

/// A coded picture or a packet of sound that is not in the file yet.
struct Piece {
    track: Track,
    bytes: Vec<u8>,
    length: u32,
    key: bool,
}

/// The index of the whole file, growing: it is told where each piece lies.
pub(crate) struct Index {
    muxer: Mp4FileMuxer,
    at: u64,
}

impl Index {
    pub(crate) fn new() -> Result<Self, VideoError> {
        let muxer = Mp4FileMuxer::new()?;
        let at = muxer.initial_boxes_bytes().len() as u64;
        Ok(Self { muxer, at })
    }

    /// The bytes at the start of the file that are the library's.
    pub(crate) fn head_bytes(&self) -> usize {
        self.muxer.initial_boxes_bytes().len()
    }

    /// Goes on to `at`: what lies between is no piece.
    pub(crate) fn skip_to(&mut self, at: u64) -> Result<(), VideoError> {
        self.muxer.advance_position(at.saturating_sub(self.at))?;
        self.at = at;
        Ok(())
    }

    pub(crate) fn add(&mut self, sample: &Sample) -> Result<(), VideoError> {
        self.skip_to(sample.data_offset)?;
        self.muxer.append_sample(sample)?;
        self.at += sample.data_size as u64;
        Ok(())
    }

    /// The bytes that close a file of `end` bytes, and where they go. `others` are the sound tracks after the first.
    pub(crate) fn close(mut self, end: u64, lead: u32, others: Vec<Self>) -> Result<Vec<(u64, Vec<u8>)>, VideoError> {
        self.skip_to(end)?;
        let boxes = self.muxer.finalize()?;
        let mut index = index_of(boxes, lead);
        for mut other in others {
            let Some(mut track) = other.muxer.finalize()?.moov_box().trak_boxes.first().cloned() else {
                continue;
            };
            track.tkhd_box.track_id = index.mvhd_box.next_track_id;
            index.mvhd_box.next_track_id += 1;
            cut_to(&mut track, index.mvhd_box.duration, lead);
            as_sound(&mut track, false);
            index.trak_boxes.push(track);
        }
        closing(boxes, &index)
    }
}

/// The start of a file that grows, as long as `bytes`: its kind and nothing else.
fn head(bytes: usize) -> Result<Vec<u8>, VideoError> {
    let kind = FtypBox {
        major_brand: Brand::ISO5,
        minor_version: 0,
        compatible_brands: vec![Brand::ISO5, Brand::ISO6, Brand::MP41, Brand::AVC1],
    };
    let mut head = kind.encode_to_vec()?;
    head.extend(filler(bytes.saturating_sub(head.len()))?);
    Ok(head)
}

/// The file while it grows.
pub(crate) struct Hybrid<W> {
    out: W,
    at: u64,
    fragments: Fmp4SegmentMuxer,
    is_begun: bool,
    index: Index,
    /// The indexes of the sounds after the first.
    others: Vec<Index>,
    names: &'static [&'static str],
    lead: u32,
    picture: Option<SampleEntry>,
    sound: Option<SampleEntry>,
    waiting: Vec<Piece>,
    waiting_ticks: u64,
    frames: u32,
}

impl<W: Write + Seek> Hybrid<W> {
    pub(crate) fn new(mut out: W, names: &'static [&'static str], lead: u32) -> Result<Self, VideoError> {
        let index = Index::new()?;
        let start = head(index.head_bytes())?;
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&start)?;
        Ok(Self {
            out,
            at: start.len() as u64,
            fragments: Fmp4SegmentMuxer::new()?,
            is_begun: false,
            index,
            others: names.iter().skip(1).map(|_| Index::new()).collect::<Result<_, _>>()?,
            names,
            lead,
            picture: None,
            sound: None,
            waiting: Vec::new(),
            waiting_ticks: 0,
            frames: 0,
        })
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.at
    }

    pub(crate) fn has_pictures(&self) -> bool {
        self.frames > 0
    }

    /// Says what the pieces of `track` are, before the first fragment is written.
    pub(crate) fn describe(&mut self, track: Track, entry: SampleEntry) {
        match track {
            Track::Picture => self.picture = Some(entry),
            Track::Sound(_) => self.sound = Some(entry),
        }
    }

    /// Takes the next piece of `track`, `length` long on the track's clock. Whole seconds go to the file.
    pub(crate) fn push(&mut self, track: Track, bytes: Vec<u8>, length: u32, key: bool) -> Result<(), VideoError> {
        self.waiting.push(Piece { track, bytes, length, key });
        if track == Track::Picture {
            if self.frames >= FRAMES_MAX {
                return Err(VideoError::Full);
            }
            self.frames += 1;
            self.waiting_ticks += u64::from(length);
        }
        // the first fragment tells which tracks there are, so it waits for the sound
        let is_ready = self.is_begun || self.names.is_empty() || self.waiting.iter().any(|piece| piece.track == Track::Sound(0));
        if self.waiting_ticks >= FRAGMENT && is_ready {
            self.write()?;
        }
        Ok(())
    }

    fn entry(&self, track: Track) -> Result<SampleEntry, VideoError> {
        let entry = match track {
            Track::Picture => &self.picture,
            Track::Sound(_) => &self.sound,
        };
        entry.clone().ok_or(VideoError::Damaged("a track is not described"))
    }

    /// Writes what waits: a fragment of the pictures and the first sound, then the other sounds.
    fn write(&mut self) -> Result<(), VideoError> {
        let (mut main, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|piece| piece.track.is_main());
        self.waiting_ticks = 0;
        // each track's pieces lie together
        main.sort_by_key(|piece| piece.track != Track::Picture);
        if !main.is_empty() {
            let mut samples = Vec::with_capacity(main.len());
            let mut within = 0;
            for piece in &main {
                samples.push(piece.track.sample(&self.entry(piece.track)?, piece, within));
                within += piece.bytes.len() as u64;
            }
            let header = self.fragments.create_media_segment_metadata(&samples)?;
            if !self.is_begun {
                let tracks = self.fragments.init_segment_bytes()?;
                self.put(without_kind(&tracks))?;
                self.is_begun = true;
            }
            self.put(&header)?;
            for piece in &main {
                self.add(piece)?;
            }
        }
        if !others.is_empty() {
            self.put(&content_header(others.iter().map(|piece| piece.bytes.len()).sum())?)?;
            for piece in &others {
                self.add(piece)?;
            }
        }
        self.out.flush()?;
        Ok(())
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), VideoError> {
        self.out.write_all(bytes)?;
        self.at += bytes.len() as u64;
        Ok(())
    }

    /// Writes `piece` and tells the index of its track where.
    fn add(&mut self, piece: &Piece) -> Result<(), VideoError> {
        let sample = piece.track.sample(&self.entry(piece.track)?, piece, self.at);
        let index = match piece.track {
            Track::Sound(place) if place > 0 => self.others.get_mut(place - 1),
            _ => Some(&mut self.index),
        };
        index.ok_or(VideoError::Damaged("a sound has no track"))?.add(&sample)?;
        self.put(&piece.bytes)
    }

    /// Finishes the file: its frames, its size and the writer.
    pub(crate) fn finish(mut self) -> Result<(u32, u64, W), VideoError> {
        self.write()?;
        let mut bytes = self.at;
        for (at, closing) in self.index.close(self.at, self.lead, self.others)? {
            self.out.seek(SeekFrom::Start(at))?;
            self.out.write_all(&closing)?;
            self.out.flush()?;
            bytes = bytes.max(at + closing.len() as u64);
        }
        Ok((self.frames, bytes, self.out))
    }
}
