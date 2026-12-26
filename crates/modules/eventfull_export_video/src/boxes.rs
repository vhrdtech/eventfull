//! The parts of an MP4 file that writing, repairing and copying share.

use std::num::NonZeroU32;
use std::time::Duration;

use shiguredo_mp4::bitstream::h264::{H264SampleEntryConfig, LengthSize, build_avc1_box_from_annexb, parse_annexb_nal_units};
use shiguredo_mp4::boxes::{EdtsBox, ElstBox, ElstEntry, FreeBox, MoovBox, SampleEntry, TrakBox, UnknownBox};
use shiguredo_mp4::mux::FinalizedBoxes;
use shiguredo_mp4::{BoxSize, BoxType, Encode as _, FixedPointNumber};

use crate::VideoError;

/// The ticks of a second of the pictures' clock.
pub(crate) const TICKS: u32 = 90_000;

/// The type of a slice of a picture and of one a player can start at (H.264, table 7-1).
const SLICES: [u8; 2] = [1, 5];

/// The header of a box: its size and its type.
pub(crate) const HEADER_BYTES: usize = 8;

/// [TICKS] and the sound's rate are not zero.
pub(crate) fn rate(of: u32) -> NonZeroU32 {
    NonZeroU32::new(of).unwrap_or(NonZeroU32::MIN)
}

/// The tick `at` falls into.
pub(crate) fn ticks(at: Duration) -> u64 {
    (at.as_nanos() * u128::from(TICKS) / 1_000_000_000) as u64
}

/// The time of `tick` on a clock of `rate` ticks a second, rounded up: the picture of that tick shows then.
pub(crate) fn time(tick: u64, rate: u32) -> Duration {
    let nanos = (u128::from(tick) * 1_000_000_000).div_ceil(u128::from(rate.max(1)));
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// How the file describes the pictures whose first one is `coded`, with their colours.
pub(crate) fn picture_entry(coded: &[u8]) -> Result<SampleEntry, VideoError> {
    let mut entry = build_avc1_box_from_annexb(coded, &H264SampleEntryConfig { length_size: LengthSize::FourBytes })?;
    // ISO 14496-12, section 12.1.5: BT.709 for the primaries, the curve and the matrix, limited range
    let mut payload = b"nclx".to_vec();
    payload.extend([0, 1, 0, 1, 0, 1, 0]);
    entry.unknown_boxes.push(UnknownBox {
        box_type: BoxType::Normal(*b"colr"),
        box_size: BoxSize::U32((HEADER_BYTES + payload.len()) as u32),
        payload,
    });
    Ok(SampleEntry::Avc1(entry))
}

/// The slices of a coded picture as a file holds them: each after its length.
pub(crate) fn slices(coded: &[u8]) -> Result<Vec<u8>, VideoError> {
    let mut out = Vec::with_capacity(coded.len());
    for unit in parse_annexb_nal_units(coded)? {
        let bytes = unit.data;
        if bytes.first().is_some_and(|first| SLICES.contains(&(first & 0x1f))) {
            let Ok(length) = u32::try_from(bytes.len()) else {
                return Err(VideoError::Damaged("a picture is too large"));
            };
            out.extend(length.to_be_bytes());
            out.extend(bytes);
        }
    }
    Ok(out)
}

/// A sound track among those of an index: only the first is played by itself.
pub(crate) fn as_sound(track: &mut TrakBox, first: bool) {
    track.tkhd_box.flag_track_enabled = first;
    // the tracks take each other's place in a player that lets one choose
    track.tkhd_box.alternate_group = 1;
}

/// Gives `track` the `length` of the film, in the units of the film. A decoder's first `lead` samples are left out.
pub(crate) fn cut_to(track: &mut TrakBox, length: u64, lead: u32) {
    track.tkhd_box.duration = length;
    track.edts_box = Some(EdtsBox {
        elst_box: Some(ElstBox {
            entries: vec![ElstEntry {
                edit_duration: length,
                media_time: i64::from(lead),
                media_rate: FixedPointNumber::new(1, 0),
            }],
        }),
        unknown_boxes: Vec::new(),
    });
}

/// What closes a file: bytes and where they go, the start of the file last, so that a crash before it changes nothing.
///
/// `boxes` is what the library made for the file, `index` its index after changes. The index goes to the start where
/// room was kept for it, else behind the content.
pub(crate) fn closing(boxes: &FinalizedBoxes, index: &MoovBox) -> Result<Vec<(u64, Vec<u8>)>, VideoError> {
    let pairs: Vec<(u64, &[u8])> = boxes.offset_and_bytes_pairs().collect();
    let (Some((_, head)), Some((content_at, content))) = (pairs.first(), pairs.last()) else {
        return Err(VideoError::Damaged("its index has no start"));
    };
    let kind_bytes = box_size(head).ok_or(VideoError::Damaged("its index has no start"))?;
    let mut start = head.get(..kind_bytes).unwrap_or_default().to_vec();
    let index = index.encode_to_vec()?;
    let room = (*content_at as usize).saturating_sub(start.len());
    let mut closing = Vec::new();
    if index.len() == room || index.len() + HEADER_BYTES <= room {
        start.extend(index);
    } else {
        closing.push((content_at + content_bytes(content)?, index));
    }
    start.extend(filler(*content_at as usize - start.len())?);
    start.extend(*content);
    closing.push((0, start));
    Ok(closing)
}

/// The size of the box that starts with `bytes`, where they hold it whole.
fn box_size(bytes: &[u8]) -> Option<usize> {
    let size = u32::from_be_bytes(*bytes.first_chunk()?) as usize;
    (HEADER_BYTES..=bytes.len()).contains(&size).then_some(size)
}

/// The size a content box says in its `header`, itself among it.
fn content_bytes(header: &[u8]) -> Result<u64, VideoError> {
    let size = header.get(HEADER_BYTES..).and_then(|rest| rest.first_chunk());
    size.map(|size| u64::from_be_bytes(*size)).ok_or(VideoError::Damaged("its content has no size"))
}

/// A box of `bytes` that says nothing; nothing where there is no room for one.
pub(crate) fn filler(bytes: usize) -> Result<Vec<u8>, VideoError> {
    match bytes.checked_sub(HEADER_BYTES) {
        Some(payload) => Ok(FreeBox { payload: vec![0; payload] }.encode_to_vec()?),
        None => Ok(Vec::new()),
    }
}

/// The header of a content box of `payload` bytes: of one second, so its size takes 32 bits.
pub(crate) fn content_header(payload: usize) -> Result<Vec<u8>, VideoError> {
    let Ok(size) = u32::try_from(payload + HEADER_BYTES) else {
        return Err(VideoError::Damaged("a second of sound is too large"));
    };
    let mut header = size.to_be_bytes().to_vec();
    header.extend(b"mdat");
    Ok(header)
}

/// `init` of a fragmented file without the box in front that names the kind of file: that stands at the start.
pub(crate) fn without_kind(init: &[u8]) -> &[u8] {
    match (init.get(4..HEADER_BYTES), box_size(init)) {
        (Some(b"ftyp"), Some(size)) => init.get(size..).unwrap_or_default(),
        _ => init,
    }
}

/// The index of `boxes`, whose tracks are cut to the pictures' length: the first one's.
pub(crate) fn index_of(boxes: &FinalizedBoxes, lead: u32) -> MoovBox {
    let mut index = boxes.moov_box().clone();
    let is_picture = |track: &TrakBox| track.tkhd_box.volume == FixedPointNumber::new(0, 0);
    let length = index.trak_boxes.iter().find(|track| is_picture(track)).map_or(0, |track| track.tkhd_box.duration);
    index.mvhd_box.duration = length;
    for track in &mut index.trak_boxes {
        if !is_picture(track) {
            cut_to(track, length, lead);
            as_sound(track, true);
        }
    }
    index
}
