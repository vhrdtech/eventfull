//! A stream's codec parameters as plain data: what a decoder or a muxer needs to take its packets.
//!
//! ffmpeg-next reads only a few fields of FFmpeg's `AVCodecParameters`; the others, the extradata among them, are
//! read here from the struct itself.

use ffmpeg_next::ffi::{AVChannelOrder, AVCodecParameters};
use ffmpeg_next::{Rational, codec};

use crate::pump::PacketKind;

/// A ratio of two integers, as FFmpeg gives time bases and aspect ratios.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ratio {
    /// Numerator.
    pub num: i32,
    /// Denominator.
    pub den: i32,
}

impl From<Rational> for Ratio {
    fn from(r: Rational) -> Self {
        Self { num: r.numerator(), den: r.denominator() }
    }
}

impl From<Ratio> for Rational {
    fn from(r: Ratio) -> Self {
        Self::new(r.num, r.den)
    }
}

/// A stream's parameters: its codec, the codec's setup bytes and what the codec's packets decode to.
///
/// Numbers that name a codec property (colour, field order) are FFmpeg's, which follow ITU-T H.273 where it has one;
/// codecs and formats go by FFmpeg's names, which stay the same across its versions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamParams {
    /// The stream's index in its file, or 0 for an encoder's one stream.
    pub index: usize,
    /// Which stream it is.
    pub kind: PacketKind,
    /// The codec by FFmpeg's name: `h264`, `aac`, `mjpeg`.
    pub codec: String,
    /// The container's tag of the codec (`avc1`), 0 where none.
    pub codec_tag: u32,
    /// The time base of the packets' timestamps.
    pub time_base: Ratio,
    /// The codec's setup bytes, empty where it has none: H.264's SPS and PPS, AAC's AudioSpecificConfig.
    pub extradata: Vec<u8>,
    /// Bits a second, 0 where unknown.
    pub bit_rate: i64,
    /// Bits a coded sample, 0 where unknown.
    pub bits_per_coded_sample: i32,
    /// Bits a sample before coding, 0 where unknown.
    pub bits_per_raw_sample: i32,
    /// The codec's profile, FFmpeg's number; negative where unknown.
    pub profile: i32,
    /// The codec's level; negative where unknown.
    pub level: i32,
    /// The stream's own side data (a display matrix), by FFmpeg's `AVPacketSideDataType` number.
    pub side_data: Vec<(u32, Vec<u8>)>,
    /// What its packets decode to.
    pub media: MediaParams,
}

/// What a stream's packets decode to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MediaParams {
    /// Pictures.
    Video(VideoParams),
    /// Sound.
    Sound(SoundParams),
    /// Anything else: timed metadata, subtitles.
    Other,
}

/// A video stream's pictures.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VideoParams {
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// The pixel format by FFmpeg's name, `yuv420p`; `None` where unknown.
    pub format: Option<String>,
    /// The pixels' aspect ratio; 0/1 where unknown.
    pub sample_aspect: Ratio,
    /// The frame rate, where the stream gives one.
    pub frame_rate: Option<Ratio>,
    /// Field order: 0 unknown, 1 progressive, then FFmpeg's interlaced orders.
    pub field_order: u32,
    /// Colour range: 0 unknown, 1 video range, 2 full range.
    pub color_range: u32,
    /// Colour primaries, H.273.
    pub color_primaries: u32,
    /// Transfer characteristics, H.273.
    pub color_trc: u32,
    /// Matrix coefficients, H.273.
    pub color_space: u32,
    /// Chroma sample location, FFmpeg's number.
    pub chroma_location: u32,
    /// Frames a decoder holds before its first output: the reorder delay of B-frames.
    // spirit-level: allow(C0033) a count of frames, the field of eventfull_core's saved StreamParams it maps to
    pub video_delay: u32,
}

/// A sound stream's samples.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SoundParams {
    /// Samples a second.
    pub rate: u32,
    /// Channels.
    pub channels: u16,
    /// Which speakers the channels are, FFmpeg's native mask; 0 where the layout names none.
    pub layout_mask: u64,
    /// The sample format by FFmpeg's name, `fltp`; `None` where unknown.
    pub format: Option<String>,
    /// Samples a channel in each packet, 0 where it varies.
    pub frame_size: u32,
    /// Bytes of a block, for codecs that have them.
    pub block_align: u32,
    /// Samples the encoder put before the sound: AAC's priming.
    pub initial_padding: u32,
    /// Samples the encoder put after the sound.
    pub trailing_padding: u32,
    /// Samples to decode before a seek's target to get it right.
    pub seek_preroll: u32,
}

/// The fields of FFmpeg's parameters that tell whether a stream changed, without copying anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    codec: u32,
    format: i32,
    width: i32,
    height: i32,
    rate: i32,
    channels: i32,
    extradata: Vec<u8>,
}

impl Fingerprint {
    /// Whether `params` still match.
    pub(crate) fn matches(&self, params: &codec::Parameters) -> bool {
        let p = raw(params);
        self.codec == p.codec_id as u32
            && self.format == p.format
            && self.width == p.width
            && self.height == p.height
            && self.rate == p.sample_rate
            && self.channels == p.ch_layout.nb_channels
            && self.extradata.as_slice() == extradata(p)
    }
}

/// The parameters' own struct: ffmpeg-next reads only a few of its fields.
fn raw(params: &codec::Parameters) -> &AVCodecParameters {
    // SAFETY: `params` owns a valid AVCodecParameters for as long as it lives, and the reference borrows it.
    unsafe { &*params.as_ptr() }
}

/// The extradata of `p`, empty where it has none.
fn extradata(p: &AVCodecParameters) -> &[u8] {
    match usize::try_from(p.extradata_size) {
        Ok(n) if n > 0 && !p.extradata.is_null() => {
            // SAFETY: FFmpeg keeps `extradata_size` bytes at `extradata` while the parameters live.
            unsafe { std::slice::from_raw_parts(p.extradata, n) }
        }
        _ => &[],
    }
}

/// The stream's own side data, each with FFmpeg's number of its kind.
fn side_data(p: &AVCodecParameters) -> Vec<(u32, Vec<u8>)> {
    let n = usize::try_from(p.nb_coded_side_data).unwrap_or(0);
    if n == 0 || p.coded_side_data.is_null() {
        return Vec::new();
    }
    // SAFETY: FFmpeg keeps `nb_coded_side_data` entries at `coded_side_data` while the parameters live.
    let entries = unsafe { std::slice::from_raw_parts(p.coded_side_data, n) };
    entries
        .iter()
        .map(|e| {
            let data = if e.data.is_null() || e.size == 0 {
                Vec::new()
            } else {
                // SAFETY: each entry holds `size` bytes at `data`.
                unsafe { std::slice::from_raw_parts(e.data, e.size) }.to_vec()
            };
            (e.type_ as u32, data)
        })
        .collect()
}

/// Set the picture's size and pixel format of `params`, as a parser saw them in the packets; a field the parser did
/// not give (0, or a negative format) is kept.
pub(crate) fn set_picture(params: &mut codec::Parameters, width: i32, height: i32, format: i32) {
    // SAFETY: `params` owns a valid AVCodecParameters; these fields are plain integers FFmpeg reads as they are.
    let p = unsafe { &mut *params.as_mut_ptr() };
    if width > 0 {
        p.width = width;
    }
    if height > 0 {
        p.height = height;
    }
    if format >= 0 {
        p.format = format;
    }
}

/// Non-negative `v` as a `u32`, 0 where negative.
fn count(v: i32) -> u32 {
    u32::try_from(v).unwrap_or(0)
}

impl StreamParams {
    /// The plain data of `params`, a stream of `kind` at `index` whose timestamps count `time_base` and whose frames
    /// come at `frame_rate` where it is not 0.
    pub(crate) fn read(params: &codec::Parameters, index: usize, kind: PacketKind, time_base: Rational, frame_rate: Rational) -> Self {
        let p = raw(params);
        let media = match params.medium() {
            ffmpeg_next::media::Type::Video => {
                let rate = match Ratio::from(Rational::new(p.framerate.num, p.framerate.den)) {
                    r if r.num > 0 && r.den > 0 => Some(r),
                    _ => Some(Ratio::from(frame_rate)).filter(|r| r.num > 0 && r.den > 0),
                };
                MediaParams::Video(VideoParams {
                    width: count(p.width),
                    height: count(p.height),
                    format: pixel_name(params),
                    sample_aspect: Ratio { num: p.sample_aspect_ratio.num, den: p.sample_aspect_ratio.den },
                    frame_rate: rate,
                    field_order: p.field_order as u32,
                    color_range: p.color_range as u32,
                    color_primaries: p.color_primaries as u32,
                    color_trc: p.color_trc as u32,
                    color_space: p.color_space as u32,
                    chroma_location: p.chroma_location as u32,
                    video_delay: count(p.video_delay),
                })
            }
            ffmpeg_next::media::Type::Audio => {
                let layout = &p.ch_layout;
                let layout_mask = if layout.order == AVChannelOrder::AV_CHANNEL_ORDER_NATIVE {
                    // SAFETY: a layout of the native order holds its mask in the union.
                    unsafe { layout.u.mask }
                } else {
                    0
                };
                MediaParams::Sound(SoundParams {
                    rate: count(p.sample_rate),
                    channels: u16::try_from(layout.nb_channels).unwrap_or(0),
                    layout_mask,
                    format: sample_name(params),
                    frame_size: count(p.frame_size),
                    block_align: count(p.block_align),
                    initial_padding: count(p.initial_padding),
                    trailing_padding: count(p.trailing_padding),
                    seek_preroll: count(p.seek_preroll),
                })
            }
            _ => MediaParams::Other,
        };
        Self {
            index,
            kind,
            codec: params.id().name().to_owned(),
            codec_tag: p.codec_tag,
            time_base: time_base.into(),
            extradata: extradata(p).to_vec(),
            bit_rate: p.bit_rate,
            bits_per_coded_sample: p.bits_per_coded_sample,
            bits_per_raw_sample: p.bits_per_raw_sample,
            profile: p.profile,
            level: p.level,
            side_data: side_data(p),
            media,
        }
    }

    /// Its pictures, where it is a video stream.
    pub fn video(&self) -> Option<&VideoParams> {
        match &self.media {
            MediaParams::Video(v) => Some(v),
            MediaParams::Sound(_) | MediaParams::Other => None,
        }
    }

    /// Its sound, where it is a sound stream.
    pub fn sound(&self) -> Option<&SoundParams> {
        match &self.media {
            MediaParams::Sound(s) => Some(s),
            MediaParams::Video(_) | MediaParams::Other => None,
        }
    }
}

/// What tells a change of `params` from the parameters read now.
pub(crate) fn fingerprint(params: &codec::Parameters) -> Fingerprint {
    let p = raw(params);
    Fingerprint {
        codec: p.codec_id as u32,
        format: p.format,
        width: p.width,
        height: p.height,
        rate: p.sample_rate,
        channels: p.ch_layout.nb_channels,
        extradata: extradata(p).to_vec(),
    }
}

/// The pixel format's name, read through a codec context, which holds the format as FFmpeg's own type.
fn pixel_name(params: &codec::Parameters) -> Option<String> {
    let video = codec::context::Context::from_parameters(params.clone()).ok()?.decoder().video().ok()?;
    let format = video.format();
    (format != ffmpeg_next::format::Pixel::None).then(|| format.descriptor().map(|d| d.name().to_owned()))?
}

/// The sample format's name, read through a codec context.
fn sample_name(params: &codec::Parameters) -> Option<String> {
    let audio = codec::context::Context::from_parameters(params.clone()).ok()?.decoder().audio().ok()?;
    let format = audio.format();
    (format != ffmpeg_next::format::Sample::None).then(|| format.name().to_owned())
}
