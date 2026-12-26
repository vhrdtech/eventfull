//! A copy of a film to send: one sound, and its index at the start.

use std::io::{Read, Seek, SeekFrom, Write};

use shiguredo_mp4::TrackKind;
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::mux::{Mp4FileMuxer, Mp4FileMuxerOptions, Sample, estimate_maximum_moov_box_size};

use crate::VideoError;
use crate::boxes::{closing, index_of};
use crate::movie::{read_index, read_part};

/// The room for the parts of an index that do not grow with the film.
const INDEX_EXTRA: usize = 4096;

/// The samples a decoder of AAC-LC gives before the sound starts.
const LEAD: u32 = 1024;

/// Copies the finished film `from` to `to` with its first sound alone, and gives the size of the copy.
///
/// A film with two sounds has both mixed there. Nothing is coded again, and a player can start before it has the whole
/// copy.
///
/// # Errors
///
/// When `from` is no finished film, or `to` cannot be written.
pub fn copy_with_mix(from: &mut (impl Read + Seek), to: &mut (impl Write + Seek)) -> Result<u64, VideoError> {
    let mut index = read_index(from)?;
    let sound = index.tracks()?.iter().find(|track| track.kind == TrackKind::Audio).map(|track| track.track_id);
    let is_kept = |kind: TrackKind, id: u32| kind == TrackKind::Video || Some(id) == sound;
    let (mut pictures, mut packets) = (0, 0);
    while let Some(sample) = index.next_sample()? {
        if is_kept(sample.track.kind, sample.track.track_id) {
            let count = if sample.track.kind == TrackKind::Video {
                &mut pictures
            } else {
                &mut packets
            };
            *count += 1;
        }
    }
    let options = Mp4FileMuxerOptions {
        reserved_moov_box_size: estimate_maximum_moov_box_size(&[pictures, packets]) + INDEX_EXTRA,
        ..Mp4FileMuxerOptions::default()
    };
    let mut copy = Mp4FileMuxer::with_options(options)?;
    to.seek(SeekFrom::Start(0))?;
    to.write_all(copy.initial_boxes_bytes())?;
    let mut at = copy.initial_boxes_bytes().len() as u64;
    let (mut picture, mut packet): (Option<SampleEntry>, Option<SampleEntry>) = (None, None);
    index.seek(std::time::Duration::ZERO)?;
    while let Some(sample) = index.next_sample()? {
        if !is_kept(sample.track.kind, sample.track.track_id) {
            continue;
        }
        let entry = if sample.track.kind == TrackKind::Video {
            &mut picture
        } else {
            &mut packet
        };
        if let Some(new) = sample.sample_entry {
            *entry = Some(new.clone());
        }
        let bytes = read_part(from, sample.data_offset, sample.data_size)?;
        if bytes.len() != sample.data_size {
            return Err(VideoError::Damaged("it is cut off"));
        }
        to.write_all(&bytes)?;
        copy.append_sample(&Sample {
            track_kind: sample.track.kind,
            sample_entry: entry.clone(),
            keyframe: sample.keyframe,
            timescale: sample.track.timescale,
            duration: sample.duration,
            composition_time_offset: None,
            data_offset: at,
            data_size: sample.data_size,
        })?;
        at += sample.data_size as u64;
    }
    let boxes = copy.finalize()?;
    for (place, bytes) in closing(boxes, &index_of(boxes, LEAD))? {
        to.seek(SeekFrom::Start(place))?;
        to.write_all(&bytes)?;
        at = at.max(place + bytes.len() as u64);
    }
    to.flush()?;
    Ok(at)
}
