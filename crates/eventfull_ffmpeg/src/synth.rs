//! A synthetic recording for tests and benches: flat grey scenes with hard cuts, stamped frame indices, a tone, a jump.

use std::path::Path;

use exact_units::Millis;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::{ChannelLayout, Dictionary, Packet, Rational, codec, encoder, format, frame};

use crate::error::{FfmpegError, ff};

/// Width of the small files the tests use.
pub const WIDTH: u32 = 320;
/// Height of the small files the tests use.
pub const HEIGHT: u32 = 180;
/// Sample rate of the synthetic audio.
pub const AUDIO_RATE: i32 = 48_000;

/// What the synthetic file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    /// Width in pixels, at least the stamp's 320.
    pub width: u32,
    /// Height in pixels, at least the stamp's 16 rows.
    pub height: u32,
    /// How long it is.
    pub length: Millis<i64>,
    /// Frames per second.
    pub fps: i32,
    /// A keyframe every this many frames.
    pub gop: u32,
    /// The hard cuts: each starts a scene of another grey level.
    pub cuts: Vec<Millis<i64>>,
    /// A range with no frames and no samples: the timestamps jump over it.
    pub jump: Option<(Millis<i64>, Millis<i64>)>,
    /// A tone on both channels.
    pub audio: bool,
    /// B-frames between the encoder's reference frames: frames decode out of their display order.
    pub b_frames: u32,
    /// Each frame carries its index in its top rows, read back by [`stamp`].
    pub stamp: bool,
}

/// Rows of the band that holds a frame's index.
const STAMP_ROWS: usize = 16;
/// Bits of the index, one block each across the band.
const STAMP_BITS: usize = 10;
/// Width of a bit's block in pixels.
const STAMP_BLOCK: usize = 32;

/// The index a frame carries in its top rows, from its luma plane of `stride` bytes a row.
pub fn stamp(luma: &[u8], stride: usize) -> u32 {
    let block = STAMP_BLOCK;
    (0..STAMP_BITS)
        .filter(|bit| {
            let at = (STAMP_ROWS / 2) * stride + bit * block + block / 2;
            luma.get(at).is_some_and(|v| *v > 128)
        })
        .map(|bit| 1 << bit)
        .sum()
}

/// Write `index` into the top rows of `luma`, `stride` bytes a row.
fn put_stamp(luma: &mut [u8], stride: usize, index: i64) {
    let block = STAMP_BLOCK;
    for row in 0..STAMP_ROWS {
        for bit in 0..STAMP_BITS {
            let v = if index >> bit & 1 == 1 { 235 } else { 16 };
            let from = row * stride + bit * block;
            if let Some(px) = luma.get_mut(from..from + block) {
                px.fill(v);
            }
        }
    }
}

/// The grey level of the scene at `t`: each cut moves to the next level.
pub fn level(rec: &Recording, t: Millis<i64>) -> u8 {
    let scene = rec.cuts.iter().filter(|c| **c <= t).count();
    const LEVELS: [u8; 7] = [40, 200, 90, 160, 20, 230, 120];
    LEVELS.iter().cycle().nth(scene).copied().unwrap_or(LEVELS[0])
}

/// Whether `t` is inside the file's jump.
fn skipped(rec: &Recording, t: i64) -> bool {
    rec.jump.is_some_and(|(a, b)| a.get() <= t && t < b.get())
}

/// Write `rec` to `path`, H.264 and AAC in the container its extension names.
pub fn write(path: &Path, rec: &Recording) -> Result<(), FfmpegError> {
    ffmpeg_next::init().map_err(ff("start"))?;
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Error);
    let mut output = format::output(path).map_err(ff("create the file"))?;
    let global = output.format().flags().contains(format::Flags::GLOBAL_HEADER);
    let mut video = video_encoder(rec, global)?;
    output.add_stream(video.codec()).map_err(ff("add a stream"))?.set_parameters(&video);
    let mut audio = if rec.audio { Some(audio_encoder(global)?) } else { None };
    if let Some(a) = &audio {
        output.add_stream(a.codec()).map_err(ff("add a stream"))?.set_parameters(a);
    }
    output.write_header().map_err(ff("write the header"))?;
    scenes(rec, &mut video, &mut output)?;
    if let Some(a) = audio.as_mut() {
        tone(rec, a, &mut output)?;
    }
    output.write_trailer().map_err(ff("write the trailer"))
}

/// The frames of the file, outside its jump.
fn scenes(rec: &Recording, video: &mut encoder::Video, output: &mut format::context::Output) -> Result<(), FfmpegError> {
    let vtb = Rational::new(1, rec.fps);
    let frames = rec.length.get() * i64::from(rec.fps) / 1000;
    let mut picture = frame::Video::new(Pixel::YUV420P, rec.width, rec.height);
    for i in 0..frames {
        let t = i * 1000 / i64::from(rec.fps);
        if skipped(rec, t) {
            continue;
        }
        picture.data_mut(0).fill(level(rec, Millis::new(t)));
        if rec.stamp {
            let stride = picture.stride(0);
            put_stamp(picture.data_mut(0), stride, i);
        }
        picture.data_mut(1).fill(128);
        picture.data_mut(2).fill(128);
        picture.set_pts(Some(i));
        video.send_frame(&picture).map_err(ff("encode video"))?;
        drain(video, output, 0, vtb)?;
    }
    video.send_eof().map_err(ff("encode video"))?;
    drain(video, output, 0, vtb)
}

fn video_encoder(rec: &Recording, global: bool) -> Result<encoder::Video, FfmpegError> {
    let codec = encoder::find_by_name("libx264").ok_or_else(|| FfmpegError::NoEncoder { name: "libx264".to_owned() })?;
    let mut enc = codec::context::Context::new_with_codec(codec).encoder().video().map_err(ff("make an encoder"))?;
    enc.set_width(rec.width);
    enc.set_height(rec.height);
    enc.set_format(Pixel::YUV420P);
    enc.set_time_base(Rational::new(1, rec.fps));
    enc.set_frame_rate(Some(Rational::new(rec.fps, 1)));
    enc.set_gop(rec.gop);
    enc.set_max_b_frames(rec.b_frames as usize);
    if global {
        enc.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    let mut options = Dictionary::new();
    options.set("preset", "ultrafast");
    options.set("sc_threshold", "0");
    enc.open_with(options).map_err(ff("open an encoder"))
}

fn audio_encoder(global: bool) -> Result<encoder::Audio, FfmpegError> {
    let codec = encoder::find(codec::Id::AAC).ok_or_else(|| FfmpegError::NoEncoder { name: "aac".to_owned() })?;
    let mut enc = codec::context::Context::new_with_codec(codec).encoder().audio().map_err(ff("make an encoder"))?;
    enc.set_rate(AUDIO_RATE);
    enc.set_format(format::Sample::F32(Layout::Planar));
    enc.set_channel_layout(ChannelLayout::STEREO);
    enc.set_time_base(Rational::new(1, AUDIO_RATE));
    if global {
        enc.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    enc.open().map_err(ff("open an encoder"))
}

/// A 440 Hz tone over the file, outside its jump, in the encoder's frames.
fn tone(rec: &Recording, enc: &mut encoder::Audio, output: &mut format::context::Output) -> Result<(), FfmpegError> {
    let tb = Rational::new(1, AUDIO_RATE);
    let size = enc.frame_size().max(1) as usize;
    let total = rec.length.get() * i64::from(AUDIO_RATE) / 1000;
    let mut at = 0i64;
    while at < total {
        let t = at * 1000 / i64::from(AUDIO_RATE);
        if !skipped(rec, t) {
            let mut f = frame::Audio::new(format::Sample::F32(Layout::Planar), size, ChannelLayout::STEREO);
            f.set_rate(AUDIO_RATE.cast_unsigned());
            f.set_pts(Some(at));
            for ch in 0..2 {
                for (k, v) in f.plane_mut::<f32>(ch).iter_mut().enumerate() {
                    let n = (at + i64::try_from(k).expect("a frame is short")) as f64 / f64::from(AUDIO_RATE);
                    *v = (0.2 * (2.0 * std::f64::consts::PI * 440.0 * n).sin()) as f32;
                }
            }
            enc.send_frame(&f).map_err(ff("encode audio"))?;
            drain_audio(enc, output, tb)?;
        }
        at += i64::try_from(size).expect("a frame is short");
    }
    enc.send_eof().map_err(ff("encode audio"))?;
    drain_audio(enc, output, tb)
}

fn drain(enc: &mut encoder::Video, output: &mut format::context::Output, index: usize, tb: Rational) -> Result<(), FfmpegError> {
    let otb = output.stream(index).map_or(tb, |s| s.time_base());
    let mut packet = Packet::empty();
    while enc.receive_packet(&mut packet).is_ok() {
        // one frame each; without a duration the muxer's edit list ends at the last frame's start and drops it
        packet.set_duration(1);
        packet.set_stream(index);
        packet.rescale_ts(tb, otb);
        packet.write_interleaved(output).map_err(ff("write"))?;
    }
    Ok(())
}

fn drain_audio(enc: &mut encoder::Audio, output: &mut format::context::Output, tb: Rational) -> Result<(), FfmpegError> {
    let otb = output.stream(1).map_or(tb, |s| s.time_base());
    let mut packet = Packet::empty();
    while enc.receive_packet(&mut packet).is_ok() {
        packet.set_stream(1);
        packet.rescale_ts(tb, otb);
        packet.write_interleaved(output).map_err(ff("write"))?;
    }
    Ok(())
}
