//! A synthetic recording for tests and benches: flat grey scenes with hard cuts, stamped frame indices, a tone, a jump.

use std::collections::HashMap;
use std::path::Path;

use exact_units::Millis;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::{ChannelLayout, Packet, Rational, codec, encoder, format, frame};

use crate::error::{FfmpegError, ff};
use crate::video::probe::{H264Shape, h264_encoder};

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
    /// Frames per second: the time base's ticks a second, and a frame's length where `durations` is empty.
    pub fps: i32,
    /// A variable rate: frame `i` lasts `durations[i % len]` ticks of 1/`fps` s; empty for a constant rate.
    pub durations: Vec<u32>,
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

/// How [`write_with`] writes a recording: its sound's rate, where its timestamps start, and its GOP shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteOptions {
    /// The tone's sample rate.
    pub audio_rate: i32,
    /// The first frame's and the first sample's timestamp: a later part of a longer recording.
    pub start: Millis<i64>,
    /// Every keyframe an IDR picture, decodable on its own; off keeps the open-GOP recovery points libx264 would
    /// otherwise use with B-frames, for callers that still need that shape.
    pub closed_gop: bool,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self { audio_rate: AUDIO_RATE, start: Millis::new(0), closed_gop: true }
    }
}

/// Write `rec` to `path`, H.264 and AAC in the container its extension names.
pub fn write(path: &Path, rec: &Recording) -> Result<(), FfmpegError> {
    write_with(path, rec, WriteOptions::default())
}

/// Write `rec` to `path` as `options` say, H.264 and AAC in the container its extension names.
pub fn write_with(path: &Path, rec: &Recording, options: WriteOptions) -> Result<(), FfmpegError> {
    ffmpeg_next::init().map_err(ff("start"))?;
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Error);
    let mut output = format::output(path).map_err(ff("create the file"))?;
    let global = output.format().flags().contains(format::Flags::GLOBAL_HEADER);
    let mut video = video_encoder(rec, &options, global)?;
    output.add_stream(video.codec()).map_err(ff("add a stream"))?.set_parameters(&video);
    let mut audio = if rec.audio {
        Some(audio_encoder(global, options.audio_rate)?)
    } else {
        None
    };
    if let Some(a) = &audio {
        output.add_stream(a.codec()).map_err(ff("add a stream"))?.set_parameters(a);
    }
    output.write_header().map_err(ff("write the header"))?;
    scenes(rec, options.start, &mut video, &mut output)?;
    if let Some(a) = audio.as_mut() {
        tone(rec, options, a, &mut output)?;
    }
    output.write_trailer().map_err(ff("write the trailer"))
}

/// The frames of the file, outside its jump.
fn scenes(
    rec: &Recording,
    start: Millis<i64>,
    video: &mut encoder::Video,
    output: &mut format::context::Output,
) -> Result<(), FfmpegError> {
    let vtb = Rational::new(1, rec.fps);
    let first = start.get() * i64::from(rec.fps) / 1000;
    let end = rec.length.get() * i64::from(rec.fps) / 1000;
    let mut picture = frame::Video::new(Pixel::YUV420P, rec.width, rec.height);
    let mut durations = HashMap::new();
    let (mut i, mut pts) = (0i64, 0i64);
    while pts < end {
        let duration = frame_duration(rec, i);
        let t = pts * 1000 / i64::from(rec.fps);
        if !skipped(rec, t) {
            picture.data_mut(0).fill(level(rec, Millis::new(t)));
            if rec.stamp {
                let stride = picture.stride(0);
                put_stamp(picture.data_mut(0), stride, i);
            }
            picture.data_mut(1).fill(128);
            picture.data_mut(2).fill(128);
            picture.set_pts(Some(first + pts));
            durations.insert(first + pts, duration);
            video.send_frame(&picture).map_err(ff("encode video"))?;
            drain(video, output, &mut durations, vtb)?;
        }
        (i, pts) = (i + 1, pts + duration);
    }
    video.send_eof().map_err(ff("encode video"))?;
    drain(video, output, &mut durations, vtb)
}

/// Frame `i`'s length in ticks of 1/`fps` s.
fn frame_duration(rec: &Recording, i: i64) -> i64 {
    let n = u64::try_from(rec.durations.len()).unwrap_or(u64::MAX).max(1);
    let k = u64::try_from(i).ok().map(|i| i % n).and_then(|k| usize::try_from(k).ok());
    match k.and_then(|k| rec.durations.get(k)) {
        Some(d) => i64::from(*d).max(1),
        None => 1,
    }
}

/// Each frame of `rec` outside its jump as written: from its start to its own end, ns from tick 0.
pub fn frame_spans(rec: &Recording) -> Vec<(i64, i64)> {
    let end = rec.length.get() * i64::from(rec.fps) / 1000;
    let ns = |pts: i64| pts * 1_000_000_000 / i64::from(rec.fps);
    let (mut i, mut pts, mut spans) = (0i64, 0i64, Vec::new());
    while pts < end {
        let duration = frame_duration(rec, i);
        if !skipped(rec, pts * 1000 / i64::from(rec.fps)) {
            spans.push((ns(pts), ns(pts + duration)));
        }
        (i, pts) = (i + 1, pts + duration);
    }
    spans
}

fn video_encoder(rec: &Recording, options: &WriteOptions, global: bool) -> Result<encoder::Video, FfmpegError> {
    let shape = H264Shape {
        width: rec.width,
        height: rec.height,
        fps: rec.fps,
        gop: rec.gop,
        b_frames: rec.b_frames,
        closed_gop: options.closed_gop,
    };
    h264_encoder(shape, global)
}

fn audio_encoder(global: bool, rate: i32) -> Result<encoder::Audio, FfmpegError> {
    let codec = encoder::find(codec::Id::AAC).ok_or_else(|| FfmpegError::NoEncoder { name: "aac".to_owned() })?;
    let mut enc = codec::context::Context::new_with_codec(codec).encoder().audio().map_err(ff("make an encoder"))?;
    enc.set_rate(rate);
    enc.set_format(format::Sample::F32(Layout::Planar));
    enc.set_channel_layout(ChannelLayout::STEREO);
    enc.set_time_base(Rational::new(1, rate));
    if global {
        enc.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    enc.open().map_err(ff("open an encoder"))
}

/// A 440 Hz tone over the file, outside its jump, in the encoder's frames.
fn tone(rec: &Recording, options: WriteOptions, enc: &mut encoder::Audio, output: &mut format::context::Output) -> Result<(), FfmpegError> {
    let rate = options.audio_rate;
    let tb = Rational::new(1, rate);
    let size = enc.frame_size().max(1) as usize;
    let total = rec.length.get() * i64::from(rate) / 1000;
    let first = options.start.get() * i64::from(rate) / 1000;
    let mut at = 0i64;
    while at < total {
        let t = at * 1000 / i64::from(rate);
        if !skipped(rec, t) {
            let mut f = frame::Audio::new(format::Sample::F32(Layout::Planar), size, ChannelLayout::STEREO);
            f.set_rate(rate.cast_unsigned());
            f.set_pts(Some(first + at));
            for ch in 0..2 {
                for (k, v) in f.plane_mut::<f32>(ch).iter_mut().enumerate() {
                    let n = (at + i64::try_from(k).expect("a frame is short")) as f64 / f64::from(rate);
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

fn drain(
    enc: &mut encoder::Video,
    output: &mut format::context::Output,
    durations: &mut HashMap<i64, i64>,
    tb: Rational,
) -> Result<(), FfmpegError> {
    let otb = output.stream(0).map_or(tb, |s| s.time_base());
    let mut packet = Packet::empty();
    while enc.receive_packet(&mut packet).is_ok() {
        // the frame's own length; without one the muxer's edit list ends at the last frame's start and drops it
        let duration = packet.pts().and_then(|pts| durations.remove(&pts)).unwrap_or(1);
        packet.set_duration(duration);
        packet.set_stream(0);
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
