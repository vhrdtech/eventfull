//! A stream's parameters both ways between FFmpeg's plain data ([`eventfull_ffmpeg::StreamParams`]) and the tape's
//! record ([`eventfull_core::StreamParams`]), and the frame types between them.

use eventfull_core::{
    FrameType, Ratio32, SideData, SideDataOwned, SoundParams, SoundParamsOwned, StreamKind, StreamMedia, StreamMediaOwned, StreamParams,
    StreamParamsOwned, VideoParams, VideoParamsOwned,
};
use eventfull_ffmpeg as ff;

use crate::error::PacketTrackError;

/// The tape's record of `p`.
pub fn to_tape(p: &ff::StreamParams) -> Result<StreamParamsOwned, PacketTrackError> {
    let index = u32::try_from(p.index).map_err(|source| PacketTrackError::StreamIndex { index: p.index as u64, source })?;
    Ok(StreamParamsOwned {
        index,
        kind: match p.kind {
            ff::PacketKind::Video => StreamKind::Video,
            ff::PacketKind::Sound => StreamKind::Sound,
            ff::PacketKind::Other(_) => StreamKind::Other,
        },
        codec: p.codec.clone(),
        codec_tag: p.codec_tag,
        time_base: ratio(p.time_base),
        extradata: p.extradata.clone(),
        bit_rate: p.bit_rate,
        bits_per_coded_sample: p.bits_per_coded_sample,
        bits_per_raw_sample: p.bits_per_raw_sample,
        profile: p.profile,
        level: p.level,
        side_data: p
            .side_data
            .iter()
            .map(|(kind, bytes)| SideDataOwned { kind: *kind, bytes: bytes.clone() })
            .collect(),
        media: match &p.media {
            ff::MediaParams::Video(v) => StreamMediaOwned::Video(VideoParamsOwned {
                width: v.width,
                height: v.height,
                format: v.format.clone(),
                sample_aspect: ratio(v.sample_aspect),
                frame_rate: v.frame_rate.map(ratio),
                field_order: v.field_order,
                color_range: v.color_range,
                color_primaries: v.color_primaries,
                color_trc: v.color_trc,
                color_space: v.color_space,
                chroma_location: v.chroma_location,
                video_delay: v.video_delay,
            }),
            ff::MediaParams::Sound(s) => StreamMediaOwned::Sound(SoundParamsOwned {
                rate: s.rate,
                channels: s.channels,
                layout_mask: s.layout_mask,
                format: s.format.clone(),
                frame_size: s.frame_size,
                block_align: s.block_align,
                initial_padding: s.initial_padding,
                trailing_padding: s.trailing_padding,
                seek_preroll: s.seek_preroll,
            }),
            ff::MediaParams::Other => StreamMediaOwned::Other,
        },
    })
}

/// FFmpeg's parameters of the tape's record `p`.
pub fn from_tape(p: &StreamParams<'_>) -> Result<ff::StreamParams, PacketTrackError> {
    let index = usize::try_from(p.index).map_err(|source| PacketTrackError::StreamIndex { index: u64::from(p.index), source })?;
    Ok(ff::StreamParams {
        index,
        kind: match p.kind {
            StreamKind::Video => ff::PacketKind::Video,
            StreamKind::Sound => ff::PacketKind::Sound,
            // a kind of a newer writer: a stream this reader takes as any other
            StreamKind::Other | StreamKind::Unknown(_) => ff::PacketKind::Other(index),
        },
        codec: p.codec.to_owned(),
        codec_tag: p.codec_tag,
        time_base: from_ratio(p.time_base),
        extradata: p.extradata.as_slice().to_vec(),
        bit_rate: p.bit_rate,
        bits_per_coded_sample: p.bits_per_coded_sample,
        bits_per_raw_sample: p.bits_per_raw_sample,
        profile: p.profile,
        level: p.level,
        side_data: side_data(&p.side_data)?,
        media: match &p.media {
            StreamMedia::Video(v) => ff::MediaParams::Video(video(v)),
            StreamMedia::Sound(s) => ff::MediaParams::Sound(sound(s)),
            StreamMedia::Other | StreamMedia::Unknown(_) => ff::MediaParams::Other,
        },
    })
}

fn video(v: &VideoParams<'_>) -> ff::VideoParams {
    ff::VideoParams {
        width: v.width,
        height: v.height,
        format: v.format.map(str::to_owned),
        sample_aspect: from_ratio(v.sample_aspect),
        frame_rate: v.frame_rate.map(from_ratio),
        field_order: v.field_order,
        color_range: v.color_range,
        color_primaries: v.color_primaries,
        color_trc: v.color_trc,
        color_space: v.color_space,
        chroma_location: v.chroma_location,
        video_delay: v.video_delay,
    }
}

fn sound(s: &SoundParams<'_>) -> ff::SoundParams {
    ff::SoundParams {
        rate: s.rate,
        channels: s.channels,
        layout_mask: s.layout_mask,
        format: s.format.map(str::to_owned),
        frame_size: s.frame_size,
        block_align: s.block_align,
        initial_padding: s.initial_padding,
        trailing_padding: s.trailing_padding,
        seek_preroll: s.seek_preroll,
    }
}

/// Side data as FFmpeg's plain data takes it.
pub(crate) fn side_data(list: &shrink_wrap::RefVec<'_, SideData<'_>>) -> Result<Vec<(u32, Vec<u8>)>, PacketTrackError> {
    list.iter()
        .map(|d| d.map(|d| (d.kind, d.bytes.as_slice().to_vec())).map_err(PacketTrackError::Decode))
        .collect()
}

fn ratio(r: ff::Ratio) -> Ratio32 {
    Ratio32 { num: r.num, den: r.den }
}

fn from_ratio(r: Ratio32) -> ff::Ratio {
    ff::Ratio { num: r.num, den: r.den }
}

/// The tape's frame type of FFmpeg's.
pub fn frame_type(t: ff::FrameType) -> FrameType {
    match t {
        ff::FrameType::Idr => FrameType::Idr,
        ff::FrameType::I => FrameType::I,
        ff::FrameType::P => FrameType::P,
        ff::FrameType::B => FrameType::B,
        ff::FrameType::Unknown => FrameType::Picture,
        ff::FrameType::Sound => FrameType::Sound,
        ff::FrameType::Other => FrameType::Other,
    }
}
