//! A stream's parameters taken out of the packet that carries them.

use eventfull_core::{
    SideData, SideDataOwned, SoundParams, SoundParamsOwned, StreamMedia, StreamMediaOwned, StreamParams, StreamParamsOwned, VideoParams,
    VideoParamsOwned,
};

use crate::error::PacketTrackError;

/// The parameters `p`, borrowed from a packet, on their own.
///
/// What a newer writer says a stream decodes to is taken as [StreamMediaOwned::Other].
pub fn own_params(p: &StreamParams<'_>) -> Result<StreamParamsOwned, PacketTrackError> {
    Ok(StreamParamsOwned {
        index: p.index,
        kind: p.kind,
        codec: p.codec.to_owned(),
        codec_tag: p.codec_tag,
        time_base: p.time_base,
        extradata: p.extradata.as_slice().to_vec(),
        bit_rate: p.bit_rate,
        bits_per_coded_sample: p.bits_per_coded_sample,
        bits_per_raw_sample: p.bits_per_raw_sample,
        profile: p.profile,
        level: p.level,
        side_data: own_side_data(&p.side_data)?,
        media: match &p.media {
            StreamMedia::Video(v) => StreamMediaOwned::Video(video(v)),
            StreamMedia::Sound(s) => StreamMediaOwned::Sound(sound(s)),
            StreamMedia::Other | StreamMedia::Unknown(_) => StreamMediaOwned::Other,
        },
    })
}

/// Side data borrowed from a packet, on its own.
pub fn own_side_data(list: &shrink_wrap::RefVec<'_, SideData<'_>>) -> Result<Vec<SideDataOwned>, PacketTrackError> {
    list.iter()
        .map(|d| {
            let d = d.map_err(PacketTrackError::Decode)?;
            Ok(SideDataOwned { kind: d.kind, bytes: d.bytes.as_slice().to_vec() })
        })
        .collect()
}

fn video(v: &VideoParams<'_>) -> VideoParamsOwned {
    VideoParamsOwned {
        width: v.width,
        height: v.height,
        format: v.format.map(str::to_owned),
        sample_aspect: v.sample_aspect,
        frame_rate: v.frame_rate,
        field_order: v.field_order,
        color_range: v.color_range,
        color_primaries: v.color_primaries,
        color_trc: v.color_trc,
        color_space: v.color_space,
        chroma_location: v.chroma_location,
        video_delay: v.video_delay,
    }
}

fn sound(s: &SoundParams<'_>) -> SoundParamsOwned {
    SoundParamsOwned {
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
