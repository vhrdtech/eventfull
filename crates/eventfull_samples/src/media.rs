//! A video stream's packet track and keys track as `eventfull_packets` writes them (TL-124), without FFmpeg.
//!
//! H.264 at 30 frames a second, an IDR picture every 30 frames, two B-frames between references. Packets
//! come in decode order: a packet starts at its decode tick and shows at its frame's presentation tick, so an IDR
//! picture shows a frame after it decodes, where its key is (TL-142).

use eventfull_core::{
    EventsDef, FrameType, ItemsOwned, KEY_PATH, Key, PACKET_PATH, PacketOwned, Ratio32, RunId, StreamKind, StreamMediaOwned,
    StreamParamsOwned, StreamSetupOwned, TypeRefOwned, VideoParamsOwned,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, Ends, TrackDefOwned, TrackKindOwned};

use crate::SampleError;

/// One frame of the stream, ns: 1/30 s.
pub const VIDEO_FRAME_NS: i64 = 33_333_333;
/// Frames from one IDR picture to the next.
pub(crate) const VIDEO_GOP: u64 = 30;
/// B-frames between two references.
pub(crate) const VIDEO_B_FRAMES: u64 = 2;
/// The stream's time base, units a second.
const TIME_BASE: i64 = 90_000;
/// An IDR picture's size in bytes.
const IDR_BYTES: usize = 24_000;

/// A packet of the stream with where it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VideoPacket {
    /// Its decode tick: the item's start.
    pub(crate) start: Tick,
    /// Its frame's presentation tick.
    pub(crate) shown: Tick,
    /// What kind of picture it is.
    pub(crate) frame_type: FrameType,
    /// The [PacketOwned]'s bytes.
    pub(crate) payload: Vec<u8>,
}

/// The presentation numbers of `frames` frames in decode order: each group's IDR picture, then each reference before
/// the B-frames it ends.
fn decode_order(frames: u64) -> Vec<u64> {
    let mut order = Vec::new();
    let mut start = 0;
    while start < frames {
        let end = (start + VIDEO_GOP).min(frames);
        order.push(start);
        let mut prev = start;
        while prev + 1 < end {
            let reference = (prev + VIDEO_B_FRAMES + 1).min(end - 1);
            order.push(reference);
            order.extend(prev + 1..reference);
            prev = reference;
        }
        start = end;
    }
    order
}

/// The stream's parameters, on its first packet.
fn setup() -> StreamSetupOwned {
    StreamSetupOwned {
        origin_ns: 0,
        params: StreamParamsOwned {
            index: 0,
            kind: StreamKind::Video,
            codec: "h264".into(),
            codec_tag: 0,
            time_base: Ratio32 { num: 1, den: 90_000 },
            extradata: vec![0, 0, 0, 1],
            bit_rate: 0,
            bits_per_coded_sample: 0,
            bits_per_raw_sample: 8,
            profile: 100,
            level: 40,
            side_data: Vec::new(),
            media: StreamMediaOwned::Video(VideoParamsOwned {
                width: 1920,
                height: 1080,
                format: Some("yuv420p".into()),
                sample_aspect: Ratio32 { num: 1, den: 1 },
                frame_rate: Some(Ratio32 { num: 30, den: 1 }),
                field_order: 1,
                color_range: 1,
                color_primaries: 1,
                color_trc: 1,
                color_space: 1,
                chroma_location: 1,
                video_delay: 2,
            }),
        },
    }
}

/// The packets of `frames` frames in decode order. The first decodes at tick 0 and shows a frame later.
///
/// # Errors
///
/// A packet's bytes could not be written.
pub(crate) fn video_packets(frames: u64) -> Result<Vec<VideoPacket>, SampleError> {
    let order = decode_order(frames);
    let mut group = 0;
    let mut out = Vec::with_capacity(order.len());
    for (i, &n) in order.iter().enumerate() {
        let item = i as u64;
        let at = n % VIDEO_GOP;
        let frame_type = if at == 0 {
            group = item;
            FrameType::Idr
        } else if at.is_multiple_of(VIDEO_B_FRAMES + 1) || n + 1 == frames || at + 1 == VIDEO_GOP {
            FrameType::P
        } else {
            FrameType::B
        };
        let len = match frame_type {
            FrameType::Idr => IDR_BYTES,
            FrameType::P => 6_000 + (n * 97 % 2_000) as usize,
            _ => 1_500 + (n * 61 % 1_000) as usize,
        };
        let mut padded = vec![0x5a; len];
        padded.resize(len + eventfull_core::PACKET_PADDING, 0);
        let pts = n.cast_signed() * TIME_BASE / 30 + TIME_BASE / 30;
        let shown = Tick((n.cast_signed() + 1) * VIDEO_FRAME_NS);
        let p = PacketOwned {
            pts: Some(pts),
            dts: Some(item.cast_signed() * TIME_BASE / 30),
            duration: TIME_BASE / 30,
            frame: Some(shown),
            frame_type,
            keyframe: frame_type == FrameType::Idr,
            group: Some(group),
            setup_item: 0,
            setup: (i == 0).then(setup),
            side_data: Vec::new(),
            padded,
        };
        let payload = p.to_ww_bytes_owned()?;
        out.push(VideoPacket {
            start: Tick(item.cast_signed() * VIDEO_FRAME_NS),
            shown,
            frame_type,
            payload,
        });
    }
    Ok(out)
}

/// The bytes of the key of packet `item` of run `run`, a picture of `frame_type`.
///
/// # Errors
///
/// The key's bytes could not be written.
pub(crate) fn key_payload(run: RunId, item: u64, frame_type: FrameType) -> Result<Vec<u8>, SampleError> {
    let key = Key { run, item, frame_type, ordinal: None };
    let mut buf = [0u8; 64];
    let bytes = key.to_ww_bytes(&mut buf)?;
    Ok(bytes.to_vec())
}

/// The definition of the packet track `label`, number `number`, on clock `clock`; its keys track is `label.keys`.
pub(crate) fn packets_def(label: &str, clock: u32, number: u32) -> TrackDefOwned {
    media_def(label, (clock, number), PACKET_PATH, EventsDef { ends: Ends::Spans, flags: true })
}

/// The definition of a packet track's keys track `label`, number `number`, on clock `clock`.
pub(crate) fn keys_def(label: &str, clock: u32, number: u32) -> TrackDefOwned {
    media_def(label, (clock, number), KEY_PATH, EventsDef::INSTANTS)
}

fn media_def(label: &str, (clock, number): (u32, u32), path: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0x5a3e, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(clock),
        dimensions: vec![DimensionOwned { name: "input".into(), value: label.into() }],
        items: ItemsOwned::ShrinkWrap(TypeRefOwned {
            bundle: eventfull_core::SNAPSHOT_API_HASH.to_vec(),
            krate: eventfull_core::crate_version().make_owned(),
            path: path.to_owned(),
        }),
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(kind),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}
