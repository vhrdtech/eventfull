//! Hardware decode: a GPU's decoder attached to FFmpeg's video decoder, and its frames copied to memory.
//!
//! ffmpeg-next has no safe interface for hardware devices; this module is the crate's only unsafe code. FFmpeg's
//! default format choice takes the device's pixel format once the decoder holds a device of the codec's kind, and
//! falls back to its own decoder on the CPU where the device refuses the stream.

use std::ffi::CString;
use std::ptr;

use eventfull_picture::HwDecode;
use ffmpeg_next::ffi::{
    AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX, AVBufferRef, AVHWDeviceType, av_buffer_ref, av_buffer_unref, av_frame_copy_props,
    av_frame_unref, av_hwdevice_ctx_create, av_hwframe_transfer_data, avcodec_get_hw_config,
};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Codec, codec, frame};

use crate::error::{FfmpegError, ff};
use crate::nodes::{Area, Coded, DecodedBy};

/// FFmpeg's device type of a hardware decode; `None` for the CPU and for a device this build does not open yet.
fn device_type(decode: HwDecode) -> Option<AVHWDeviceType> {
    match decode {
        HwDecode::Vaapi => Some(AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI),
        HwDecode::Cuda => Some(AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA),
        // TODO(TL-103): D3D11VA on Windows
        HwDecode::Software | HwDecode::D3d11va => None,
    }
}

/// The pixel format `codec` decodes to on a device of `kind`, when it decodes on one.
fn device_pixel(codec: &Codec, kind: AVHWDeviceType) -> Option<Pixel> {
    for index in 0.. {
        // SAFETY: `codec` points to one of FFmpeg's static codec descriptions; any index is valid and an index past
        // the last configuration returns null.
        let config = unsafe { avcodec_get_hw_config(codec.as_ptr(), index) };
        // SAFETY: a non-null configuration is a static description that lives as long as the library.
        let config = unsafe { config.as_ref() }?;
        if config.device_type == kind && config.methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0 {
            return Some(Pixel::from(config.pix_fmt));
        }
    }
    None
}

/// What a stream of `params` asks of a decoder.
pub(crate) fn coded(params: &codec::Parameters) -> Coded {
    // SAFETY: `params` owns a valid AVCodecParameters for as long as it lives; only plain numbers are read.
    let p = unsafe { &*params.as_ptr() };
    let side = |pixels: i32| u64::try_from(pixels).unwrap_or(0);
    Coded {
        codec: params.id(),
        profile: (p.profile >= 0).then_some(p.profile),
        area: Area(side(p.width) * side(p.height)),
    }
}

/// Attach the device of `place` to the unopened decoder `context` of `codec`: its chip, else the first FFmpeg finds.
///
/// The pixel format its frames come in; `None` where `place` is the CPU, no such device opens or `codec` has no
/// decoder on it. A device that opens may still not take the stream.
pub(crate) fn attach(place: DecodedBy, codec: &Codec, context: &mut codec::context::Context) -> Option<Pixel> {
    let kind = device_type(place.device)?;
    let pixel = device_pixel(codec, kind)?;
    let name = place.node.and_then(|node| CString::new(node.to_string()).ok());
    let name = name.as_ref().map_or(ptr::null(), |name| name.as_ptr());
    let mut device: *mut AVBufferRef = ptr::null_mut();
    // SAFETY: `device` is a valid place for the new reference; `name` is null, which opens the type's first device, or
    // a string that outlives the call, and null options are allowed.
    let opened = unsafe { av_hwdevice_ctx_create(&raw mut device, kind, name, ptr::null_mut(), 0) };
    if opened < 0 || device.is_null() {
        return None;
    }
    // SAFETY: `context` is an allocated codec context not opened yet, the moment FFmpeg reads `hw_device_ctx`; it
    // takes its own reference, released when the context is freed, and the one made above is released here.
    unsafe {
        let raw = context.as_mut_ptr();
        av_buffer_unref(&raw mut (*raw).hw_device_ctx);
        (*raw).hw_device_ctx = av_buffer_ref(device);
        av_buffer_unref(&raw mut device);
        if (*raw).hw_device_ctx.is_null() {
            return None;
        }
    }
    Some(pixel)
}

/// Copy the decoded frame `on_device` into memory as `into`, with its timestamps and flags.
pub(crate) fn download(on_device: &frame::Video, into: &mut frame::Video) -> Result<(), FfmpegError> {
    // SAFETY: both frames are allocated; `into` is emptied first, so FFmpeg allocates its buffers in the device's
    // first readable format at the size of `on_device`, and `on_device` is only read.
    let copied = unsafe {
        av_frame_unref(into.as_mut_ptr());
        av_hwframe_transfer_data(into.as_mut_ptr(), on_device.as_ptr(), 0)
    };
    if copied < 0 {
        return Err(ff("copy a frame from the GPU")(ffmpeg_next::Error::from(copied)));
    }
    // SAFETY: as above; this copies the timestamps, the key flag and the side data, not the pixels.
    let props = unsafe { av_frame_copy_props(into.as_mut_ptr(), on_device.as_ptr()) };
    if props < 0 {
        return Err(ff("copy a frame from the GPU")(ffmpeg_next::Error::from(props)));
    }
    Ok(())
}
