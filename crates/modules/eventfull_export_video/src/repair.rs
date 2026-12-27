//! A film that a crash cut off, made whole.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::Duration;

use shiguredo_mp4::TrackKind;
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::demux::Fmp4SegmentDemuxer;
use shiguredo_mp4::mux::Sample;

use crate::VideoError;
use crate::boxes::{HEADER_BYTES, TICKS, time};
use crate::hybrid::{FRAMES_MAX, Index};

/// The largest box this reads into memory: a second of a film, or the index of its tracks.
const BOX_BYTES_MAX: u64 = 256 << 20;

/// The samples a decoder of AAC-LC gives before the sound starts.
const LEAD: u32 = 1024;

/// What [repair] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repaired {
    /// The film was finished already; nothing was changed.
    Whole,
    /// The film is whole now.
    Finished {
        /// Its length: up to its last full second.
        length: Duration,
        /// Its frames.
        frames: u32,
    },
}

/// A box of the file: its type, where it starts and where it ends.
struct Found {
    kind: [u8; 4],
    at: u64,
    end: u64,
}

/// Finishes the film in `file`, which a crash cut off: its last part that is not complete goes, and it gets its index.
/// The film keeps its first sound; the tracks of the single sounds are lost.
///
/// # Errors
///
/// [VideoError::Damaged] when the file is no film of this crate or has not one full second; it is not changed then.
pub fn repair(file: &mut File) -> Result<Repaired, VideoError> {
    let mut index = Index::new()?;
    let bytes = file.metadata()?.len();
    let mut at = index.head_bytes() as u64;
    let mut reader = Fmp4SegmentDemuxer::new();
    let (mut picture, mut packet): (Option<SampleEntry>, Option<SampleEntry>) = (None, None);
    let (mut frames, mut length, mut whole) = (0, 0, 0);
    let mut fragment: Option<Found> = None;
    let mut is_begun = false;
    if first_kind(file)? != *b"ftyp" {
        return Err(VideoError::Damaged("it is no MP4 file"));
    }
    if !is_growing(file, at)? {
        return Ok(Repaired::Whole);
    }
    while let Some(found) = next_box(file, at, bytes)? {
        at = found.end;
        match (&found.kind, fragment.take()) {
            (b"moov", _) if !is_begun => {
                reader.handle_init_segment(&read(file, found.at, found.end)?)?;
                is_begun = true;
            }
            (b"moof", _) => fragment = Some(found),
            (b"mdat", Some(start)) if is_begun => {
                let part = read(file, start.at, found.end)?;
                for sample in reader.handle_media_segment(&part)? {
                    let is_picture = sample.track.kind == TrackKind::Video;
                    let entry = if is_picture { &mut picture } else { &mut packet };
                    if let Some(new) = sample.sample_entry {
                        *entry = Some(new.clone());
                    }
                    if is_picture {
                        frames += 1;
                        length += u64::from(sample.duration);
                    }
                    if frames > FRAMES_MAX {
                        return Err(VideoError::Full);
                    }
                    index.add(&Sample {
                        track_kind: sample.track.kind,
                        sample_entry: entry.clone(),
                        keyframe: sample.keyframe,
                        timescale: sample.track.timescale,
                        duration: sample.duration,
                        composition_time_offset: None,
                        data_offset: start.at + sample.data_offset,
                        data_size: sample.data_size,
                    })?;
                }
                whole = found.end;
            }
            _ => {}
        }
    }
    if frames == 0 {
        return Err(VideoError::Damaged("not one second of it is complete"));
    }
    let closing = index.close(whole, LEAD, Vec::new())?;
    file.set_len(whole)?;
    for (at, bytes) in closing {
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&bytes)?;
        file.sync_data()?;
    }
    Ok(Repaired::Finished { length: time(length, TICKS), frames })
}

/// The type of the box at the start of the file.
fn first_kind(file: &mut File) -> Result<[u8; 4], VideoError> {
    let mut header = [0; HEADER_BYTES];
    file.seek(SeekFrom::Start(0))?;
    match file.read_exact(&mut header) {
        Ok(()) => Ok([header[4], header[5], header[6], header[7]]),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Err(VideoError::Damaged("it is empty")),
        Err(error) => Err(error.into()),
    }
}

/// Whether the file has fragments that nothing closed: the index of its tracks stands at `at`, by itself.
fn is_growing(file: &mut File, at: u64) -> Result<bool, VideoError> {
    // a finished file has a content box that starts 16 bytes before and says how large it is
    let mut header = [0; HEADER_BYTES];
    file.seek(SeekFrom::Start(at - 2 * HEADER_BYTES as u64))?;
    match file.read_exact(&mut header) {
        Ok(()) => Ok(header.get(4..) != Some(b"mdat")),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Err(VideoError::Damaged("it is cut off at its start")),
        Err(error) => Err(error.into()),
    }
}

/// The box at `at` of a file of `bytes`; `None` where none is complete.
fn next_box(file: &mut File, at: u64, bytes: u64) -> Result<Option<Found>, VideoError> {
    if at + 2 * HEADER_BYTES as u64 > bytes {
        return Ok(None);
    }
    let mut header = [0; 2 * HEADER_BYTES];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut header)?;
    let [a, b, c, d, kind @ .., s, t, u, v, w, x, y, z] = header;
    let size = match u32::from_be_bytes([a, b, c, d]) {
        1 => u64::from_be_bytes([s, t, u, v, w, x, y, z]),
        short => u64::from(short),
    };
    let end = at.checked_add(size).filter(|end| size >= HEADER_BYTES as u64 && *end <= bytes);
    Ok(end.map(|end| Found { kind, at, end }))
}

fn read(file: &mut File, at: u64, end: u64) -> Result<Vec<u8>, VideoError> {
    let size = end - at;
    if size > BOX_BYTES_MAX {
        return Err(VideoError::Damaged("a second of it is larger than any film has"));
    }
    let mut bytes = vec![0; size as usize];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}
