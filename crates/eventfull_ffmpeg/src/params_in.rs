//! A stream's plain parameters back into FFmpeg's codec parameters: what a decoder opens from where no demuxer
//! gave them, such as a stream whose packets come from a [`PacketSource`](crate::PacketSource).

use std::ffi::CString;

use ffmpeg_next::ffi::{
    AV_INPUT_BUFFER_PADDING_SIZE, AVChromaLocation, AVCodecID, AVColorPrimaries, AVColorRange, AVColorSpace, AVColorTransferCharacteristic,
    AVFieldOrder, AVMediaType, AVPixelFormat, AVSampleFormat, av_channel_layout_default, av_channel_layout_from_mask,
    av_channel_layout_uninit, av_free, av_get_pix_fmt, av_get_sample_fmt, av_malloc, av_mallocz, av_packet_side_data_add,
    avcodec_descriptor_get_by_name,
};
use ffmpeg_next::{Rational, codec};

use crate::error::{FfmpegError, PacketsError};
use crate::held::side_data_kind;
use crate::params::{MediaParams, Ratio, SoundParams, StreamParams, VideoParams};
use crate::pump::PacketKind;

/// The largest extradata a stream's parameters carry, bytes: a codec's setup is a few hundred bytes.
const EXTRADATA_BYTES_MAX: usize = 1 << 20;

/// The codec FFmpeg names `name`, where it knows one.
#[expect(unsafe_code, reason = "FFmpeg's codec descriptors, looked up by name")]
pub(crate) fn codec_id(name: &str) -> Option<AVCodecID> {
    let name = CString::new(name).ok()?;
    // SAFETY: `name` is a C string that lives through the call; FFmpeg answers null or a descriptor of its own
    // static table, which lives as long as the library.
    let descriptor = unsafe { avcodec_descriptor_get_by_name(name.as_ptr()).as_ref() }?;
    Some(descriptor.id)
}

/// The pixel format FFmpeg names `name`; `AV_PIX_FMT_NONE` where none.
#[expect(unsafe_code, reason = "FFmpeg's pixel formats, looked up by name")]
fn pixel_format(name: Option<&str>) -> AVPixelFormat {
    match name.and_then(|n| CString::new(n).ok()) {
        // SAFETY: a C string living through the call; FFmpeg answers a format of its own enum, NONE where unknown.
        Some(name) => unsafe { av_get_pix_fmt(name.as_ptr()) },
        None => AVPixelFormat::AV_PIX_FMT_NONE,
    }
}

/// The sample format FFmpeg names `name`; `AV_SAMPLE_FMT_NONE` where none.
#[expect(unsafe_code, reason = "FFmpeg's sample formats, looked up by name")]
fn sample_format(name: Option<&str>) -> AVSampleFormat {
    match name.and_then(|n| CString::new(n).ok()) {
        // SAFETY: a C string living through the call; FFmpeg answers a format of its own enum, NONE where unknown.
        Some(name) => unsafe { av_get_sample_fmt(name.as_ptr()) },
        None => AVSampleFormat::AV_SAMPLE_FMT_NONE,
    }
}

/// `v` as a C int, or `fallback` where it does not fit.
fn int(v: u32, fallback: i32) -> i32 {
    i32::try_from(v).unwrap_or(fallback)
}

/// FFmpeg's enum value numbered `v`, where `v` is one of the values `known` lists; else `default`.
fn pick<T: Copy>(v: u32, known: &[T], number: impl Fn(T) -> u32, default: T) -> T {
    known.iter().copied().find(|k| number(*k) == v).unwrap_or(default)
}

impl StreamParams {
    /// FFmpeg's codec parameters for a decoder of this stream, or a muxer's stream.
    ///
    /// A field FFmpeg does not know, such as a colour number past its table, is left unknown; a codec name it does not
    /// know is an error.
    pub(crate) fn to_parameters(&self) -> Result<codec::Parameters, FfmpegError> {
        let id = codec_id(&self.codec).ok_or_else(|| PacketsError::UnknownCodec { name: self.codec.clone() })?;
        if self.extradata.len() > EXTRADATA_BYTES_MAX {
            return Err(FfmpegError::BadOption { what: "extradata" });
        }
        let mut params = codec::Parameters::new();
        self.write(&mut params, id)?;
        Ok(params)
    }

    /// Write the fields into `params`, a blank set.
    #[expect(
        unsafe_code,
        reason = "ffmpeg-next sets few fields of FFmpeg's codec parameters, and none of its extradata"
    )]
    fn write(&self, params: &mut codec::Parameters, id: AVCodecID) -> Result<(), FfmpegError> {
        // SAFETY: `params` owns a valid AVCodecParameters for as long as it lives; the reference is the only one
        // while this runs. Each field written is a plain number or an enum value FFmpeg gave or listed.
        let p = unsafe { &mut *params.as_mut_ptr() };
        p.codec_type = match (&self.media, self.kind) {
            (MediaParams::Video(_), _) | (MediaParams::Other, PacketKind::Video) => AVMediaType::AVMEDIA_TYPE_VIDEO,
            (MediaParams::Sound(_), _) | (MediaParams::Other, PacketKind::Sound) => AVMediaType::AVMEDIA_TYPE_AUDIO,
            (MediaParams::Other, PacketKind::Other(_)) => AVMediaType::AVMEDIA_TYPE_DATA,
        };
        p.codec_id = id;
        p.codec_tag = self.codec_tag;
        p.bit_rate = self.bit_rate;
        p.bits_per_coded_sample = self.bits_per_coded_sample;
        p.bits_per_raw_sample = self.bits_per_raw_sample;
        p.profile = self.profile;
        p.level = self.level;
        if !self.extradata.is_empty() {
            let n = self.extradata.len();
            // SAFETY: av_mallocz gives `n` bytes and the padding, zeroed, or null; FFmpeg frees them with the
            // parameters, as it frees any extradata. The copy writes `n` bytes into them.
            let data = unsafe { av_mallocz(n + AV_INPUT_BUFFER_PADDING_SIZE as usize) }.cast::<u8>();
            if data.is_null() {
                return Err(FfmpegError::BadOption { what: "extradata" });
            }
            // SAFETY: as above; the parameters were blank, so no extradata is leaked.
            unsafe { core::ptr::copy_nonoverlapping(self.extradata.as_ptr(), data, n) };
            p.extradata = data;
            p.extradata_size = i32::try_from(n).expect("extradata is at most EXTRADATA_BYTES_MAX");
        }
        for (kind, data) in &self.side_data {
            add_stream_side_data(p, *kind, data)?;
        }
        match &self.media {
            MediaParams::Video(v) => write_video(p, v),
            MediaParams::Sound(s) => write_sound(p, s),
            MediaParams::Other => {}
        }
        Ok(())
    }
}

/// Add the stream's side data of FFmpeg's kind `kind` to `p`, a copy of `data`; a kind FFmpeg does not know is
/// skipped.
#[expect(unsafe_code, reason = "ffmpeg-next has no interface to a stream's side data")]
fn add_stream_side_data(p: &mut ffmpeg_next::ffi::AVCodecParameters, kind: u32, data: &[u8]) -> Result<(), FfmpegError> {
    let Some(kind) = side_data_kind(kind) else {
        return Ok(());
    };
    let refused = || FfmpegError::BadOption { what: "side data" };
    // SAFETY: av_malloc gives `data.len()` bytes (at least one) or null; the copy writes `data.len()` bytes into them.
    // av_packet_side_data_add takes them into the parameters' own list on success, which FFmpeg frees with the
    // parameters; on failure they are still ours and freed here.
    unsafe {
        let copy = av_malloc(data.len().max(1)).cast::<u8>();
        if copy.is_null() {
            return Err(refused());
        }
        core::ptr::copy_nonoverlapping(data.as_ptr(), copy, data.len());
        let added = av_packet_side_data_add(&raw mut p.coded_side_data, &raw mut p.nb_coded_side_data, kind, copy.cast(), data.len(), 0);
        if added.is_null() {
            av_free(copy.cast());
            return Err(refused());
        }
    }
    Ok(())
}

/// The picture's fields of `p`.
fn write_video(p: &mut ffmpeg_next::ffi::AVCodecParameters, v: &VideoParams) {
    p.width = int(v.width, 0);
    p.height = int(v.height, 0);
    p.format = pixel_format(v.format.as_deref()) as i32;
    p.sample_aspect_ratio = rational(v.sample_aspect);
    if let Some(rate) = v.frame_rate {
        p.framerate = rational(rate);
    }
    p.field_order = pick(
        v.field_order,
        &[
            AVFieldOrder::AV_FIELD_UNKNOWN,
            AVFieldOrder::AV_FIELD_PROGRESSIVE,
            AVFieldOrder::AV_FIELD_TT,
            AVFieldOrder::AV_FIELD_BB,
            AVFieldOrder::AV_FIELD_TB,
            AVFieldOrder::AV_FIELD_BT,
        ],
        |k| k as u32,
        AVFieldOrder::AV_FIELD_UNKNOWN,
    );
    p.color_range = pick(
        v.color_range,
        &[
            AVColorRange::AVCOL_RANGE_UNSPECIFIED,
            AVColorRange::AVCOL_RANGE_MPEG,
            AVColorRange::AVCOL_RANGE_JPEG,
        ],
        |k| k as u32,
        AVColorRange::AVCOL_RANGE_UNSPECIFIED,
    );
    p.color_primaries = colour_primaries(v.color_primaries);
    p.color_trc = colour_transfer(v.color_trc);
    p.color_space = colour_space(v.color_space);
    p.chroma_location = pick(
        v.chroma_location,
        &[
            AVChromaLocation::AVCHROMA_LOC_UNSPECIFIED,
            AVChromaLocation::AVCHROMA_LOC_LEFT,
            AVChromaLocation::AVCHROMA_LOC_CENTER,
            AVChromaLocation::AVCHROMA_LOC_TOPLEFT,
            AVChromaLocation::AVCHROMA_LOC_TOP,
            AVChromaLocation::AVCHROMA_LOC_BOTTOMLEFT,
            AVChromaLocation::AVCHROMA_LOC_BOTTOM,
        ],
        |k| k as u32,
        AVChromaLocation::AVCHROMA_LOC_UNSPECIFIED,
    );
    p.video_delay = int(v.video_delay, 0);
}

/// The sound's fields of `p`.
#[expect(unsafe_code, reason = "FFmpeg's channel layout, set through its own functions")]
fn write_sound(p: &mut ffmpeg_next::ffi::AVCodecParameters, s: &SoundParams) {
    p.sample_rate = int(s.rate, 0);
    p.format = sample_format(s.format.as_deref()) as i32;
    p.frame_size = int(s.frame_size, 0);
    p.block_align = int(s.block_align, 0);
    p.initial_padding = int(s.initial_padding, 0);
    p.trailing_padding = int(s.trailing_padding, 0);
    p.seek_preroll = int(s.seek_preroll, 0);
    // SAFETY: the layout is the parameters' own, uninitialised first (a blank set holds none, so nothing leaks); a
    // mask layout holds no allocation and the default one neither.
    unsafe {
        av_channel_layout_uninit(&raw mut p.ch_layout);
        let from_mask = s.layout_mask != 0
            && av_channel_layout_from_mask(&raw mut p.ch_layout, s.layout_mask) == 0
            && p.ch_layout.nb_channels == i32::from(s.channels);
        if !from_mask {
            av_channel_layout_uninit(&raw mut p.ch_layout);
            av_channel_layout_default(&raw mut p.ch_layout, i32::from(s.channels));
        }
    }
}

/// FFmpeg's rational of `r`.
fn rational(r: Ratio) -> ffmpeg_next::ffi::AVRational {
    Rational::from(r).into()
}

/// FFmpeg's colour primaries numbered `v`, H.273; unspecified where FFmpeg has no such value.
fn colour_primaries(v: u32) -> AVColorPrimaries {
    use AVColorPrimaries as P;
    let known = [
        P::AVCOL_PRI_RESERVED0,
        P::AVCOL_PRI_BT709,
        P::AVCOL_PRI_UNSPECIFIED,
        P::AVCOL_PRI_BT470M,
        P::AVCOL_PRI_BT470BG,
        P::AVCOL_PRI_SMPTE170M,
        P::AVCOL_PRI_SMPTE240M,
        P::AVCOL_PRI_FILM,
        P::AVCOL_PRI_BT2020,
        P::AVCOL_PRI_SMPTE428,
        P::AVCOL_PRI_SMPTE431,
        P::AVCOL_PRI_SMPTE432,
        P::AVCOL_PRI_EBU3213,
    ];
    pick(v, &known, |k| k as u32, P::AVCOL_PRI_UNSPECIFIED)
}

/// FFmpeg's transfer characteristics numbered `v`, H.273; unspecified where FFmpeg has no such value.
fn colour_transfer(v: u32) -> AVColorTransferCharacteristic {
    use AVColorTransferCharacteristic as T;
    let known = [
        T::AVCOL_TRC_RESERVED0,
        T::AVCOL_TRC_BT709,
        T::AVCOL_TRC_UNSPECIFIED,
        T::AVCOL_TRC_GAMMA22,
        T::AVCOL_TRC_GAMMA28,
        T::AVCOL_TRC_SMPTE170M,
        T::AVCOL_TRC_SMPTE240M,
        T::AVCOL_TRC_LINEAR,
        T::AVCOL_TRC_LOG,
        T::AVCOL_TRC_LOG_SQRT,
        T::AVCOL_TRC_IEC61966_2_4,
        T::AVCOL_TRC_BT1361_ECG,
        T::AVCOL_TRC_IEC61966_2_1,
        T::AVCOL_TRC_BT2020_10,
        T::AVCOL_TRC_BT2020_12,
        T::AVCOL_TRC_SMPTE2084,
        T::AVCOL_TRC_SMPTE428,
        T::AVCOL_TRC_ARIB_STD_B67,
    ];
    pick(v, &known, |k| k as u32, T::AVCOL_TRC_UNSPECIFIED)
}

/// FFmpeg's matrix coefficients numbered `v`, H.273; unspecified where FFmpeg has no such value.
fn colour_space(v: u32) -> AVColorSpace {
    use AVColorSpace as S;
    let known = [
        S::AVCOL_SPC_RGB,
        S::AVCOL_SPC_BT709,
        S::AVCOL_SPC_UNSPECIFIED,
        S::AVCOL_SPC_FCC,
        S::AVCOL_SPC_BT470BG,
        S::AVCOL_SPC_SMPTE170M,
        S::AVCOL_SPC_SMPTE240M,
        S::AVCOL_SPC_YCGCO,
        S::AVCOL_SPC_BT2020_NCL,
        S::AVCOL_SPC_BT2020_CL,
        S::AVCOL_SPC_SMPTE2085,
        S::AVCOL_SPC_CHROMA_DERIVED_NCL,
        S::AVCOL_SPC_CHROMA_DERIVED_CL,
        S::AVCOL_SPC_ICTCP,
    ];
    pick(v, &known, |k| k as u32, S::AVCOL_SPC_UNSPECIFIED)
}
