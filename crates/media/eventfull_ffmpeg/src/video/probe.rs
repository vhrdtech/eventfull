//! Whether a GPU decoder works on this PC: a short generated clip decoded on it from a keyframe after its first.
//!
//! A device that opens may still fail to decode. VA-API's V4L2 request driver for Apple's AVD opens on an M1
//! and decodes a file from its start, but fails at the first picture of a decode that starts at a later keyframe
//! of a stream with B-frames whose headers the container keeps (MP4, Matroska): the decode every seek starts. It
//! decodes there where the stream repeats its headers at each keyframe. The probe decodes as a file's seek does,
//! its headers apart, and compares the pictures with the CPU's, which H.264 makes bit-exact.

use eventfull_picture::HwDecode;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Dictionary, Packet, Rational, codec, decoder, encoder, frame};

use crate::error::{FfmpegError, ff};
use crate::hw;
use crate::nodes::{DecodedBy, render_nodes};

/// The probe clip's width, pixels: the synthetic recordings' size, which every decoder takes.
const PROBE_WIDTH: u32 = 320;
/// The probe clip's height, pixels.
const PROBE_HEIGHT: u32 = 180;
/// Frames in the probe clip: two groups of pictures.
const PROBE_FRAMES: i64 = 16;
/// A keyframe every this many frames of the probe clip.
const PROBE_GOP: u32 = 8;
/// B-frames between the probe clip's reference frames.
const PROBE_B_FRAMES: u32 = 2;

/// How an H.264 encoder of libx264 codes a video.
#[derive(Debug, Clone, Copy)]
pub(crate) struct H264Shape {
    /// Width, pixels.
    pub(crate) width: u32,
    /// Height, pixels.
    pub(crate) height: u32,
    /// Frames per second: the time base's ticks a second.
    pub(crate) fps: i32,
    /// A keyframe every this many frames.
    pub(crate) gop: u32,
    /// B-frames between reference frames.
    pub(crate) b_frames: u32,
    /// Every keyframe an IDR picture, decodable on its own; off leaves libx264 free to use open-GOP recovery points.
    pub(crate) closed_gop: bool,
}

/// An open libx264 encoder of `shape`, its headers global where the container keeps them apart from the stream.
pub(crate) fn h264_encoder(shape: H264Shape, global: bool) -> Result<encoder::Video, FfmpegError> {
    let codec = encoder::find_by_name("libx264").ok_or_else(|| FfmpegError::NoEncoder { name: "libx264".to_owned() })?;
    let mut enc = codec::context::Context::new_with_codec(codec).encoder().video().map_err(ff("make an encoder"))?;
    enc.set_width(shape.width);
    enc.set_height(shape.height);
    enc.set_format(Pixel::YUV420P);
    enc.set_time_base(Rational::new(1, shape.fps));
    enc.set_frame_rate(Some(Rational::new(shape.fps, 1)));
    enc.set_gop(shape.gop);
    enc.set_max_b_frames(shape.b_frames as usize);
    // set_flags overwrites rather than ORs, so both flags are combined here
    let mut flags = codec::Flags::empty();
    if global {
        flags |= codec::Flags::GLOBAL_HEADER;
    }
    if shape.closed_gop {
        flags |= codec::Flags::CLOSED_GOP;
    }
    if !flags.is_empty() {
        enc.set_flags(flags);
    }
    let mut options = Dictionary::new();
    options.set("preset", "ultrafast");
    options.set("sc_threshold", "0");
    enc.open_with(options).map_err(ff("open an encoder"))
}

/// Whether `decode` decodes the probe clip on this PC as the CPU does, VA-API on any graphics chip; the CPU always does.
///
/// Without libx264 no clip is made and no GPU counts.
pub(crate) fn decodes(decode: HwDecode) -> bool {
    if decode == HwDecode::Software {
        return true;
    }
    let Ok((params, packets)) = clip() else {
        return false;
    };
    // the second keyframe in decode order: where a seek into the clip starts
    let Some(from) = packets.iter().enumerate().skip(1).find(|(_, p)| p.is_key()).map(|(i, _)| i) else {
        return false;
    };
    let tail = packets.get(from..).unwrap_or_default();
    let at = |device, node| lumas(&params, tail, DecodedBy { device, node });
    let Ok(cpu) = at(HwDecode::Software, None) else {
        return false;
    };
    let nodes = if decode == HwDecode::Vaapi { render_nodes() } else { Vec::new() };
    let mut places = nodes.into_iter().map(Some).chain([None]);
    places.any(|node| at(decode, node).is_ok_and(|gpu| !gpu.is_empty() && gpu == cpu))
}

/// The probe clip: its codec parameters, which hold its headers, and its packets in decode order, a gradient
/// moving across each frame.
fn clip() -> Result<(codec::Parameters, Vec<Packet>), FfmpegError> {
    let shape = H264Shape {
        width: PROBE_WIDTH,
        height: PROBE_HEIGHT,
        fps: 30,
        gop: PROBE_GOP,
        b_frames: PROBE_B_FRAMES,
        closed_gop: true,
    };
    let mut enc = h264_encoder(shape, true)?;
    let mut picture = frame::Video::new(Pixel::YUV420P, PROBE_WIDTH, PROBE_HEIGHT);
    let mut packets = Vec::new();
    for i in 0..PROBE_FRAMES {
        let stride = picture.stride(0);
        for (y, row) in picture.data_mut(0).chunks_mut(stride).enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                *v = 16 + ((x + y + 6 * i as usize) % 200) as u8;
            }
        }
        picture.data_mut(1).fill(128);
        picture.data_mut(2).fill(128);
        picture.set_pts(Some(i));
        enc.send_frame(&picture).map_err(ff("encode video"))?;
        receive(&mut enc, &mut packets);
    }
    enc.send_eof().map_err(ff("encode video"))?;
    receive(&mut enc, &mut packets);
    Ok((codec::Parameters::from(&*enc), packets))
}

/// Move the packets `enc` has ready into `packets`.
fn receive(enc: &mut encoder::Video, packets: &mut Vec<Packet>) {
    let mut packet = Packet::empty();
    while enc.receive_packet(&mut packet).is_ok() {
        packets.push(std::mem::replace(&mut packet, Packet::empty()));
    }
}

/// The luma rows of each picture `packets` of a stream of `params` decode to at `place`; an error where a picture
/// is not decoded there.
fn lumas(params: &codec::Parameters, packets: &[Packet], place: DecodedBy) -> Result<Vec<Vec<u8>>, FfmpegError> {
    let decode = place.device;
    let codec = decoder::find(codec::Id::H264).ok_or(FfmpegError::NoDevice { fallback: decode })?;
    let mut context = codec::context::Context::from_parameters(params.clone()).map_err(ff("open the video decoder"))?;
    let device = match decode {
        HwDecode::Software => None,
        _ => Some(hw::attach(place, &codec, &mut context).ok_or(FfmpegError::NoDevice { fallback: decode })?),
    };
    let mut decoder = context.decoder().video().map_err(ff("open the video decoder"))?;
    let (mut decoded, mut copied, mut out) = (frame::Video::empty(), frame::Video::empty(), Vec::new());
    let mut drain = |decoder: &mut decoder::Video, out: &mut Vec<Vec<u8>>| -> Result<(), FfmpegError> {
        while decoder.receive_frame(&mut decoded).is_ok() {
            let frame = match device {
                None => &decoded,
                Some(pixel) if decoded.format() == pixel => {
                    hw::download(&decoded, &mut copied)?;
                    &copied
                }
                Some(_) => return Err(FfmpegError::NoDevice { fallback: decode }),
            };
            let (width, stride) = (frame.width() as usize, frame.stride(0));
            let rows = frame.data(0).chunks(stride).take(frame.height() as usize);
            out.push(rows.flat_map(|row| row.get(..width).unwrap_or_default()).copied().collect());
        }
        Ok(())
    };
    for packet in packets {
        decoder.send_packet(packet).map_err(ff("decode the video"))?;
        drain(&mut decoder, &mut out)?;
    }
    decoder.send_eof().map_err(ff("decode the video"))?;
    drain(&mut decoder, &mut out)?;
    Ok(out)
}
